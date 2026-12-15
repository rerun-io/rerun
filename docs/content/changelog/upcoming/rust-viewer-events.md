---
title: Rust viewer event callbacks borrow events
type: breaking
---

### Rust viewer event callbacks borrow events

For `StartupOptions::on_event`, replace `Rc::new(|event: ViewerEvent| …)` with `Arc::new(|event: &ViewerEvent| …)`.
The callback must implement `Send + Sync`.
