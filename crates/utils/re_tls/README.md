# re_tls

Part of the [`rerun`](https://github.com/rerun-io/rerun) family of crates.

[![Latest version](https://img.shields.io/crates/v/re_tls.svg)](https://crates.io/crates/re_tls)
[![Documentation](https://docs.rs/re_tls/badge.svg)](https://docs.rs/re_tls)
![MIT](https://img.shields.io/badge/license-MIT-blue.svg)
![Apache](https://img.shields.io/badge/license-Apache-blue.svg)

Installs the default TLS crypto provider for Rerun processes.

The provider is `aws-lc-rs`, which offers the hybrid post-quantum key exchange `X25519MLKEM768` first and falls back to classical groups when the server does not support it.

* [`X25519MLKEM768`](https://datatracker.ietf.org/doc/draft-ietf-tls-ecdhe-mlkem/): X25519 combined with the post-quantum ML-KEM-768
* [All TLS key exchange groups](https://www.iana.org/assignments/tls-parameters/tls-parameters.xhtml#tls-parameters-8)
