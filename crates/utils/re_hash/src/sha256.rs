use sha2::Digest as _;

/// A SHA-256 digest.
///
/// [`std::fmt::Display`] and [`std::fmt::Debug`] both write 64 lowercase hexadecimal digits.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Sha256([u8; Self::NUM_BYTES]);

/// Computes a [`Sha256`] from input that arrives in pieces.
///
/// Hashing the pieces gives the same digest as hashing their concatenation.
#[derive(Default)]
pub struct Sha256Hasher(sha2::Sha256);

/// Why some text is not a [`Sha256`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Sha256ParseError {
    /// The text contains something other than `0-9`, `a-f`, and `A-F`.
    #[error("expected a hexadecimal digit at byte offset {byte_offset}")]
    InvalidDigit {
        /// Where the first invalid byte is in the rejected text.
        byte_offset: usize,
    },

    /// The text is not exactly 64 bytes long.
    #[error("expected 64 hexadecimal digits, got {num_bytes} bytes")]
    WrongLength {
        /// The length of the rejected text.
        num_bytes: usize,
    },
}

impl Sha256 {
    /// Length of a SHA-256 digest.
    pub const NUM_BYTES: usize = 32;

    /// Wraps a digest computed elsewhere, e.g. read back from storage or the wire.
    #[inline]
    pub const fn from_bytes(bytes: [u8; Self::NUM_BYTES]) -> Self {
        Self(bytes)
    }

    /// The raw digest.
    #[inline]
    pub const fn as_bytes(&self) -> &[u8; Self::NUM_BYTES] {
        &self.0
    }

    /// Hashes `bytes`.
    pub fn digest(bytes: impl AsRef<[u8]>) -> Self {
        Self(sha2::Sha256::digest(bytes).into())
    }
}

impl TryFrom<&[u8]> for Sha256 {
    type Error = std::array::TryFromSliceError;

    /// Fails unless `bytes` is exactly [`Self::NUM_BYTES`] long.
    fn try_from(bytes: &[u8]) -> Result<Self, Self::Error> {
        bytes.try_into().map(Self)
    }
}

impl std::fmt::Display for Sha256 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl std::fmt::Debug for Sha256 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

impl std::str::FromStr for Sha256 {
    type Err = Sha256ParseError;

    /// Accepts exactly 64 hexadecimal digits, in either case.
    fn from_str(hex: &str) -> Result<Self, Self::Err> {
        let (digit_pairs, rest) = hex.as_bytes().as_chunks::<2>();
        if digit_pairs.len() != Self::NUM_BYTES || !rest.is_empty() {
            return Err(Sha256ParseError::WrongLength {
                num_bytes: hex.len(),
            });
        }

        let mut bytes = [0; Self::NUM_BYTES];
        for (i, (byte, [high, low])) in std::iter::zip(&mut bytes, digit_pairs).enumerate() {
            *byte = 16 * hex_digit(*high, 2 * i)? + hex_digit(*low, 2 * i + 1)?;
        }
        Ok(Self(bytes))
    }
}

fn hex_digit(digit: u8, byte_offset: usize) -> Result<u8, Sha256ParseError> {
    match digit {
        b'0'..=b'9' => Ok(digit - b'0'),
        b'a'..=b'f' => Ok(digit - b'a' + 10),
        b'A'..=b'F' => Ok(digit - b'A' + 10),
        _ => Err(Sha256ParseError::InvalidDigit { byte_offset }),
    }
}

impl Sha256Hasher {
    /// Feeds the next piece of the input.
    pub fn update(&mut self, bytes: impl AsRef<[u8]>) {
        self.0.update(bytes);
    }

    /// The digest of everything fed so far.
    pub fn finalize(self) -> Sha256 {
        Sha256(self.0.finalize().into())
    }
}

#[cfg(test)]
mod tests {
    use super::{Sha256, Sha256Hasher, Sha256ParseError};

    const EMPTY_INPUT: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    #[test]
    fn known_test_vectors() {
        assert_eq!(Sha256::digest(b"").to_string(), EMPTY_INPUT);
        assert_eq!(Sha256Hasher::default().finalize().to_string(), EMPTY_INPUT);
        assert_eq!(
            Sha256::digest(b"abc").to_string(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn pieces_hash_like_their_concatenation() {
        let mut hasher = Sha256Hasher::default();
        hasher.update(b"a");
        hasher.update(b"");
        hasher.update(b"bc");
        assert_eq!(hasher.finalize(), Sha256::digest(b"abc"));
    }

    #[test]
    fn from_slice_checks_the_length() {
        let bytes = [7; 33];
        assert_eq!(
            Sha256::try_from(&bytes[..32]).ok(),
            Some(Sha256::from_bytes([7; 32]))
        );
        assert!(Sha256::try_from(&bytes[..31]).is_err());
        assert!(Sha256::try_from(&bytes[..]).is_err());
    }

    #[test]
    fn formats_as_zero_padded_lowercase_hex() {
        let mut bytes = [0; 32];
        bytes[0] = 0x0a;
        bytes[31] = 0xf0;
        let expected = format!("0a{}f0", "00".repeat(30));
        assert_eq!(Sha256::from_bytes(bytes).to_string(), expected);
        assert_eq!(format!("{:?}", Sha256::from_bytes(bytes)), expected);
    }

    #[test]
    fn parses_what_it_prints() {
        let hash = Sha256::digest(b"abc");
        assert_eq!(hash.to_string().parse(), Ok(hash));
        assert_eq!(hash.to_string().to_uppercase().parse(), Ok(hash));
    }

    #[test]
    fn rejects_wrong_length() {
        for num_bytes in [0, 1, 63, 65, 128] {
            assert_eq!(
                "a".repeat(num_bytes).parse::<Sha256>(),
                Err(Sha256ParseError::WrongLength { num_bytes })
            );
        }
    }

    #[test]
    fn rejects_non_hex_digits() {
        let invalid_at = |byte_offset: usize, replacement: &str| {
            let mut hex = EMPTY_INPUT.to_owned();
            hex.replace_range(byte_offset..byte_offset + replacement.len(), replacement);
            assert_eq!(
                hex.parse::<Sha256>(),
                Err(Sha256ParseError::InvalidDigit { byte_offset }),
                "{hex:?}"
            );
        };

        // A sign is not a digit, though integer parsers accept one.
        invalid_at(0, "+");
        invalid_at(2, "-");
        invalid_at(1, "g");
        invalid_at(63, " ");
        // Two bytes, so the length still matches.
        invalid_at(62, "é");
    }
}
