"""Video decoding with torchcodec, the alternative to PyAV in `VideoFrameDecoder`."""

from __future__ import annotations

from fractions import Fraction
from typing import TYPE_CHECKING

import torch

try:
    import torchcodec
    from torchcodec.decoders import Packet, VideoCodecParameters, VideoPacketDecoder
except ImportError as err:
    raise ImportError(
        "VideoFrameDecoder(backend='torchcodec') needs torchcodec>=1.0, which needs Python 3.11 or newer: "
        "pip install 'torchcodec>=1.0'"
    ) from err

if TYPE_CHECKING:
    from torchcodec.decoders import RawFrame


# FFmpeg's AV_PKT_FLAG_DISCARD keeps the picture available as a reference.
_AV_PKT_FLAG_DISCARD = 0x0004


def check_ffmpeg() -> None:
    """Raise `ImportError` unless torchcodec can load FFmpeg's shared libraries."""
    if torchcodec.ffmpeg_major_version is None:
        raise ImportError(
            "VideoFrameDecoder(backend='torchcodec') needs FFmpeg's shared libraries, which torchcodec could not load. "
            "See https://github.com/meta-pytorch/torchcodec#installing-torchcodec"
        )


class TorchCodecContext:
    """
    A raw-packet decoder that stamps each packet with its position in the fed sequence.

    A decoded frame's `pts` is therefore the position of the sample it came from.
    """

    def __init__(
        self,
        codec: str,
        *,
        thread_count: int,
        device: torch.device,
        stream_format: tuple[int, int, str] | None,
    ) -> None:
        """
        Open a decoder on `device`.

        A GPU decoder needs `stream_format`, the `(width, height, pixel_format)` of `read_stream_format`:
        without it, torchcodec silently decodes on the CPU and only uploads the frames.

        Parameters
        ----------
        codec:
            FFmpeg codec name, e.g. `"h264"` or `"hevc"`.
        thread_count:
            FFmpeg decode thread count; `0` lets FFmpeg choose.
        device:
            Device to decode on: the CPU or a CUDA device for NVDEC.
        stream_format:
            `(width, height, pixel_format)` of the stream, or `None` when unknown.

        """
        if stream_format is None:
            params = VideoCodecParameters(codec, time_base=Fraction(1))
        else:
            width, height, pixel_format = stream_format
            params = VideoCodecParameters(
                codec, time_base=Fraction(1), width=width, height=height, pixel_format=pixel_format
            )
        self._decoder = VideoPacketDecoder(params, device=device, num_ffmpeg_threads=thread_count)

    def decode(self, sample: bytes | None, position: int, *, discard: bool = False) -> list[RawFrame]:
        """
        Feed the encoded sample at *position*, or flush with `None`, and return the frames the codec emits.

        Parameters
        ----------
        sample:
            Encoded sample bytes, or `None` to drain the decoder.
        position:
            Position of the sample in the fed sequence, stamped as the packet's `pts`.
        discard:
            Decode this packet for reference only. Earlier packets can still emit frames on this call.

        """
        try:
            if sample is None:
                return self._decoder.drain()
            flags = _AV_PKT_FLAG_DISCARD if discard else 0
            return self._decoder.decode(Packet.from_bytes(sample, pts=position, flags=flags))
        except RuntimeError as err:
            raise ValueError(f"torchcodec failed to decode a video sample: {err}") from err


def read_stream_format(codec: str, keyframe: bytes) -> tuple[int, int, str]:
    """
    The width, height, and pixel format of the frames that `keyframe` starts, found by decoding it on the CPU.

    Parameters
    ----------
    codec:
        FFmpeg codec name, e.g. `"h264"` or `"hevc"`.
    keyframe:
        Encoded keyframe sample that starts the stream.

    """
    context = TorchCodecContext(codec, thread_count=1, device=torch.device("cpu"), stream_format=None)
    frames = context.decode(keyframe, 0) + context.decode(None, 1)
    if not frames:
        raise ValueError("the video keyframe decoded to no frame")
    return frames[0].width, frames[0].height, frames[0].pixel_format
