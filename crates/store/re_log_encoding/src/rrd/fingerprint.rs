use re_async::AsyncReadAt;
use re_hash::{Sha256, Sha256Hasher};

use super::footer_reader::read_rrd_footer_payload;
use crate::rrd::CodecError;

/// A SHA-256 fingerprint of an RRD stream.
///
/// Displayed as 64 lowercase hexadecimal digits.
//
// NOTE: For an RRD with a footer, this hashes only the encoded footer payload.
// For a legacy RRD without a footer, this hashes the entire stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RrdFingerprint(Sha256);

impl std::fmt::Display for RrdFingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl RrdFingerprint {
    /// Computes an RRD fingerprint without reading chunk payloads when possible.
    ///
    /// When a footer is present, the fingerprint is the SHA-256 of its encoded payload.
    /// Otherwise, the entire stream is hashed incrementally.
    pub async fn compute_for_rrd<R: AsyncReadAt>(reader: &R) -> Result<Self, CodecError> {
        if let Some(payload) = read_rrd_footer_payload(reader).await? {
            return Ok(Self(Sha256::digest(payload)));
        }

        let size = reader.size().await?;
        let mut hasher = Sha256Hasher::default();
        let mut offset = 0u64;
        while offset < size {
            let len = (64 * 1024u64).min(size - offset);
            let buffer = reader
                .read_exact_at(re_span::Span::from_start_len(offset, len))
                .await?;
            hasher.update(&buffer);
            offset += len;
        }

        Ok(Self(hasher.finalize()))
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use std::fs::File;

    use super::*;
    use crate::rrd::test_util::{encode_test_rrd, encode_test_rrd_to_file, make_test_chunks};
    use crate::{Decodable as _, StreamFooter};

    #[test]
    fn test_fingerprint_hashes_footer_payload() {
        let chunks = make_test_chunks(5);
        let (file, _store_id) = encode_test_rrd(&chunks);
        let bytes = std::fs::read(file.path()).unwrap();
        let stream_footer =
            StreamFooter::from_rrd_bytes(&bytes[bytes.len() - StreamFooter::ENCODED_SIZE_BYTES..])
                .unwrap();
        let span = stream_footer.entries[0].rrd_footer_byte_span_from_start_excluding_header;
        let start = usize::try_from(span.start).unwrap();
        let end = usize::try_from(span.start + span.len).unwrap();
        let expected = Sha256::digest(&bytes[start..end]);

        let file = File::open(file.path()).unwrap();
        let fingerprint =
            futures::executor::block_on(RrdFingerprint::compute_for_rrd(&file)).unwrap();

        assert_eq!(fingerprint, RrdFingerprint(expected));
    }

    #[test]
    fn test_fingerprint_hashes_legacy_rrd() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let chunks = make_test_chunks(3);
        encode_test_rrd_to_file(file.path(), &chunks, false);
        let bytes = std::fs::read(file.path()).unwrap();
        let expected = Sha256::digest(&bytes);

        let file = File::open(file.path()).unwrap();
        let fingerprint =
            futures::executor::block_on(RrdFingerprint::compute_for_rrd(&file)).unwrap();

        assert_eq!(fingerprint, RrdFingerprint(expected));
        assert_eq!(fingerprint.to_string(), expected.to_string());
    }
}
