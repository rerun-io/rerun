---
title: Custom web views
type: feature
---

### Custom web views

You can now show a dashboard or an HTML report alongside your recording in both the native and web Viewers without a custom build.
Add a [`WebView`](https://ref.rerun.io/docs/python/stable/blueprint_views#rerun.blueprint.views.WebView) to your blueprint and give it a URL or [embed HTML directly](https://github.com/rerun-io/rerun/blob/main/docs/snippets/all/views/web.py).

<picture>
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/custom-web-view/0bdbb2ab310738368c83485052d96877fcadd4a2/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/custom-web-view/0bdbb2ab310738368c83485052d96877fcadd4a2/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/custom-web-view/0bdbb2ab310738368c83485052d96877fcadd4a2/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/custom-web-view/0bdbb2ab310738368c83485052d96877fcadd4a2/1200w.png">
  <img src="https://static.rerun.io/custom-web-view/0bdbb2ab310738368c83485052d96877fcadd4a2/full.png" alt="An xkcd comic displayed in a custom web view in Rerun">
</picture>

The Viewer asks you to trust the blueprint before loading its pages.
In the web Viewer, sites that block embedding in an iframe won't load.

Web views are experimental and may change.
On Linux and Windows, the native Viewer offers to download Chromium (CEF) if needed and runs it without Chromium’s sandbox.
Only load pages you trust.
