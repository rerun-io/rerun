---
title: Post-quantum TLS key exchange by default
type: misc
---

The Viewer, CLI and SDKs now offer the hybrid post-quantum key exchange `X25519MLKEM768` on every TLS connection, and fall back to `X25519` when the server does not support it.
The TLS crypto library is now `aws-lc-rs` instead of `ring`, so building Rerun from source needs a C compiler.
Rust applications that install their own `rustls` crypto provider keep it; applications that relied on `ring` being picked automatically must now install a provider at startup.
