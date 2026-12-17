"""Decoder for compressed video columns, with keyframe-aware random access."""

from __future__ import annotations

import threading
from collections import OrderedDict
from itertools import chain, pairwise
from typing import TYPE_CHECKING, Any, Generic, Literal, cast, overload

import av
import numpy as np
import torch
from av.video.reformatter import VideoReformatter
from typing_extensions import TypeVar, assert_never

from rerun._tracing import set_current_span_attributes, with_tracing

from ....components import VideoCodec
from ...video import detect_gop_start, is_annex_b, length_prefixed_to_annex_b
from .._metrics import _record_video_frames
from .._yuv import ColorRange, ColorSpace, Yuv420Frame
from ._arrow import _flatten_blob
from ._base import ColumnDecoder, DecodedValue, DecodeRequest, FieldBatch

if TYPE_CHECKING:
    from collections.abc import Callable, Mapping, Sequence

    from torchcodec.decoders import RawFrame

    from ._torchcodec import TorchCodecContext

    _Frame = av.VideoFrame | RawFrame


_CODEC_NAME_ALIASES = {"avc": "h264", "hevc": "h265"}

# FFmpeg's name for each public codec name that differs from it.
_FFMPEG_CODEC_NAMES = {"h265": "hevc"}

# AV1 through ``libdav1d`` is faster.
_PYAV_DECODER_NAMES = {"av1": "libdav1d"}

# FFmpeg's AVColorSpace and AVColorRange enums, by value (PyAV) and by name
# (torchcodec). Matrix coefficients without an exact conversion below remain
# explicit as unspecified so callers can provide the correct override.
_COLOR_SPACES: list[tuple[int, str, ColorSpace]] = [
    (1, "bt709", "bt709"),
    (5, "bt470bg", "bt601"),
    (6, "smpte170m", "bt601"),
    (9, "bt2020nc", "bt2020"),
]
_COLOR_RANGES: list[tuple[int, str, ColorRange]] = [
    (1, "tv", "limited"),
    (2, "pc", "full"),
]
_COLOR_SPACE_BY_AV_VALUE = {value: color_space for value, _, color_space in _COLOR_SPACES}
_COLOR_SPACE_BY_AV_NAME = {name: color_space for _, name, color_space in _COLOR_SPACES}
_COLOR_RANGE_BY_AV_VALUE = {value: color_range for value, _, color_range in _COLOR_RANGES}
_COLOR_RANGE_BY_AV_NAME = {name: color_range for _, name, color_range in _COLOR_RANGES}
_DIRECT_YUV420_FORMATS = {"yuv420p", "yuvj420p"}
# NVDEC returns 4:2:0 as `nv12`, whose U and V planes are views into one interleaved plane.
_TORCHCODEC_YUV420_FORMATS = _DIRECT_YUV420_FORMATS | {"nv12"}
# Bounds the per-segment stream formats a GPU decoder remembers.
_MAX_STREAM_FORMATS = 1024

_OutputFormatT = TypeVar(
    "_OutputFormatT",
    Literal["rgb"],
    Literal["yuv420p"],
    default=Literal["rgb"],
)


def _decoded_frames_are_compatible(frame: DecodedValue, reference: DecodedValue) -> bool:
    """
    Whether frames may share one stacked bank without losing shape or color metadata.

    Parameters
    ----------
    frame:
        Decoded frame or frame window to check.
    reference:
        Frame that sets the bank's shape and color metadata.

    """
    if isinstance(frame, Yuv420Frame) and isinstance(reference, Yuv420Frame):
        return (
            frame.y.shape == reference.y.shape
            and frame.uv.shape == reference.uv.shape
            and frame.color_space == reference.color_space
            and frame.color_range == reference.color_range
        )
    return isinstance(frame, torch.Tensor) and isinstance(reference, torch.Tensor) and frame.shape == reference.shape


def _stack_decoded_frames(frames: list[DecodedValue]) -> DecodedValue:
    """Stack frames emitted by one decoder, whose output format is fixed at construction."""
    first = frames[0]
    if isinstance(first, Yuv420Frame):
        return Yuv420Frame.stack(cast("list[Yuv420Frame]", frames))
    return torch.stack(cast("list[torch.Tensor]", frames))


def _slice_decoded_frame(frame: DecodedValue, index: int | slice) -> DecodedValue:
    if isinstance(frame, Yuv420Frame):
        return Yuv420Frame(
            y=frame.y[index],
            uv=frame.uv[index],
            color_space=frame.color_space,
            color_range=frame.color_range,
        )
    return frame[index]


def _to_video_codec(codec: str) -> VideoCodec | None:
    """
    Map a codec string to [`VideoCodec`][rerun.components.VideoCodec].

    Returns `None` for codecs Rerun doesn't know; every known codec has a
    keyframe detector in `rerun.experimental.video.detect_gop_start`.
    """
    name = _CODEC_NAME_ALIASES.get(codec.lower(), codec.lower())
    return getattr(VideoCodec, name.upper(), None)


def _ffmpeg_codec_name(codec: str) -> str:
    """Resolve public codec names and aliases to the FFmpeg codec name."""
    name = _CODEC_NAME_ALIASES.get(codec.lower(), codec.lower())
    return _FFMPEG_CODEC_NAMES.get(name, name)


def _decoder_name(codec: str) -> str:
    """Resolve public codec names and aliases to the FFmpeg decoder name used with PyAV."""
    name = _ffmpeg_codec_name(codec)
    return _PYAV_DECODER_NAMES.get(name, name)


def _decode_sample(
    context: av.VideoCodecContext | TorchCodecContext, sample: bytes | None, position: int
) -> Sequence[_Frame]:
    """
    Feed the encoded sample at *position* in the session's feed to *context*, or flush it with `None`.

    Parameters
    ----------
    context:
        PyAV codec context or torchcodec decoder to feed.
    sample:
        Encoded sample bytes, or `None` to flush.
    position:
        Position of the sample in the session's feed; only torchcodec uses it.

    """
    if isinstance(context, av.VideoCodecContext):
        return context.decode(None if sample is None else av.Packet(sample))
    return context.decode(sample, position)


