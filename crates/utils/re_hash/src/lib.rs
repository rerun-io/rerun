//! Strongly typed content hashes.
//!
//! [`Sha256`] is a SHA-256 digest that prints as, and parses from, lowercase hexadecimal.
//! Where code must tell hashes of different things apart, wrap it in a newtype,
//! e.g. `struct SchemaHash(re_hash::Sha256)`.

mod sha256;

pub use self::sha256::{Sha256, Sha256Hasher, Sha256ParseError};
