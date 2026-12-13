#![cfg(not(target_arch = "wasm32"))]

#[test]
fn prefers_post_quantum_key_exchange() {
    re_tls::install_default_crypto_provider();

    let provider = rustls::crypto::CryptoProvider::get_default().expect("installed above");
    let preferred = provider.kx_groups.first().expect("at least one group");
    assert_eq!(preferred.name(), rustls::NamedGroup::X25519MLKEM768);
}
