---
title: Bar chart view guide
description: Compare numeric values as bars
hidden: true
---

Use a bar chart view to compare a set of numeric values at the current time.
It is useful for comparing class scores, counts, or histogram bins when the relative size of each value matters more than its history.

## Data for this view

Log numeric values as a [`BarChart`](../archetypes/bar_chart.md).

## Configure the view

See [Properties](../views/bar_chart_view.md#properties) below and the [recording layout guide](../../../visualize/inspect-recordings.md#configure-a-recording-layout-from-code).

## Common tasks

### Histograms

Use [`BarChart`](../archetypes/bar_chart.md) with precomputed bins.
`abscissa` sets the left edge of each bar, and `widths` sets the width of each bin, in X axis units:

snippet: views/bar_chart_histogram

`values` can be any numeric type.

### Spectra and other vectors that change over time

To show a vector per time step, such as an FFT spectrum, a forecast horizon, or a lidar scan line, log a new `BarChart` (or a `LineStrips2D` in a 2D view) on every time step.
Then move the time cursor to see the vector at that time.

```python
for step, spectrum in enumerate(spectra):
    rr.set_time("step", sequence=step)
    rr.log("spectrum", rr.BarChart(spectrum, abscissa=frequencies))
```

There is no waterfall or spectrogram view yet.
As a workaround, log the spectrogram as an [`Image`](../archetypes/image.md) (one column per time step), or as a [`Tensor`](../archetypes/tensor.md).
See [missing features](../../../development/roadmap.md#missing-features).

## Related

See [2D views](../views/spatial2d_view.md) for XY plots and [time series](../views/time_series_view.md) for signals over time.
