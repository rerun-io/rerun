"""Machine facts, and the CPU and memory a trial's process and its `DataLoader` workers use."""

from __future__ import annotations

import ctypes
import importlib.metadata
import os
import platform
import shutil
import sys
import threading
import time
from pathlib import Path
from typing import Any, ClassVar

import psutil

# cgroup v1 reports "no limit" as a page-aligned value close to 2**63.
_CGROUP_V1_UNLIMITED = 2**62


def machine_info() -> dict[str, Any]:
    """Facts about the machine that bound what a loader configuration can use."""
    total = psutil.virtual_memory().total
    limit = _cgroup_memory_limit()
    return {
        "platform": platform.platform(),
        "python": platform.python_version(),
        "cpu_count": os.cpu_count(),
        "usable_cpu_count": _usable_cpu_count(),
        "memory_total_bytes": total,
        # A container's limit, not the host's RAM, is what gets a loader killed.
        "memory_usable_bytes": total if limit is None else min(total, limit),
        "shm_total_bytes": _shm_total_bytes(),
        "gpus": _gpus(),
        "versions": _versions(),
    }


class ProcessTreeSampler:
    """
    Samples the CPU time and memory of this process and its descendants on a background thread.

    CPU time is each process's user plus system time from `start()` to its last sample, so a worker
    that exits during the window counts up to its last sample.
    Memory sums PSS on Linux, which counts pages shared between workers once. When PSS is unavailable
    or access is denied, it sums RSS, which counts shared pages in every process.
    GPU memory is what the processes hold on NVIDIA GPUs beyond `baseline()`, as NVML reports it.
    A GPU that shares the machine's memory draws its allocations from that memory, which no process's
    PSS or RSS shows, so they count as memory too.
    Involuntary context switches, counted like CPU time, show threads waiting for a core: busy cores
    look the same whether they have one runnable thread each or several. Only Linux counts them.
    """

    def __init__(self, interval_s: float = 0.5) -> None:
        self._interval_s = interval_s
        self._memory_kind = "pss" if sys.platform.startswith("linux") else "rss"
        self._cpu_start: dict[tuple[int, float], float] = {}
        self._cpu_last: dict[tuple[int, float], float] = {}
        self._switches_start: dict[tuple[int, float], int] = {}
        self._switches_last: dict[tuple[int, float], int] = {}
        self._peak_threads = 0
        self._peak_bytes = 0
        self._nvml = _Nvml.open()
        self._gpu_kind: str | None = None
        self._gpu_baseline = 0
        self._peak_gpu_bytes: int | None = None
        self._unified = False
        self._used_baseline = 0
        self._machine_busy_start_s = 0.0
        self._stop = threading.Event()
        self._thread: threading.Thread | None = None
        self._started_at = 0.0

    def baseline(self) -> None:
        """Record the GPU memory in use and the machine's used memory before the trial adds to them."""
        self._unified = _unified_gpu_memory()
        self._used_baseline = _machine_used_bytes()
        if self._nvml is None:
            return
        if (own := self._nvml.process_bytes({os.getpid()})) is not None:
            self._gpu_kind, self._gpu_baseline = "process", own
        elif (device := self._nvml.device_bytes()) is not None:
            # NVML can't attribute memory to this process, as in a container with its own process IDs:
            # count what the GPUs hold, which includes other processes' memory.
            self._gpu_kind, self._gpu_baseline = "device", device

    def start(self) -> None:
        self._sample()
        self._cpu_start = dict(self._cpu_last)
        self._switches_start = dict(self._switches_last)
        self._machine_busy_start_s = _machine_busy_s()
        self._started_at = time.perf_counter()
        self._thread = threading.Thread(target=self._run, name="rerun-tuning-sampler", daemon=True)
        self._thread.start()

    def stop(self) -> dict[str, Any]:
        """CPU and memory over the window since `start()`."""
        self._stop.set()
        if self._thread is not None:
            self._thread.join()
        self._sample()
        wall_s = max(time.perf_counter() - self._started_at, 1e-9)
        machine_cores = (_machine_busy_s() - self._machine_busy_start_s) / wall_s
        cpu_s = sum(last - self._cpu_start.get(key, 0.0) for key, last in self._cpu_last.items())
        cores_busy = cpu_s / wall_s
        switches = sum(last - self._switches_start.get(key, 0) for key, last in self._switches_last.items())
        return {
            "cores_busy": cores_busy,
            "other_cores_busy": max(0.0, machine_cores - cores_busy),
            "peak_threads": self._peak_threads,
            # macOS and Windows report every switch as voluntary.
            "involuntary_switches_per_s": switches / wall_s if sys.platform.startswith("linux") else None,
            "peak_memory_bytes": self._peak_bytes,
            "memory_kind": self._memory_kind,
            "peak_gpu_memory_bytes": self._peak_gpu_bytes,
            "gpu_memory_kind": self._gpu_kind,
            "gpu_memory_unified": self._unified,
        }

    def _run(self) -> None:
        while not self._stop.wait(self._interval_s):
            self._sample()

    def _sample(self) -> None:
        try:
            root = psutil.Process()
            processes = [root, *root.children(recursive=True)]
        except psutil.Error:
            return
        cpu: dict[tuple[int, float], float] = {}
        switches: dict[tuple[int, float], int] = {}
        threads = 0
        pss = rss = 0
        for process in processes:
            try:
                with process.oneshot():
                    key = (process.pid, process.create_time())
                    times = process.cpu_times()
                    cpu[key] = times.user + times.system
                    switches[key] = process.num_ctx_switches().involuntary
                    threads += process.num_threads()
                    if sys.platform.startswith("linux") and self._memory_kind == "pss":
                        try:
                            full = process.memory_full_info()
                        except psutil.AccessDenied:
                            self._memory_kind = "rss"
                        else:
                            pss += int(full.pss)
                            rss += int(full.rss)
                            continue
                    rss += int(process.memory_info().rss)
            except psutil.Error:
                continue
        memory = pss if self._memory_kind == "pss" else rss
        gpu = self._gpu_bytes({process.pid for process in processes})
        used = _machine_used_bytes()
        if self._unified:
            # Without NVML's numbers, what the machine uses beyond the baseline bounds them from below.
            memory = memory + gpu if gpu is not None else max(memory, used - self._used_baseline)
        if len(processes) > 1 or self._unified:
            # Some kernels, such as gVisor's in Modal's sandboxes, don't share PSS proportionally, so
            # each process counts the libraries the workers share in full. The machine's used memory
            # counts them once, and bounds what the processes use.
            memory = min(memory, used)
        self._cpu_last.update(cpu)
        self._switches_last.update(switches)
        self._peak_threads = max(self._peak_threads, threads)
        self._peak_bytes = max(self._peak_bytes, memory)
        if gpu is not None:
            self._peak_gpu_bytes = max(self._peak_gpu_bytes or 0, gpu)

    def _gpu_bytes(self, pids: set[int]) -> int | None:
        """GPU memory the trial added since the baseline, or `None` if NVML can't tell."""
        if self._nvml is None or self._gpu_kind is None:
            return None
        held = self._nvml.process_bytes(pids) if self._gpu_kind == "process" else self._nvml.device_bytes()
        return None if held is None else max(0, held - self._gpu_baseline)


