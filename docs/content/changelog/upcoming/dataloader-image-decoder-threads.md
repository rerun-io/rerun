---
title: Dataloader decodes images on several threads
type: misc
---

The experimental dataloader's `ImageDecoder` now decodes the images of a fetch block concurrently.
By default each `DataLoader` worker uses an equal share of the available CPUs, up to 8 threads; pass `ImageDecoder(thread_count=…)` to choose the number of threads, or `thread_count=1` to decode on the calling thread as before.
Images are decoded with [TorchCodec](https://github.com/meta-pytorch/torchcodec), which the `dataloader` extra now requires: upgrade with `pip install --upgrade 'rerun-sdk[dataloader]'`.
Images that carry an EXIF orientation are now rotated accordingly, and palette PNGs decode to RGB.
See the [dataloader guide](../train/dataloader.md).
