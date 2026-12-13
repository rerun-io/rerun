"""Decoder for encoded-image blobs."""

from __future__ import annotations

import io
import os
import warnings
from concurrent.futures import ThreadPoolExecutor
from functools import partial
from typing import TYPE_CHECKING

import numpy as np
import torch
from PIL import Image
from torch.utils.data import get_worker_info
from torchvision.transforms.functional import pil_to_tensor  # type: ignore[import-untyped]

from rerun._tracing import with_tracing

from ._arrow import _flatten_blob
from ._base import ColumnDecoder

if TYPE_CHECKING:
    from collections.abc import Callable, Sequence

    import pyarrow as pa

    from ._base import DecodeRequest, FieldBatch

_MAX_AUTOMATIC_THREADS = 8


def _import_torchcodec_decode_image() -> Callable[..., torch.Tensor] | None:
    try:
        from torchcodec.decoders import decode_image
    except (ImportError, RuntimeError) as err:  # TorchCodec raises `RuntimeError` when it cannot load FFmpeg.
        warnings.warn(
            f"TorchCodec could not be imported, so `ImageDecoder` falls back to the slower Pillow: {err}",
            RuntimeWarning,
            stacklevel=2,
        )
        return None
    return decode_image


_decode_image = _import_torchcodec_decode_image()


class ImageDecoder(ColumnDecoder[torch.Tensor]):
    """Decode encoded-image blobs (JPEG/PNG) to `[C, H, W]` uint8 tensors."""

    def __init__(self, *, thread_count: int = 0) -> None:
        """
        Construct a decoder for an encoded-image column.

        Parameters
        ----------
        thread_count:
            Threads that decode samples concurrently, per `DataLoader` worker
            and per field using this decoder. `0` shares the CPUs available to
            the process equally between the `DataLoader` workers, up to 8
            threads each. `1` decodes on the calling thread.

        """
        if thread_count < 0:
            raise ValueError(f"thread_count must be non-negative, got {thread_count}")
        self.thread_count = thread_count

    @with_tracing("ImageDecoder.decode")
    def decode(
        self,
        batch: FieldBatch,
        requests: Sequence[DecodeRequest],
    ) -> list[torch.Tensor | None]:
        decode_request = partial(self._decode_request, batch)
        threads = min(len(requests), self.thread_count or _automatic_thread_count())
        if threads <= 1:
            return [decode_request(request) for request in requests]
        with ThreadPoolExecutor(max_workers=threads, thread_name_prefix="rerun-image-decode") as executor:
            return list(executor.map(decode_request, requests))

    def _decode_request(self, batch: FieldBatch, request: DecodeRequest) -> torch.Tensor | None:
        output_rows = batch.take_output_rows(request)
        if output_rows.null_count:
            return None
        if not batch.is_windowed:
            return self._decode_one(output_rows)
        frames: list[torch.Tensor] = []
        for row in range(len(output_rows)):
            frame = self._decode_one(output_rows.slice(row, 1))
            if frame is None:
                return None
            frames.append(frame)
        if any(frame.shape != frames[0].shape for frame in frames[1:]):
            return None
        return torch.stack(frames)

    @staticmethod
    def _decode_one(raw: pa.Array) -> torch.Tensor | None:
        encoded = bytearray(_flatten_blob(raw, 0))
        frame: torch.Tensor | None = None
        if _decode_image is not None:
            try:
                # Unlike Pillow, TorchCodec releases the GIL for the whole decode.
                # It must get a tensor: it wraps `bytes` in `warnings.catch_warnings`, which is not thread-safe.
                frame = _decode_image(
                    torch.frombuffer(encoded, dtype=torch.uint8), mode="UNCHANGED", output_dtype="auto"
                )
            except (RuntimeError, ValueError):
                pass
        if frame is None:
            try:
                with Image.open(io.BytesIO(encoded)) as image:
                    frame = pil_to_tensor(image)
            except (OSError, ValueError):
                return None
        # Both decoders return a permuted view of interleaved pixels, which is slow to collate.
        # The copy must not use torch: on a pool thread torch may start a whole intra-op thread team.
        return torch.from_numpy(np.ascontiguousarray(frame.numpy()))


def _automatic_thread_count() -> int:
    worker = get_worker_info()
    num_workers = worker.num_workers if worker is not None else 1
    # Affinity reflects cpuset and `taskset` limits, which `os.cpu_count` ignores.
    cpus = len(os.sched_getaffinity(0)) if hasattr(os, "sched_getaffinity") else os.cpu_count() or 1
    return max(1, min(_MAX_AUTOMATIC_THREADS, cpus // num_workers))
