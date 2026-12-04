//! Minimal [`CryptoProvider`] for `jsonwebtoken` that supports HS256 and RS256.

use hmac::{Hmac, Mac as _};
use jsonwebtoken::crypto::{CryptoProvider, JwkUtils, JwtSigner, JwtVerifier};
use jsonwebtoken::errors::{Error, ErrorKind};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey};
use sha2::Sha256;
use signature::{Signer, Verifier};

type HmacSha256 = Hmac<Sha256>;

// --- HS256 ---

struct Hs256Signer(HmacSha256);

impl Hs256Signer {
    fn new(key: &EncodingKey) -> Result<Self, Error> {
        let inner = HmacSha256::new_from_slice(key.try_get_hmac_secret()?)
            .map_err(|hmac::digest::InvalidLength| ErrorKind::InvalidKeyFormat)?;
        Ok(Self(inner))
    }
}

impl Signer<Vec<u8>> for Hs256Signer {
    fn try_sign(&self, msg: &[u8]) -> Result<Vec<u8>, signature::Error> {
        let mut mac = self.0.clone();
        mac.update(msg);
        Ok(mac.finalize().into_bytes().to_vec())
    }
}

impl JwtSigner for Hs256Signer {
    fn algorithm(&self) -> Algorithm {
        Algorithm::HS256
    }
}

struct Hs256Verifier(HmacSha256);

impl Hs256Verifier {
    fn new(key: &DecodingKey) -> Result<Self, Error> {
        let inner = HmacSha256::new_from_slice(key.try_get_hmac_secret()?)
            .map_err(|hmac::digest::InvalidLength| ErrorKind::InvalidKeyFormat)?;
        Ok(Self(inner))
    }
}

impl Verifier<Vec<u8>> for Hs256Verifier {
    fn verify(&self, msg: &[u8], signature: &Vec<u8>) -> Result<(), signature::Error> {
        let mut mac = self.0.clone();
        mac.update(msg);
        mac.verify_slice(signature)
            .map_err(signature::Error::from_source)
    }
}

impl JwtVerifier for Hs256Verifier {
    fn algorithm(&self) -> Algorithm {
        Algorithm::HS256
    }
}

// --- RS256 ---

/// Verifies RS256 (RSA PKCS#1 v1.5 with SHA-256) JWT signatures.
///
/// `WorkOS` signs its access tokens with RS256, so we cannot pick another algorithm.
/// RSA is not quantum-safe, but forging a signature needs a quantum computer at
/// verification time: unlike key exchange, recorded tokens cannot be broken later.
#[cfg(feature = "oauth")]
struct Rs256Verifier(DecodingKey);

#[cfg(feature = "oauth")]
impl Rs256Verifier {
    fn new(key: &DecodingKey) -> Self {
        Self(key.clone())
    }
}

#[cfg(feature = "oauth")]
impl Verifier<Vec<u8>> for Rs256Verifier {
    fn verify(&self, msg: &[u8], sig: &Vec<u8>) -> Result<(), signature::Error> {
        use jsonwebtoken::DecodingKeyKind;

        // aws-lc-rs does not build for wasm.
        cfg_select! {
            target_arch = "wasm32" => { use ring as crypto; }
            _ => { use aws_lc_rs as crypto; }
        }
        use crypto::signature::{
            RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents, UnparsedPublicKey,
        };

        match self.0.kind() {
            DecodingKeyKind::SecretOrDer(bytes) => {
                UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, bytes).verify(msg, sig)
            }
            DecodingKeyKind::RsaModulusExponent { n, e } => {
                RsaPublicKeyComponents { n, e }.verify(&RSA_PKCS1_2048_8192_SHA256, msg, sig)
            }
        }
        .map_err(|crypto::error::Unspecified| {
            signature::Error::from_source("RSA signature verification failed")
        })
    }
}

#[cfg(feature = "oauth")]
impl JwtVerifier for Rs256Verifier {
    fn algorithm(&self) -> Algorithm {
        Algorithm::RS256
    }
}

// ---

fn unsupported_algorithm(algo: &Algorithm) -> Error {
    re_log::debug_panic!("DEBUG PANIC: unsupported algorithm: {algo:?}");

    ErrorKind::InvalidAlgorithm.into()
}

fn signer_factory(algorithm: &Algorithm, key: &EncodingKey) -> Result<Box<dyn JwtSigner>, Error> {
    match algorithm {
        Algorithm::HS256 => Ok(Box::new(Hs256Signer::new(key)?)),
        other => Err(unsupported_algorithm(other)),
    }
}

fn verifier_factory(
    algorithm: &Algorithm,
    key: &DecodingKey,
) -> Result<Box<dyn JwtVerifier>, Error> {
    match algorithm {
        Algorithm::HS256 => Ok(Box::new(Hs256Verifier::new(key)?)),
        #[cfg(feature = "oauth")]
        Algorithm::RS256 => Ok(Box::new(Rs256Verifier::new(key))),
        other => Err(unsupported_algorithm(other)),
    }
}

pub static PROVIDER: CryptoProvider = CryptoProvider {
    signer_factory,
    verifier_factory,
    jwk_utils: JwkUtils::new_unimplemented(),
};

/// Install our minimal [`CryptoProvider`]. Safe to call multiple times.
pub fn install() {
    PROVIDER.install_default().ok();
}

#[cfg(all(test, feature = "oauth", not(target_arch = "wasm32")))]
mod tests {
    use aws_lc_rs::rand::SystemRandom;
    use aws_lc_rs::rsa::{KeyPair, KeySize};
    use aws_lc_rs::signature::{KeyPair as _, RSA_PKCS1_SHA256, RsaPublicKeyComponents};

    use super::*;

    #[test]
    fn rs256_verifies_der_and_components_and_rejects_tampering() {
        let key_pair = KeyPair::generate(KeySize::Rsa2048).expect("RSA key generation");
        let msg = b"header.payload";
        let mut sig = vec![0; key_pair.public_modulus_len()];
        key_pair
            .sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), msg, &mut sig)
            .expect("RSA signing");

        let public_key = key_pair.public_key();
        let components = RsaPublicKeyComponents::<Vec<u8>>::from(public_key);
        let keys = [
            DecodingKey::from_rsa_der(public_key.as_ref()),
            DecodingKey::from_rsa_raw_components(&components.n, &components.e),
        ];

        for key in &keys {
            let verifier = Rs256Verifier::new(key);
            assert!(verifier.verify(msg, &sig).is_ok());
            assert!(verifier.verify(b"header.tampered", &sig).is_err());
        }
    }
}