class _Nvml:
    """
    GPU memory from NVML, the NVIDIA driver's management library, which needs no CUDA context.

    Loaded with `ctypes`, so that it needs no package beyond the driver itself.
    """

    _SUCCESS = 0
    _INSUFFICIENT_SIZE = 7
    # `usedGpuMemory` when the driver can't attribute memory to a process.
    _NOT_AVAILABLE = 2**64 - 1

    class _Memory(ctypes.Structure):
        _fields_: ClassVar = [("total", ctypes.c_ulonglong), ("free", ctypes.c_ulonglong), ("used", ctypes.c_ulonglong)]

    class _Process(ctypes.Structure):
        # `nvmlProcessInfo_v1_t`, the layout of the unversioned `nvmlDeviceGetComputeRunningProcesses`.
        _fields_: ClassVar = [("pid", ctypes.c_uint), ("usedGpuMemory", ctypes.c_ulonglong)]

    def __init__(self, library: ctypes.CDLL, devices: list[ctypes.c_void_p]) -> None:
        self._library = library
        self._devices = devices

    @classmethod
    def open(cls) -> _Nvml | None:
        try:
            library = ctypes.CDLL("libnvidia-ml.so.1")
        except OSError:
            return None
        count = ctypes.c_uint()
        if library.nvmlInit_v2() != cls._SUCCESS or library.nvmlDeviceGetCount_v2(ctypes.byref(count)) != cls._SUCCESS:
            return None
        devices = []
        for index in range(count.value):
            device = ctypes.c_void_p()
            if library.nvmlDeviceGetHandleByIndex_v2(index, ctypes.byref(device)) == cls._SUCCESS:
                devices.append(device)
        return cls(library, devices) if devices else None

    def describe(self) -> list[dict[str, Any]]:
        """
        Each GPU's name and memory.

        NVML reports no memory for a GPU that draws it from the machine's, as unified-memory GPUs do.
        """
        gpus = []
        for device in self._devices:
            name = ctypes.create_string_buffer(96)
            memory = self._Memory()
            named = self._library.nvmlDeviceGetName(device, name, len(name)) == self._SUCCESS
            sized = self._library.nvmlDeviceGetMemoryInfo(device, ctypes.byref(memory)) == self._SUCCESS
            gpus.append({
                "name": name.value.decode(errors="replace") if named else None,
                "memory_bytes": memory.total if sized else None,
                # Its memory is the machine's, which the memory share already covers.
                "unified_memory": not sized,
            })
        return gpus

    def device_bytes(self) -> int | None:
        """The memory in use on all GPUs, or `None` where NVML doesn't report it, as on unified memory."""
        used = 0
        for device in self._devices:
            memory = self._Memory()
            if self._library.nvmlDeviceGetMemoryInfo(device, ctypes.byref(memory)) != self._SUCCESS:
                return None
            used += memory.used
        return used

    def process_bytes(self, pids: set[int]) -> int | None:
        """The GPU memory `pids` hold on all GPUs, or `None` if NVML lists none of them."""
        held = 0
        listed = False
        for device in self._devices:
            for pid, used in self._processes(device):
                if pid in pids:
                    if used == self._NOT_AVAILABLE:
                        return None
                    listed = True
                    held += used
        return held if listed else None

    def _processes(self, device: ctypes.c_void_p) -> list[tuple[int, int]]:
        query = self._library.nvmlDeviceGetComputeRunningProcesses
        count = ctypes.c_uint(0)
        status = query(device, ctypes.byref(count), None)
        if status != self._INSUFFICIENT_SIZE:
            return []
        # Room for processes that start between the two calls.
        infos = (self._Process * (count.value + 8))()
        count = ctypes.c_uint(len(infos))
        if query(device, ctypes.byref(count), infos) != self._SUCCESS:
            return []
        return [(info.pid, info.usedGpuMemory) for info in infos[: count.value]]


