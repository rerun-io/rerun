//! Installs the default TLS crypto provider for Rerun processes.
//!
//! The provider prefers the hybrid post-quantum key exchange group `X25519MLKEM768`.
//!
//! * `X25519MLKEM768`: <https://datatracker.ietf.org/doc/draft-ietf-tls-ecdhe-mlkem/>
//! * All TLS key exchange groups: <https://www.iana.org/assignments/tls-parameters/tls-parameters.xhtml#tls-parameters-8>
//! * `rustls` crypto providers: <https://docs.rs/rustls/latest/rustls/crypto/struct.CryptoProvider.html>

/// Makes `aws-lc-rs` the process-wide `rustls` crypto provider, unless one is already installed.
///
/// Must be called before the first TLS connection of the process.
/// Without an installed provider, each TLS client picks its own, and `rustls` panics when it is asked to pick one itself.
///
/// A provider installed earlier by the host application is left in place.
///
/// Does nothing on `wasm32`, where the browser handles TLS.
pub fn install_default_crypto_provider() {
    #[cfg(not(target_arch = "wasm32"))]
    {
        // Fails only if a provider is already installed.
        rustls::crypto::aws_lc_rs::default_provider()
            .install_default()
            .ok();
    }
}
