# re_hash

Part of the [`rerun`](https://github.com/rerun-io/rerun) family of crates.

[![Latest version](https://img.shields.io/crates/v/re_hash.svg)](https://crates.io/crates/re_hash)
[![Documentation](https://docs.rs/re_hash/badge.svg)](https://docs.rs/re_hash)
![MIT](https://img.shields.io/badge/license-MIT-blue.svg)
![Apache](https://img.shields.io/badge/license-Apache-blue.svg)

Strongly typed content hashes.

`Sha256` is a SHA-256 digest that prints as, and parses from, lowercase hexadecimal.
Where code must tell hashes of different things apart, wrap it in a newtype, e.g. `struct SchemaHash(re_hash::Sha256)`.
