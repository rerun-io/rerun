---
title: Fewer tooltips when hovering stacked images
type: misc
---

### Fewer tooltips when hovering stacked images

The number of tooltips shown when hovering stacked images, video frames, or grid maps in a 2D or 3D view is now limited by default:
- Images hidden behind an opaque image get no tooltip.
- Of the rest, the four with the highest draw order get one, plus a note with the number of hidden tooltips.

To show all tooltips, press and hold Alt (⌥ on Mac).

| 10 translucent layers | 10 opaque layers |
|---|---|
| <img width="450" alt="Hovering 10 translucent layers shows 4 tooltips and a note with 6 more tooltips" src="https://static.rerun.io/layers_translucent/d3278d82a1b16c2478d618d20ff0c9114bc353c4/full.png"> | <img width="450" alt="Hovering 10 opaque layers shows a tooltip for the top layer and a note with 9 more tooltips" src="https://static.rerun.io/layers_opaque/087decd9de75f658bdaa92179e9cdd43b836f878/full.png"> |
