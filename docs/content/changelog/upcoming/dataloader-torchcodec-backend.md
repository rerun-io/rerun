---
title: Decode dataloader video with TorchCodec
hidden: true
type: feature
---

### Decode dataloader video with TorchCodec

`VideoFrameDecoder(backend="torchcodec")` decodes `VideoStream` samples with [TorchCodec](https://meta-pytorch.org/torchcodec/) instead of PyAV, and with `device="cuda"` on the GPU's NVDEC decoder, which pays off for large frames and costly codecs such as AV1 and HEVC.
It needs `torchcodec` and FFmpeg's shared libraries, and its `yuv420p` output supports only 8-bit 4:2:0 video.
Like the rest of the [dataloader](../train/dataloader.md), it is experimental and may change; see [choosing the right decoder](../train/dataloader.md#choosing-the-right-decoder) for when the GPU pays off.
