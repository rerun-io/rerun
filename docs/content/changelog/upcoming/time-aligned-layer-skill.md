---
title: Skill for preparing training data for time-aligned sampling
type: misc
---

The new `rerun-time-aligned-layer` skill helps agents prepare a dataset for the dataloader's `TimeAlignedSampling`: it puts every field on one frame grid, re-encodes video with a fixed keyframe interval, lays out chunks for random reads, and registers the result as a layer.
