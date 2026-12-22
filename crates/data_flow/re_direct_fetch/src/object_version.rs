use re_protos::cloud::v1alpha1::ext::ETag;

use crate::DirectFetchError;

/// The version of an object, as a response describes it.
///
/// Comparing versions finds a replaced object when the host ignores `If-Match`, as CDNs serving
/// a transformed body do, or when it has no strong `ETag` to send.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ObjectVersion {
    /// Hidden from the browser unless the host exposes it.
    pub etag: Option<ETag>,

    /// Always visible to the browser, but only to the second.
    pub last_modified: Option<String>,
}

impl ObjectVersion {
    /// The version described by the headers of a response.
    pub fn from_headers(headers: &reqwest::header::HeaderMap) -> Self {
        let header = |name: reqwest::header::HeaderName| headers.get(name)?.to_str().ok();
        Self {
            etag: header(reqwest::header::ETAG).map(ETag::new),
            last_modified: header(reqwest::header::LAST_MODIFIED).map(str::to_owned),
        }
    }

    /// Fails with [`crate::DirectFetchErrorKind::SourceChanged`] if `actual` is another version.
    ///
    /// Differing `ETag`s mean another version, and matching strong ones the same version.
    /// Otherwise, since matching weak `ETag`s do not promise the same bytes, compares
    /// `Last-Modified`.
    /// Passes if nothing can be compared.
    pub fn check(&self, actual: &Self) -> Result<(), DirectFetchError> {
        let changed = match (&self.etag, &actual.etag) {
            (Some(expected), Some(actual)) if !expected.matches(actual) => true,
            (Some(expected), Some(_)) if expected.is_strong() => false,
            _ => matches!(
                (&self.last_modified, &actual.last_modified),
                (Some(expected), Some(actual)) if expected != actual
            ),
        };
        if changed {
            Err(DirectFetchError::source_changed(None))
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DirectFetchErrorKind;

    fn version(etag: Option<&str>, last_modified: Option<&str>) -> ObjectVersion {
        ObjectVersion {
            etag: etag.map(ETag::new),
            last_modified: last_modified.map(str::to_owned),
        }
    }

    const MONDAY: &str = "Mon, 07 Dec 2026 10:00:00 GMT";
    const TUESDAY: &str = "Tue, 08 Dec 2026 10:00:00 GMT";

    #[test]
    fn compares_etags_when_both_are_known() {
        let opened = version(Some("\"a\""), Some(MONDAY));
        assert!(opened.check(&version(Some("\"a\""), Some(TUESDAY))).is_ok());

        let err = opened
            .check(&version(Some("\"b\""), Some(MONDAY)))
            .unwrap_err();
        assert_eq!(err.kind(), DirectFetchErrorKind::SourceChanged);
    }

    #[test]
    fn compares_last_modified_when_weak_etags_match() {
        let opened = version(Some("W/\"a\""), Some(MONDAY));
        assert!(
            opened
                .check(&version(Some("W/\"a\""), Some(MONDAY)))
                .is_ok()
        );

        let err = opened
            .check(&version(Some("W/\"a\""), Some(TUESDAY)))
            .unwrap_err();
        assert_eq!(err.kind(), DirectFetchErrorKind::SourceChanged);
    }

    #[test]
    fn compares_last_modified_when_an_etag_is_hidden() {
        let opened = version(None, Some(MONDAY));
        assert!(opened.check(&version(Some("\"a\""), Some(MONDAY))).is_ok());

        let err = opened.check(&version(None, Some(TUESDAY))).unwrap_err();
        assert_eq!(err.kind(), DirectFetchErrorKind::SourceChanged);
    }

    #[test]
    fn passes_when_nothing_can_be_compared() {
        assert!(
            ObjectVersion::default()
                .check(&version(Some("\"a\""), Some(MONDAY)))
                .is_ok()
        );
        assert!(
            version(Some("\"a\""), None)
                .check(&version(None, Some(MONDAY)))
                .is_ok()
        );
    }
}
