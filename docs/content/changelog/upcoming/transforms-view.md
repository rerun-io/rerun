---
title: Transforms view
type: feature
---

### Transforms view

The transform debugging UI moved from the dev panel into a dedicated [Transforms view](../reference/types/views/transforms_view.md), allowing you to add and arrange it freely in the Viewer's blueprint.

It shows how your coordinate frames are connected as a tree, with frames as nodes and transforms as edges.
The layout direction and which types of transforms it shows can be changed in the selection panel.

Compared to the previous dev panel, this view is now linked to the rest of the Viewer.
Hovering or selecting a frame or transform highlights the entities it relates to in the other views (e.g. a robot mesh), and hovering or selecting an entity elsewhere highlights its frame and transforms.
See the video for an example:

<video width="100%" autoplay loop muted controls>
    <source src="https://static.rerun.io/487536d0ce55dd3eef86f96ad7328db7de47e458_transforms-view.mp4" type="video/mp4" />
</video>