def _decode_cuda_window(
    context: TorchCodecContext,
    feed: Sequence[bytes],
    wanted_by_position: Mapping[int, int],
    *,
    capture_frame: Callable[[int, _Frame], DecodedValue],
) -> tuple[dict[int, DecodedValue] | None, int]:
    """
    Let NVDEC skip copying reference-only frames and count the packets it consumed.

    The frame map is `None` if packet timestamps are unreliable.

    Parameters
    ----------
    context:
        Fresh decoder to drain at the end of the window.
    feed:
        Encoded packets in decode order, starting at a keyframe.
    wanted_by_position:
        Maps requested positions in the compact feed to their original packet positions.
    capture_frame:
        Converts a wanted frame given its original packet position.

    """
    captured: dict[int, DecodedValue] = {}
    last_pts = -1
    for position, sample in enumerate(chain(feed, (None,))):
        discard = sample is not None and position not in wanted_by_position
        for frame in context.decode(sample, position, discard=discard):
            # NVDEC delays output, and a software fallback may emit discarded frames too.
            # Only the PTS stamped on the packet identifies its position in the feed.
            pts = frame.pts
            if pts is None or not last_pts < pts < len(feed) or pts > position:
                return None, min(position + 1, len(feed))
            last_pts = pts
            if (packet_position := wanted_by_position.get(pts)) is not None:
                captured[packet_position] = capture_frame(packet_position, frame)

    return (captured if len(captured) == len(wanted_by_position) else None), len(feed)


def _is_reordered(frame: _Frame, position: int) -> bool:
    """
    Whether *frame*, emitted at *position*, may come from another sample (decode order != presentation order).

    Parameters
    ----------
    frame:
        Frame the codec emitted.
    position:
        Position in the session's emission order at which `frame` came out.

    """
    if isinstance(frame, av.VideoFrame):
        return frame.pict_type == av.video.frame.PictureType.B
    return frame.pts != position


def _yuv420_planes(frame: _Frame) -> tuple[torch.Tensor, ...]:
    """The Y, U, and V planes of *frame* as 8-bit 4:2:0 views, excluding FFmpeg's line padding."""
    if isinstance(frame, av.VideoFrame):
        planar = frame if frame.format.name in _DIRECT_YUV420_FORMATS else frame.reformat(format="yuv420p")
        return tuple(
            torch.frombuffer(plane, dtype=torch.uint8).as_strided((plane.height, plane.width), (plane.line_size, 1))
            for plane in planar.planes
        )
    if frame.pixel_format not in _TORCHCODEC_YUV420_FORMATS:
        raise NotImplementedError(
            f"backend='torchcodec' can't output yuv420p for {frame.pixel_format!r} video; use backend='pyav'"
        )
    return frame.planes


class _DecoderSession:
    """An open codec context reused across decode calls that extend the same GOP."""

    __slots__ = ("context", "fed_samples", "frames_emitted", "last_frame")

    def __init__(self, context: av.VideoCodecContext | TorchCodecContext) -> None:
        self.context = context
        self.fed_samples: list[bytes] = []
        self.frames_emitted = 0
        self.last_frame: _Frame | None = None


def _starts_with(samples: list[bytes], prefix: list[bytes]) -> bool:
    """
    True if *samples* begins with *prefix*.

    Parameters
    ----------
    samples:
        Sequence to check.
    prefix:
        Expected leading samples.

    """
    return len(samples) >= len(prefix) and samples[: len(prefix)] == prefix


def _decode_runs(requests: Sequence[DecodeRequest]) -> list[list[int]]:
    """
    Group decodable request positions into contiguous row runs.

    A run never crosses a segment boundary: rows restart per segment, so two
    segments' windows may not be chained, and each segment's codec session is
    keyed separately. Requests without a prior keyframe are omitted and remain
    unresolved in the decoder output.
    """
    runs: list[list[int]] = []
    for i, request in enumerate(requests):
        if not request.starts_at_keyframe:
            continue
        previous = requests[runs[-1][-1]] if runs else None
        if (
            previous is not None
            and request.segment_id == previous.segment_id
            and request.decode_row_indices[0] <= previous.decode_row_indices[-1] + 1
        ):
            runs[-1].append(i)
        else:
            runs.append([i])
    return runs


def _extract_video_samples(
    batch: FieldBatch,
    rows: range,
    *,
    video_codec: VideoCodec | None,
) -> tuple[list[bytes], list[int]]:
    """
    Extract the encoded samples of `rows`, plus each non-empty sample's row.

    Empty rows do not contain codec packets. Length-prefixed H.264 packets are
    converted to Annex B before being fed to the raw codec context.

    Parameters
    ----------
    batch:
        Field batch holding the encoded video column.
    rows:
        Physical rows of the batch to extract.
    video_codec:
        Codec of the samples; H.264 samples are converted to Annex B. `None` leaves samples unchanged.

    """
    column = batch.rows(rows.start, rows.stop)
    samples: list[bytes] = []
    sample_rows: list[int] = []
    for row in rows:
        sample_bytes = bytes(_flatten_blob(column, row - rows.start))
        if not sample_bytes:
            continue
        if video_codec is VideoCodec.H264 and not is_annex_b(sample_bytes):
            sample_bytes = length_prefixed_to_annex_b(sample_bytes)
        samples.append(sample_bytes)
        sample_rows.append(row)
    return samples, sample_rows