def _machine_used_bytes() -> int:
    memory = psutil.virtual_memory()
    return int(memory.total - memory.available)


def _machine_busy_s() -> float:
    """The CPU time all of the machine's cores spent busy, summed."""
    times = psutil.cpu_times()
    total = sum(times)
    # Linux counts guest time in user time too.
    total -= getattr(times, "guest", 0.0) + getattr(times, "guest_nice", 0.0)
    return float(total - times.idle - getattr(times, "iowait", 0.0))


def _unified_gpu_memory() -> bool:
    """Whether a CUDA GPU draws its memory from the machine's, as integrated and unified-memory GPUs do."""
    try:
        import torch
    except ImportError:
        return False
    if not torch.cuda.is_available():
        return False
    return any(
        getattr(torch.cuda.get_device_properties(index), "is_integrated", False)
        for index in range(torch.cuda.device_count())
    )


def _usable_cpu_count() -> int | None:
    counts: list[int] = []
    if hasattr(os, "sched_getaffinity"):
        counts.append(len(os.sched_getaffinity(0)))
    quota = _cgroup_cpu_quota()
    if quota is not None:
        counts.append(max(1, int(quota)))
    return min(counts) if counts else os.cpu_count()


def _cgroup_cpu_quota() -> float | None:
    try:
        quota, period = Path("/sys/fs/cgroup/cpu.max").read_text(encoding="utf-8").split()
    except (OSError, ValueError):
        return None
    return None if quota == "max" else int(quota) / int(period)


def _cgroup_memory_limit() -> int | None:
    for path in (Path("/sys/fs/cgroup/memory.max"), Path("/sys/fs/cgroup/memory/memory.limit_in_bytes")):
        try:
            text = path.read_text(encoding="utf-8").strip()
        except OSError:
            continue
        if text == "max":
            return None
        limit = int(text)
        return None if limit >= _CGROUP_V1_UNLIMITED else limit
    return None


def _shm_total_bytes() -> int | None:
    shm = Path("/dev/shm")  # noqa: S108 - the mount's size, nothing is written
    return shutil.disk_usage(shm).total if shm.is_dir() else None


def _versions() -> dict[str, str | None]:
    """Installed versions, from package metadata: importing `torch` takes tens of seconds when cold."""
    versions: dict[str, str | None] = {}
    for name, distribution in (("rerun", "rerun-sdk"), ("torch", "torch"), ("av", "av")):
        try:
            versions[name] = importlib.metadata.version(distribution)
        except importlib.metadata.PackageNotFoundError:
            versions[name] = None
    return versions


def _gpus() -> list[dict[str, Any]]:
    """The NVIDIA GPUs NVML reports, through the driver rather than `torch`, which is slow to load."""
    nvml = _Nvml.open()
    return nvml.describe() if nvml is not None else []
