# re_view_web

Part of the [`rerun`](https://github.com/rerun-io/rerun) family of crates.

[![Latest version](https://img.shields.io/crates/v/re_view_web.svg)](https://crates.io/crates/re_view_web)
[![Documentation](https://docs.rs/re_view_web/badge.svg)](https://docs.rs/re_view_web)
![MIT](https://img.shields.io/badge/license-MIT-blue.svg)
![Apache](https://img.shields.io/badge/license-Apache-blue.svg)

A view that shows a web page, using [`egui_webview`](https://github.com/rerun-io/egui_crates/tree/main/crates/egui_webview).
On the web it shows the page in an `<iframe>`, and on macOS in the webview of the system.
On Linux and Windows it uses CEF (Chromium), which the view offers to download when it is missing.

The viewer asks you to trust the blueprint before loading its pages.
Only approve it if you trust those pages too.

On Linux and Windows, the native viewer runs CEF without Chromium's sandbox.
A page that exploits a Chromium bug could read or change files you have access to.

The build needs nothing from CEF.
On Linux and Windows, the viewer downloads CEF into the `cef` folder of Rerun's cache directory, or into `RERUN_CEF_PATH` if set.
Delete that folder to see the download again.