class VideoFrameDecoder(ColumnDecoder[DecodedValue], Generic[_OutputFormatT]):
    """
    Compressed video random access via keyframe-aware fetching.

    The loader finds the preceding keyframe in the required sibling
    `is_keyframe` component on the `VideoStream` archetype, derived from
    `Field.path` (e.g. `/cam:VideoStream:sample` pairs with
    `/cam:VideoStream:is_keyframe`). Populate these markers when logging or
    with `LazyChunkStream.collect(optimize=…)`.

    When all selected fields share a dense, zero-based integer frame grid and
    videos have regularly spaced keyframes, pass
    `timeline_sampling=TimeAlignedSampling(keyframe_interval=…)` to the dataset to calculate
    decode starts using the declared interval. See
    [`TimeAlignedSampling`][rerun.experimental.dataloader.TimeAlignedSampling] for the data requirements.

    Samples may be raw H.264 AVC1/AVCC (length-prefixed NAL units) or Annex B;
    the format is detected automatically per sample.

    Overlapping requests share one decode pass. For sparse windows the decoder
    skips unrequested packets whenever it can resume at a verified keyframe.
    A later batch that extends the same packet sequence can reuse the open
    codec context and decode only the new packets.

    With `output_format="rgb"`, a
    [`Field.window`][rerun.experimental.dataloader.Field] returns one frame
    per explicit offset as a `[T, 3, H, W]` tensor. With
    `output_format="yuv420p"`, it returns a [`Yuv420Frame`][rerun.experimental.dataloader.Yuv420Frame] whose Y and UV
    planes remain in YUV form until collation and device transfer.

    Returns `None` when the resolved window does not start with a decodable
    keyframe, for example before the video's first frame or with incorrect
    keyframe markers. Map-dataset consumers must handle `None` before
    stacking.
    """

    @overload
    def __init__(
        self: VideoFrameDecoder[Literal["rgb"]],
        *,
        codec: str = "h264",
        max_decoder_sessions: int = 8,
        thread_count: int = 1,
        window_storage: Literal["copy", "view"] = "copy",
        output_format: Literal["rgb"] = "rgb",
        backend: Literal["pyav", "torchcodec"] = "pyav",
        device: str | torch.device = "cpu",
    ) -> None: ...

    @overload
    def __init__(
        self: VideoFrameDecoder[Literal["yuv420p"]],
        *,
        codec: str = "h264",
        max_decoder_sessions: int = 8,
        thread_count: int = 1,
        window_storage: Literal["copy", "view"] = "copy",
        output_format: Literal["yuv420p"],
        backend: Literal["pyav", "torchcodec"] = "pyav",
        device: str | torch.device = "cpu",
    ) -> None: ...

    def __init__(
        self,
        *,
        codec: str = "h264",
        max_decoder_sessions: int = 8,
        thread_count: int = 1,
        window_storage: Literal["copy", "view"] = "copy",
        output_format: Literal["rgb", "yuv420p"] = "rgb",
        backend: Literal["pyav", "torchcodec"] = "pyav",
        device: str | torch.device = "cpu",
    ) -> None:
        """
        Construct a decoder for a compressed video column.

        Parameters
        ----------
        codec:
            Video codec of the encoded samples (e.g. `"h264"`).
        max_decoder_sessions:
            Upper bound on the number of live codec contexts kept in the LRU cache.
            Set to 0 to disable session reuse.
        thread_count:
            FFmpeg decode thread count. `0` leaves thread selection to FFmpeg,
            while `1` requests single-threaded decoding and remains the default
            for a predictable thread budget. For H.264 and H.265, values greater
            than 1 enable frame threading, which decodes several frames concurrently
            but prevents decoder-session reuse because delayed frames must be
            flushed at the end of each decode run.
        window_storage:
            How windowed outputs are materialized. `"copy"` returns independent
            tensors. `"view"` stores each unique decoded frame once per decode
            run and returns views for contiguous windows. Overlapping views share
            storage and must not be mutated in place before collation.
        output_format:
            `"rgb"` returns the existing `[3, H, W]` `uint8` tensor.
            `"yuv420p"` returns a compact [`Yuv420Frame`][rerun.experimental.dataloader.Yuv420Frame] without CPU RGB
            conversion. Stack it with [`Yuv420Frame.stack`][rerun.experimental.dataloader.Yuv420Frame.stack] in an
            application collate function, or use [`Yuv420Collator`][rerun.experimental.dataloader.Yuv420Collator]. Perform
            RGB conversion in the training process after transfer to the GPU.
            Combine it with `window_storage="view"` to decode overlapping
            windows directly into a shared YUV frame bank.
        backend:
            Library that decodes the samples. `"pyav"` uses [PyAV](https://pyav.basswood-io.com/).
            `"torchcodec"` uses [TorchCodec](https://meta-pytorch.org/torchcodec/)'s
            packet decoder, which needs `torchcodec>=1.0` (and therefore Python 3.11) and FFmpeg's shared libraries
            (see [installing TorchCodec](https://github.com/meta-pytorch/torchcodec#installing-torchcodec)).
            With `"torchcodec"` on the CPU, any `thread_count` other than 1 prevents
            decoder-session reuse, and `output_format="yuv420p"` supports 8-bit 4:2:0 video only.
        device:
            Where `backend="torchcodec"` decodes and returns frames: `"cpu"`, or a CUDA device for
            the GPU's NVDEC decoder, where `thread_count` has no effect. NVDEC can skip copying frames
            needed only as references. This helps when requested frames are far from their keyframes
            or spaced far apart within a GOP. On the GPU, video without color tags may
            report BT.601 and limited range, which `Yuv420Frame.to_rgb` assumes for it anyway. NVDEC
            holds back a frame, so GPU decoding never reuses decoder sessions. Each DataLoader worker
            decodes in its own CUDA context and returns CUDA tensors, so use `spawn` workers,
            `pin_memory=False`, and each rank's own device, e.g. `f"cuda:{local_rank}"`. The GPU
            switches between those contexts and a model training on it, which can slow training:
            compare training throughput with and without GPU decoding. PyAV decodes on the CPU only.

        Raises
        ------
        ImportError
            With `backend="torchcodec"`, if `torchcodec>=1.0` or FFmpeg's shared libraries can't be loaded.

        """
        if max_decoder_sessions < 0:
            raise ValueError(f"max_decoder_sessions must be non-negative, got {max_decoder_sessions}")
        if thread_count < 0:
            raise ValueError(f"thread_count must be non-negative, got {thread_count}")
        if window_storage not in ("copy", "view"):
            raise ValueError(f"window_storage must be 'copy' or 'view', got {window_storage!r}")
        if output_format not in ("rgb", "yuv420p"):
            raise ValueError(f"output_format must be 'rgb' or 'yuv420p', got {output_format!r}")
        if backend not in ("pyav", "torchcodec"):
            raise ValueError(f"backend must be 'pyav' or 'torchcodec', got {backend!r}")
        device = torch.device(device)
        if backend == "pyav" and device.type != "cpu":
            raise ValueError(f"backend='pyav' decodes on the CPU only, got device='{device}'; use backend='torchcodec'")
        if device.type not in ("cpu", "cuda"):
            raise ValueError(f"device must be a CPU or CUDA device, got '{device}'")
        if device.type == "cuda" and not torch.cuda.is_available():
            raise ValueError(f"device='{device}' needs a CUDA GPU, but none is available")
        self.codec = codec
        self.window_storage = window_storage
        self.output_format = output_format
        self.backend = backend
        self.device = device
        if backend == "torchcodec":
            from ._torchcodec import check_ffmpeg

            check_ffmpeg()
        # Cached: read per sample in the decode loop.
        self._video_codec = _to_video_codec(codec)
        self._max_decoder_sessions = max_decoder_sessions
        self.thread_count = thread_count

        # LRU of live decode sessions, keyed by `(segment_id, keyframe sample)`.
        self._sessions: OrderedDict[tuple[str, bytes], _DecoderSession] = OrderedDict()
        # Fields can share a decoder, so each conversion thread needs its own native context.
        self._rgb_reformatters: threading.local | None = None
        # LRU of each segment's frame size and pixel format, which a GPU decoder must be given up front.
        # Keyed by segment only: every field this decoder serves must share them within a segment.
        self._stream_formats: OrderedDict[str, tuple[int, int, str]] = OrderedDict()
        # Lifetime session-cache stats, surfaced as span attributes on every decode.
        self._cache_hits = 0
        self._cache_misses = 0

    def __repr__(self) -> str:
        options = []
        if self.thread_count != 1:
            options.append(f"thread_count={self.thread_count}")
        if self.window_storage == "view":
            options.append("window_storage='view'")
        if self.output_format == "yuv420p":
            options.append("output_format='yuv420p'")
        if self.backend == "torchcodec":
            options.append("backend='torchcodec'")
        if self.device.type != "cpu":
            options.append(f"device='{self.device}'")
        suffix = f", {', '.join(options)}" if options else ""
        return f"VideoFrameDecoder(codec={self.codec!r}{suffix})"

    def __getstate__(self) -> dict[str, Any]:
        """Drop native codec and conversion contexts, which cannot be pickled. Cache stats restart per process."""
        state = self.__dict__.copy()
        state["_sessions"] = OrderedDict()
        state["_rgb_reformatters"] = None
        state["_cache_hits"] = 0
        state["_cache_misses"] = 0
        return state

    def prior_keyframe_path(self, field_path: str) -> str | None:
        prefix, sep, _ = field_path.rpartition(":")
        if not sep:
            return None
        return f"{prefix}:is_keyframe"

    @overload
    def decode(
        self: VideoFrameDecoder[Literal["rgb"]],
        batch: FieldBatch,
        requests: Sequence[DecodeRequest],
    ) -> Sequence[torch.Tensor | None]: ...

    @overload
    def decode(
        self: VideoFrameDecoder[Literal["yuv420p"]],
        batch: FieldBatch,
        requests: Sequence[DecodeRequest],
    ) -> Sequence[Yuv420Frame | None]: ...

    @overload
    def decode(
        self,
        batch: FieldBatch,
        requests: Sequence[DecodeRequest],
    ) -> Sequence[DecodedValue | None]: ...

    @with_tracing("VideoFrameDecoder.decode")
    def decode(
        self,
        batch: FieldBatch,
        requests: Sequence[DecodeRequest],
    ) -> Sequence[DecodedValue | None]:
        """
        Decode each request's frame or frame window, feeding every GOP once.

        Parameters
        ----------
        batch:
            One field's fetched video column for the whole fetch block.
        requests:
            Samples to decode, in row order, each naming its decode and output rows.

        Raises
        ------
        NotImplementedError
            With `backend="torchcodec"` and `output_format="yuv420p"`, if the video is not 8-bit 4:2:0.

        """
        out: list[DecodedValue | None] = [None] * len(requests)
        if batch.select is not None:
            # A selector may change row counts, which breaks the row <-> sample
            # mapping the GOP batching relies on; decode per request instead.
            for i, request in enumerate(requests):
                if request.starts_at_keyframe:
                    out[i] = self._decode_selected(batch, request)
            return out

        runs = _decode_runs(requests)
        set_current_span_attributes({
            "rerun.dataloader.video.gop_runs": len(runs),
        })
        for request_positions in runs:
            self._try_decode_run(batch, requests, request_positions, out=out)
        return out

    def _try_decode_run(
        self,
        batch: FieldBatch,
        requests: Sequence[DecodeRequest],
        request_positions: list[int],
        *,
        out: list[DecodedValue | None],
    ) -> None:
        """
        Decode one GOP run, leaving its outputs unresolved when its encoded data is invalid.

        Parameters
        ----------
        batch:
            Field batch holding the encoded video column.
        requests:
            All requests of the decode call.
        request_positions:
            Positions in `requests` that form this run.
        out:
            Output list, indexed like `requests`, that decoded values are written into.

        """
        try:
            self._decode_run(batch, requests, request_positions, out=out)
        except (av.FFmpegError, ValueError):
            pass

    def _decode_run(
        self,
        batch: FieldBatch,
        requests: Sequence[DecodeRequest],
        request_positions: list[int],
        *,
        out: list[DecodedValue | None],
    ) -> None:
        """
        Decode one run of requests whose windows form a contiguous row range.

        Parameters
        ----------
        batch:
            Field batch holding the encoded video column.
        requests:
            All requests of the decode call.
        request_positions:
            Positions in `requests` that form this run; they share a segment and chain into one row window.
        out:
            Output list, indexed like `requests`, that decoded values are written into.

        """
        segment_id = requests[request_positions[0]].segment_id

        # 1. Extract one continuous packet sequence for the run.
        # A run's windows chain into one contiguous row window, so its row
        # span is just the union of its requests' spans.
        run_start = min(requests[position].decode_row_indices[0] for position in request_positions)
        run_stop = max(requests[position].decode_row_indices[-1] for position in request_positions) + 1

        # Parallel lists of codec-ready packets and their source Arrow row indices.
        samples, sample_rows = _extract_video_samples(
            batch,
            range(run_start, run_stop),
            video_codec=self._video_codec,
        )
        if not samples:
            return
        # Validate the starting packet when this codec has a keyframe detector.
        if self._is_keyframe(samples[0]) is False:
            return

        # 2. Map physical Arrow rows to positions in the non-empty packet sequence.
        # Multiple output slots may resolve to the same latest packet.
        packet_row_indices = np.asarray(sample_rows, dtype=np.int64)
        output_slots_by_packet_position: dict[int, list[tuple[int, int]]] = {}
        frames_by_request_position: dict[int, list[DecodedValue | None]] = {}
        use_views = batch.is_windowed and self.window_storage == "view"
        view_packet_positions_by_request: dict[int, list[int | None]] | None = {} if use_views else None
        for request_position in request_positions:
            request = requests[request_position]
            frames_by_request_position[request_position] = [None] * len(request.output_row_indices)
            if view_packet_positions_by_request is not None:
                view_packet_positions_by_request[request_position] = [None] * len(request.output_row_indices)
            for output_slot, output_row in enumerate(request.output_row_indices):
                packet_position = int(np.searchsorted(packet_row_indices, output_row, side="right")) - 1
                if packet_position < 0 or int(packet_row_indices[packet_position]) < request.decode_row_indices[0]:
                    continue
                output_slots_by_packet_position.setdefault(packet_position, []).append((request_position, output_slot))
                if view_packet_positions_by_request is not None:
                    view_packet_positions_by_request[request_position][output_slot] = packet_position

        if not output_slots_by_packet_position:
            return

        # 3. Capture each requested packet once across all overlapping windows.
        wanted_packet_positions = sorted(output_slots_by_packet_position)
        packets_to_decode = samples[: wanted_packet_positions[-1] + 1]
        captured_frame_bank: DecodedValue | None = None
        captured_frame_bank_compatible = True
        captured_frame_bank_written: set[int] = set()
        capture_frame_fn: Callable[[int, _Frame], DecodedValue] | None = None
        if use_views and self.output_format == "yuv420p":
            bank_position_by_packet = {packet_position: i for i, packet_position in enumerate(wanted_packet_positions)}

            def capture_yuv420_frame(packet_position: int, frame: _Frame) -> Yuv420Frame:
                nonlocal captured_frame_bank, captured_frame_bank_compatible
                planes = _yuv420_planes(frame)
                color_space = self._frame_color_space(frame)
                color_range = self._frame_color_range(frame)
                y_shape: tuple[int, int, int] = (1, planes[0].shape[0], planes[0].shape[1])
                uv_shape: tuple[int, int, int] = (2, planes[1].shape[0], planes[1].shape[1])
                if captured_frame_bank is None:
                    captured_frame_bank = Yuv420Frame(
                        y=torch.empty(
                            (len(wanted_packet_positions), *y_shape), dtype=torch.uint8, device=planes[0].device
                        ),
                        uv=torch.empty(
                            (len(wanted_packet_positions), *uv_shape), dtype=torch.uint8, device=planes[0].device
                        ),
                        color_space=color_space,
                        color_range=color_range,
                    )
                bank = cast("Yuv420Frame", captured_frame_bank)
                if (
                    tuple(bank.y.shape[1:]) != y_shape
                    or tuple(bank.uv.shape[1:]) != uv_shape
                    or bank.color_space != color_space
                    or bank.color_range != color_range
                ):
                    captured_frame_bank_compatible = False
                    return self._frame_to_yuv420(frame)
                bank_position = bank_position_by_packet[packet_position]
                tensor = Yuv420Frame(
                    y=bank.y[bank_position],
                    uv=bank.uv[bank_position],
                    color_space=color_space,
                    color_range=color_range,
                )
                self._copy_yuv420_planes(planes, tensor)
                captured_frame_bank_written.add(packet_position)
                return tensor

            capture_frame_fn = capture_yuv420_frame
        elif view_packet_positions_by_request is not None and self.output_format == "rgb":
            bank_position_by_packet = {packet_position: i for i, packet_position in enumerate(wanted_packet_positions)}
            # Allocate a bank only when at least one output can share a contiguous slice.
            has_view_window = any(
                positions
                and all(position is not None for position in positions)
                and all(
                    bank_position_by_packet[right] == bank_position_by_packet[left] + 1
                    for left, right in pairwise(cast("list[int]", positions))
                )
                for positions in view_packet_positions_by_request.values()
            )
            if has_view_window:

                def capture_rgb_frame(packet_position: int, frame: _Frame) -> torch.Tensor:
                    nonlocal captured_frame_bank, captured_frame_bank_compatible
                    rgb: torch.Tensor = self._frame_to_tensor(frame)
                    if captured_frame_bank is None:
                        captured_frame_bank = torch.empty(
                            (len(wanted_packet_positions), *rgb.shape), dtype=rgb.dtype, device=rgb.device
                        )
                    bank = cast("torch.Tensor", captured_frame_bank)
                    if bank.shape[1:] != rgb.shape:
                        captured_frame_bank_compatible = False
                        return rgb
                    tensor = bank[bank_position_by_packet[packet_position]]
                    tensor.copy_(rgb)
                    captured_frame_bank_written.add(packet_position)
                    return tensor

                capture_frame_fn = capture_rgb_frame

        decoded_frames_by_packet_position = self._feed_run(
            segment_id,
            packets_to_decode,
            wanted_packet_positions,
            capture_frame=capture_frame_fn,
        )
        if decoded_frames_by_packet_position is None:
            # Delayed stream with multiple wanted frames: emission order didn't
            # map 1:1 to samples, so decode each wanted frame separately from
            # the run's keyframe.
            decoded_frames_by_packet_position = {}
            for packet_position in wanted_packet_positions:
                frame = self._feed_last(
                    segment_id,
                    samples[: packet_position + 1],
                    capture_frame=capture_frame_fn,
                )
                if frame is not None:
                    decoded_frames_by_packet_position[packet_position] = frame

        _record_video_frames(output=len(decoded_frames_by_packet_position))

        if view_packet_positions_by_request is not None and self._try_emit_view_windows(
            packet_positions_by_request=view_packet_positions_by_request,
            wanted_packet_positions=wanted_packet_positions,
            decoded_frames_by_packet_position=decoded_frames_by_packet_position,
            captured_frame_bank=captured_frame_bank,
            captured_frame_bank_compatible=captured_frame_bank_compatible,
            captured_frame_bank_written=captured_frame_bank_written,
            out=out,
        ):
            return

        # 4. Scatter captured frames back into each request's ordered output slots.
        for packet_position, tensor in decoded_frames_by_packet_position.items():
            for use, (request_position, output_slot) in enumerate(output_slots_by_packet_position[packet_position]):
                # Each capture is a fresh frame, so only its repeat unwindowed outputs need their own copy.
                frames_by_request_position[request_position][output_slot] = (
                    tensor if batch.is_windowed or use == 0 else tensor.clone()
                )

        for request_position, frames in frames_by_request_position.items():
            if any(frame is None for frame in frames):
                continue
            resolved = cast("list[DecodedValue]", frames)

            if batch.is_windowed:
                if any(not _decoded_frames_are_compatible(frame, resolved[0]) for frame in resolved[1:]):
                    continue
                out[request_position] = _stack_decoded_frames(resolved)
            else:
                out[request_position] = resolved[0]

    @staticmethod
    def _try_emit_view_windows(
        *,
        packet_positions_by_request: dict[int, list[int | None]],
        wanted_packet_positions: list[int],
        decoded_frames_by_packet_position: dict[int, DecodedValue],
        captured_frame_bank: DecodedValue | None,
        captured_frame_bank_compatible: bool,
        captured_frame_bank_written: set[int],
        out: list[DecodedValue | None],
    ) -> bool:
        """
        Populate view-mode outputs from one shared frame bank when at least one window is contiguous.

        Parameters
        ----------
        packet_positions_by_request:
            Packet position for each output slot, keyed by request position; `None` where a slot has no
            packet.
        wanted_packet_positions:
            Ascending packet positions the run wanted decoded.
        decoded_frames_by_packet_position:
            Captured frame for each decoded packet position.
        captured_frame_bank:
            Frame bank that frames may have been captured into directly, if one was allocated.
        captured_frame_bank_compatible:
            Whether every captured frame fitted the bank's shape and color metadata.
        captured_frame_bank_written:
            Packet positions whose frames were written into the bank.
        out:
            Output list, indexed by request position, that windows are written into.

        """
        decoded_packet_positions = [
            position for position in wanted_packet_positions if position in decoded_frames_by_packet_position
        ]
        bank_index_by_packet_position = {
            packet_position: bank_index for bank_index, packet_position in enumerate(decoded_packet_positions)
        }

        # Translate each fully decoded request from packet positions into frame-bank indices.
        bank_indices_by_request: dict[int, list[int]] = {}
        view_slices_by_request: dict[int, slice] = {}
        for request_position, packet_positions in packet_positions_by_request.items():
            if any(position is None or position not in bank_index_by_packet_position for position in packet_positions):
                continue
            resolved_packet_positions = cast("list[int]", packet_positions)
            bank_indices = [bank_index_by_packet_position[position] for position in resolved_packet_positions]
            bank_indices_by_request[request_position] = bank_indices

            start = bank_indices[0]
            if all(bank_index == start + offset for offset, bank_index in enumerate(bank_indices)):
                view_slices_by_request[request_position] = slice(start, start + len(bank_indices))

        # Building a shared bank only pays off when at least one request can use a slice view.
        if not view_slices_by_request:
            return False

        bank_frames = [decoded_frames_by_packet_position[position] for position in decoded_packet_positions]
        if not bank_frames or not all(
            _decoded_frames_are_compatible(frame, bank_frames[0]) for frame in bank_frames[1:]
        ):
            return False

        # Frames may have been captured directly into the correctly ordered bank.
        captured_bank_ready = (
            captured_frame_bank is not None
            and captured_frame_bank_compatible
            and decoded_packet_positions == wanted_packet_positions
            and len(captured_frame_bank_written) == len(wanted_packet_positions)
        )
        if captured_bank_ready:
            assert captured_frame_bank is not None
            frame_bank: DecodedValue = captured_frame_bank
        else:
            frame_bank = _stack_decoded_frames(bank_frames)

        for request_position, bank_indices in bank_indices_by_request.items():
            view_slice = view_slices_by_request.get(request_position)
            if view_slice is not None:
                out[request_position] = _slice_decoded_frame(frame_bank, view_slice)
            else:
                out[request_position] = _stack_decoded_frames([
                    _slice_decoded_frame(frame_bank, bank_index) for bank_index in bank_indices
                ])
        return True

    def _decode_blocks(self, samples: Sequence[bytes], wanted: Sequence[int]) -> list[range]:
        """
        Return the packet ranges needed to decode all requested frames.

        Parameters
        ----------
        samples:
            Encoded packets in decode order, starting at a keyframe.
        wanted:
            Sorted, unique positions in `samples` whose frames to capture.

        """
        blocks: list[range] = []
        start = 0
        for previous, target in pairwise(wanted):
            # Only a keyframe strictly after the next packet lets us skip any work.
            for position in range(target, previous + 1, -1):
                if self._is_keyframe(samples[position]):
                    blocks.append(range(start, previous + 1))
                    start = position
                    break
        blocks.append(range(start, wanted[-1] + 1))
        return blocks

    def _feed_run(
        self,
        segment_id: str,
        feed: list[bytes],
        wanted: list[int],
        *,
        allow_discard: bool = True,
        capture_frame: Callable[[int, _Frame], DecodedValue] | None = None,
    ) -> dict[int, DecodedValue] | None:
        """
        Feed *feed* through a (possibly cached) session, capturing the frames at *wanted* positions.

        `wanted` holds ascending sample positions into `feed`, ending at
        `len(feed) - 1`. For delay-free streams (one frame out per packet in)
        the codec context is kept open, and a later call whose window extends
        this one decodes only the new packets.

        Returns `None` when the stream turns out to be delayed (B-frames or
        pipelining) and more than the final frame was wanted: emitted frames
        then don't map 1:1 to samples, and the caller must decode per request.

        Parameters
        ----------
        segment_id:
            Segment the samples come from; part of the session cache key.
        feed:
            Encoded samples starting at a keyframe, in decode order.
        wanted:
            Ascending positions in `feed` whose frames to capture, ending at `len(feed) - 1`.
        allow_discard:
            Disable when replaying a reordered stream, where the final displayed frame may come from any packet.
        capture_frame:
            Converts a wanted frame, given its position, to the output value. `None` uses the configured
            output format.

        """
        window_samples = len(feed)
        # Decoder positions count only packets fed. Captures and output slots use
        # the original packet positions, even when a single session spans gaps.
        wanted_by_position = {pos: pos for pos in wanted}
        if self._video_codec is not None and wanted[-1] - wanted[0] + 1 != len(wanted):
            blocks = self._decode_blocks(feed, wanted)
            if len(blocks) > 1:
                positions = [pos for block in blocks for pos in block]
                feed = [feed[pos] for pos in positions]
                wanted_by_position = {i: pos for i, pos in enumerate(positions) if pos in wanted_by_position}

        session_key = (segment_id, feed[0])
        session = self._sessions.pop(session_key, None)
        if (
            session is not None
            and _starts_with(feed, session.fed_samples)
            # A frame before the session's last emitted one was already
            # discarded; only a fresh context can replay it.
            and wanted[0] >= session.frames_emitted - 1
        ):
            self._cache_hits += 1
        else:
            self._cache_misses += 1
            session = _DecoderSession(self._create_context(segment_id, feed[0]))

        total = self._cache_hits + self._cache_misses
        set_current_span_attributes({
            "rerun.dataloader.video.session_cache_hits": self._cache_hits,
            "rerun.dataloader.video.session_cache_misses": self._cache_misses,
            "rerun.dataloader.video.session_cache_hit_rate": self._cache_hits / total,
            "rerun.dataloader.video.session_cache_miss_rate": self._cache_misses / total,
            "rerun.dataloader.video.window_samples": window_samples,
            "rerun.dataloader.video.packets_fed": len(feed) - len(session.fed_samples),
            "rerun.dataloader.video.frames_wanted": len(wanted),
        })

        frame_capture: Callable[[int, _Frame], DecodedValue]
        if capture_frame is None:

            def default_capture(_position: int, frame: _Frame) -> DecodedValue:
                return self._frame_to_output(frame)

            frame_capture = default_capture
        else:
            frame_capture = capture_frame

        if (
            self.device.type == "cuda"
            and allow_discard
            and len(wanted_by_position) < len(feed)
            and not session.fed_samples
        ):
            selected, packets_fed = _decode_cuda_window(
                cast("TorchCodecContext", session.context), feed, wanted_by_position, capture_frame=frame_capture
            )
            _record_video_frames(decoded=packets_fed)
            if selected is not None:
                set_current_span_attributes({
                    "rerun.dataloader.video.session_kept": False,
                    "rerun.dataloader.video.live_sessions": len(self._sessions),
                })
                return selected

            # Unreliable timestamps require a fresh pass with every output available for positional matching.
            set_current_span_attributes({"rerun.dataloader.video.packets_fed": packets_fed + len(feed)})
            session = _DecoderSession(self._create_context(segment_id, feed[0]))

        captured: dict[int, DecodedValue] = {}
        saw_reordered_frame = False
        frames_decoded = 0

        def receive_frame(frame: _Frame) -> None:
            nonlocal frames_decoded, saw_reordered_frame
            frames_decoded += 1
            pos = session.frames_emitted
            session.frames_emitted += 1
            session.last_frame = frame
            saw_reordered_frame |= _is_reordered(frame, pos)
            if (packet_position := wanted_by_position.get(pos)) is not None:
                captured[packet_position] = frame_capture(packet_position, frame)

        last_position = wanted_by_position.get(session.frames_emitted - 1)
        if session.last_frame is not None and last_position is not None:
            # The session's last emitted frame is still at hand (repeated target).
            captured[last_position] = frame_capture(last_position, session.last_frame)

        # The session stays popped while feeding, so a raising packet can't
        # leave a corrupt context behind.
        for position in range(len(session.fed_samples), len(feed)):
            for frame in _decode_sample(session.context, feed[position], position):
                receive_frame(frame)
        session.fed_samples = feed

        uses_frame_threading = self.thread_count > 1 and _decoder_name(self.codec) in {"h264", "hevc"}
        if session.frames_emitted == len(feed) and not uses_frame_threading:
            # Delay-free stream: emission order matched sample order, so every
            # captured frame is correct. Keep the context open for extension.
            self._sessions[session_key] = session
            evicted = 0
            while len(self._sessions) > self._max_decoder_sessions:
                self._sessions.popitem(last=False)
                evicted += 1
            set_current_span_attributes({
                "rerun.dataloader.video.session_kept": True,
                "rerun.dataloader.video.sessions_evicted": evicted,
                "rerun.dataloader.video.live_sessions": len(self._sessions),
            })
            _record_video_frames(decoded=frames_decoded)
            return captured

        # Frame threading pipelines several packets before emitting their
        # corresponding frames. Drain the pipeline once and assign those frames
        # the next sequential positions. Rerun VideoStream samples require
        # DTS == PTS, so this mapping is valid unless the stream contains
        # unsupported B-frames.
        set_current_span_attributes({
            "rerun.dataloader.video.session_kept": False,
            "rerun.dataloader.video.live_sessions": len(self._sessions),
        })
        for frame in _decode_sample(session.context, None, len(feed)):
            receive_frame(frame)

        if session.frames_emitted == len(feed) and not saw_reordered_frame:
            _record_video_frames(decoded=frames_decoded)
            return captured

        # Decode order differs from presentation order, so emitted frames don't
        # map 1:1 to samples. Replay through the requested position and take
        # the final displayed frame.
        if wanted != [len(feed) - 1]:
            _record_video_frames(decoded=frames_decoded)
            return None
        target_frame = session.last_frame
        if target_frame is None:
            _record_video_frames(decoded=frames_decoded)
            return {}
        position = len(feed) - 1
        _record_video_frames(decoded=frames_decoded)
        return {position: frame_capture(position, target_frame)}

    def _feed_last(
        self,
        segment_id: str,
        feed: list[bytes],
        *,
        capture_frame: Callable[[int, _Frame], DecodedValue] | None = None,
    ) -> DecodedValue | None:
        """
        Feed *feed* through a (possibly cached) session and return its final frame, if any.

        Unlike a multi-frame `_feed_run`, the final frame is the last frame the
        codec emits, so on a delayed stream the flush can serve it directly.

        Parameters
        ----------
        segment_id:
            Segment the samples come from; part of the session cache key.
        feed:
            Encoded samples starting at a keyframe, in decode order.
        capture_frame:
            Converts the final frame, given its position, to the output value. `None` uses the configured
            output format.

        """
        captured = self._feed_run(segment_id, feed, [len(feed) - 1], allow_discard=False, capture_frame=capture_frame)
        return None if captured is None else captured.get(len(feed) - 1)

    def _decode_selected(self, batch: FieldBatch, request: DecodeRequest) -> DecodedValue | None:
        """
        Decode one request whose context went through a row-preserving selector.

        Parameters
        ----------
        batch:
            Field batch whose selector is applied to the decode rows.
        request:
            Request to decode.

        """
        decode_rows = batch.take_decode_rows(request)
        if len(decode_rows) != len(request.decode_row_indices):
            raise ValueError(
                f"Selector returned {len(decode_rows)} rows for {len(request.decode_row_indices)} video context rows; "
                "video decoding requires a selector that preserves row count"
            )
        row_positions = {row: position for position, row in enumerate(request.decode_row_indices)}
        output_row_indices = tuple(row_positions[row] for row in request.output_row_indices)
        adjusted = DecodeRequest(
            sample_position=request.sample_position,
            segment_id=request.segment_id,
            index_value=request.index_value,
            decode_row_indices=tuple(range(len(decode_rows))),
            output_row_indices=output_row_indices,
            starts_at_keyframe=request.starts_at_keyframe,
        )
        out: list[DecodedValue | None] = [None]
        self._try_decode_run(FieldBatch(column=decode_rows, is_windowed=batch.is_windowed), [adjusted], [0], out=out)
        return out[0]

    def _is_keyframe(self, sample: bytes) -> bool | None:
        """Whether *sample* can boot the decoder, or `None` if we have no detector for this codec."""
        if self._video_codec is None:
            return None
        try:
            return detect_gop_start(sample, self._video_codec)
        except ValueError:
            # Malformed GOP-start candidate (e.g. unparsable SPS): can't bootstrap from it.
            return False

    def _create_context(self, segment_id: str, keyframe: bytes) -> av.VideoCodecContext | TorchCodecContext:
        """
        A fresh raw-packet decoder (no container) for the GOP that starts with `keyframe`.

        Parameters
        ----------
        segment_id:
            Segment the GOP belongs to; keys the cached stream format for GPU decoding.
        keyframe:
            Encoded keyframe sample that starts the GOP.

        """
        match self.backend:
            case "torchcodec":
                from ._torchcodec import TorchCodecContext, read_stream_format

                codec = _ffmpeg_codec_name(self.codec)
                stream_format = None
                if self.device.type != "cpu":
                    stream_format = self._stream_formats.pop(segment_id, None) or read_stream_format(codec, keyframe)
                    self._stream_formats[segment_id] = stream_format
                    if len(self._stream_formats) > _MAX_STREAM_FORMATS:
                        self._stream_formats.popitem(last=False)
                return TorchCodecContext(
                    codec, thread_count=self.thread_count, device=self.device, stream_format=stream_format
                )
            case "pyav":
                decoder_name = _decoder_name(self.codec)
                context = cast("av.VideoCodecContext", av.CodecContext.create(decoder_name, "r"))
                context.thread_count = self.thread_count
                if self.thread_count > 1 and decoder_name in {"h264", "hevc"}:
                    context.thread_type = "FRAME"
                if decoder_name == "libdav1d":
                    # dav1d delays output for pipelining by default; the session fast
                    # path needs one frame out per packet in.
                    context.options = {"max_frame_delay": "1"}
                return context
            case _:
                assert_never(self.backend)

    def _frame_to_output(self, frame: _Frame) -> DecodedValue:
        """Convert a decoded frame to the configured public representation."""
        if self.output_format == "yuv420p":
            return self._frame_to_yuv420(frame)
        return self._frame_to_tensor(frame)

    def _frame_to_tensor(self, frame: _Frame) -> torch.Tensor:
        """Convert a decoded frame to a `(3, H, W)` uint8 tensor that never shares memory with `frame`."""
        reformatters = self._rgb_reformatters
        if reformatters is None:
            reformatters = self._rgb_reformatters = threading.local()
        reformatter = getattr(reformatters, "rgb", None)
        if not isinstance(frame, av.VideoFrame):
            if reformatter is None:
                from torchcodec.decoders import ColorConverter

                reformatter = reformatters.rgb = ColorConverter(device=self.device)
            return reformatter.convert(frame).data
        if reformatter is None:
            reformatter = reformatters.rgb = VideoReformatter()
        rgb = reformatter.reformat(frame, format="rgb24")
        arr = rgb.to_ndarray()
        if rgb is frame:
            # An `rgb24` input comes back as-is, and `to_ndarray` may view its buffer.
            arr = arr.copy()
        return torch.from_numpy(arr).permute(2, 0, 1)

    def _frame_to_yuv420(self, frame: _Frame) -> Yuv420Frame:
        """Copy a decoded frame's YUV420 planes without performing RGB conversion."""
        planes = _yuv420_planes(frame)
        out = Yuv420Frame(
            y=torch.empty((1, planes[0].shape[0], planes[0].shape[1]), dtype=torch.uint8, device=planes[0].device),
            uv=torch.empty((2, planes[1].shape[0], planes[1].shape[1]), dtype=torch.uint8, device=planes[0].device),
            color_space=self._frame_color_space(frame),
            color_range=self._frame_color_range(frame),
        )
        self._copy_yuv420_planes(planes, out)
        return out

    @staticmethod
    def _frame_color_space(frame: _Frame) -> ColorSpace:
        """Map FFmpeg matrix-coefficient metadata to the conversion helper's supported spaces."""
        if isinstance(frame, av.VideoFrame):
            return _COLOR_SPACE_BY_AV_VALUE.get(int(frame.colorspace), "unspecified")
        return _COLOR_SPACE_BY_AV_NAME.get(frame.color_space, "unspecified")

    @staticmethod
    def _frame_color_range(frame: _Frame) -> ColorRange:
        """Map FFmpeg range metadata to full, limited, or explicitly unspecified."""
        if isinstance(frame, av.VideoFrame):
            color_range = _COLOR_RANGE_BY_AV_VALUE.get(int(frame.color_range))
            pixel_format = frame.format.name
        else:
            color_range = _COLOR_RANGE_BY_AV_NAME.get(frame.color_range)
            pixel_format = frame.pixel_format
        if color_range is not None:
            return color_range
        # The deprecated yuvj family encodes full range in the pixel format
        # when AVFrame.color_range itself is unspecified.
        if pixel_format.startswith("yuvj"):
            return "full"
        return "unspecified"

    @staticmethod
    def _copy_yuv420_planes(planes: Sequence[torch.Tensor], out: Yuv420Frame) -> None:
        """
        Copy the Y, U, and V planes from `_yuv420_planes` into `out`.

        Parameters
        ----------
        planes:
            Y, U, and V planes, as returned by `_yuv420_planes`.
        out:
            Frame whose `y` and `uv` tensors receive the planes.

        """
        for plane, destination in zip(planes, (out.y[0], out.uv[0], out.uv[1]), strict=True):
            destination.copy_(plane)
