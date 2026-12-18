//! Environment configuration for dataset scans: the streaming pipeline's
//! flow-control knobs.
//!
//! Read once per query, at plan construction.

use datafusion::common::{Result, config_datafusion_err};

const ENV_PIPELINE: &str = "RERUN_DATAFRAME_PIPELINE";
const ENV_FETCH_CONCURRENCY: &str = "RERUN_DATAFRAME_FETCH_CONCURRENCY";
const ENV_WINDOW_BYTES: &str = "RERUN_DATAFRAME_WINDOW_BYTES";

/// `N` default: the fetch concurrency measured for 8 MiB requests.
const DEFAULT_FETCH_CONCURRENCY: usize = 24;

/// `W` default: covers `N` in-flight 8 MiB targets after decode expansion
/// while bounding successor-segment prefetch.
const DEFAULT_WINDOW_BYTES: u64 = 512 * 1024 * 1024;

/// How every dataset scan runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PipelineConfig {
    pub fetch: FetchConfig,

    /// From `RERUN_DATAFRAME_PIPELINE`: unset or `v2` selects
    /// [`RowEmitterKind::QueryHandle`], `v2-columnar` selects
    /// [`RowEmitterKind::Columnar`]. Case and surrounding whitespace are
    /// ignored.
    pub emitter_kind: RowEmitterKind,
}

/// How the pipeline turns a segment's chunks into rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowEmitterKind {
    /// Output columns built straight from the chunk arrays where the query
    /// allows it (see `columnar::columnar_index`), `QueryHandle` otherwise.
    Columnar,

    /// Rows resolved one at a time by `QueryHandle`.
    QueryHandle,
}

/// The streaming pipeline's two flow-control knobs:
/// `N` concurrent fetches, `W` bytes of issued-but-not-yet-released
/// estimate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FetchConfig {
    /// `N`: how many planned batches are in flight at once (`buffered(N)`).
    /// From `RERUN_DATAFRAME_FETCH_CONCURRENCY`, an integer ≥ 1.
    pub fetch_concurrency: usize,

    /// `W`: the issuance window in estimated-decoded bytes.
    /// From `RERUN_DATAFRAME_WINDOW_BYTES`, a byte size such as `512MiB` or a
    /// bare integer, between 1 byte and `u32::MAX` bytes (the window counts
    /// permits in a `u32`).
    pub window_bytes: u64,
}

impl PipelineConfig {
    /// Returns a configuration error for any invalid value instead of
    /// falling back to a default.
    pub fn from_env() -> Result<Self> {
        Ok(Self {
            emitter_kind: RowEmitterKind::parse(read_env(ENV_PIPELINE)?.as_deref())?,
            fetch: FetchConfig::parse(
                read_env(ENV_FETCH_CONCURRENCY)?.as_deref(),
                read_env(ENV_WINDOW_BYTES)?.as_deref(),
            )?,
        })
    }
}

impl RowEmitterKind {
    /// The removed `v1` is accepted with a warning, so deployments that still
    /// set it keep working.
    fn parse(pipeline: Option<&str>) -> Result<Self> {
        match pipeline.map(str::to_ascii_lowercase).as_deref() {
            None | Some("v2") => Ok(Self::QueryHandle),
            Some("v2-columnar") => Ok(Self::Columnar),
            Some("v1") => {
                re_log::warn_once!(
                    "{ENV_PIPELINE}=v1 has no effect: the v1 dataset-query pipeline was removed, \
                     so the streaming pipeline runs instead"
                );
                Ok(Self::QueryHandle)
            }
            Some(_) => Err(config_datafusion_err!(
                "{ENV_PIPELINE} must be \"v2\" or \"v2-columnar\", got {pipeline:?}"
            )),
        }
    }
}

impl FetchConfig {
    fn parse(fetch_concurrency: Option<&str>, window_bytes: Option<&str>) -> Result<Self> {
        let fetch_concurrency = match fetch_concurrency {
            None => DEFAULT_FETCH_CONCURRENCY,
            Some(raw) => raw
                .parse::<usize>()
                .ok()
                .filter(|&n| n >= 1)
                .ok_or_else(|| {
                    config_datafusion_err!(
                        "{ENV_FETCH_CONCURRENCY} must be an integer >= 1, got {raw:?}"
                    )
                })?,
        };

        let window_bytes = match window_bytes {
            None => DEFAULT_WINDOW_BYTES,
            Some(raw) => re_format::parse_bytes(raw)
                .or_else(|| raw.parse::<i64>().ok())
                .and_then(|n| u64::try_from(n).ok())
                .filter(|&n| (1..=u64::from(u32::MAX)).contains(&n))
                .ok_or_else(|| {
                    config_datafusion_err!(
                        "{ENV_WINDOW_BYTES} must be a byte size of at least 1 B and below 4 GiB \
                         (e.g. \"512MiB\" or a bare integer), got {raw:?}"
                    )
                })?,
        };

        Ok(Self {
            fetch_concurrency,
            window_bytes,
        })
    }
}

/// A set, non-blank environment variable, trimmed. Unset and blank both
/// read as `None`; a value that is not valid Unicode is an error.
fn read_env(key: &str) -> Result<Option<String>> {
    match std::env::var(key) {
        Ok(value) => {
            let trimmed = value.trim();
            Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
        }
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(config_datafusion_err!(
            "{key} is set to a value that is not valid Unicode"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_pipeline_is_an_error() {
        let err = RowEmitterKind::parse(Some("v3")).unwrap_err();
        assert!(
            err.to_string().contains("RERUN_DATAFRAME_PIPELINE"),
            "error should name the variable, got: {err}",
        );
    }

    #[test]
    fn pipeline_selects_the_row_emitter() {
        for (pipeline, expected) in [
            (None, RowEmitterKind::QueryHandle),
            (Some("v1"), RowEmitterKind::QueryHandle),
            (Some("V2"), RowEmitterKind::QueryHandle),
            (Some("v2-columnar"), RowEmitterKind::Columnar),
        ] {
            assert_eq!(
                RowEmitterKind::parse(pipeline).unwrap(),
                expected,
                "{pipeline:?}"
            );
        }
    }

    #[test]
    fn reads_knobs_and_defaults_the_rest() {
        assert_eq!(
            FetchConfig::parse(None, Some("256MiB")).unwrap(),
            FetchConfig {
                fetch_concurrency: DEFAULT_FETCH_CONCURRENCY,
                window_bytes: 256 * 1024 * 1024,
            },
        );
    }

    #[test]
    fn invalid_knobs_are_errors() {
        for (fetch_concurrency, window_bytes) in [
            (Some("0"), None),
            (Some("many"), None),
            (None, Some("0")),
            (None, Some("-1")),
            (None, Some("4GiB")),
            (None, Some("8GiB")),
            (None, Some("lots")),
        ] {
            assert!(
                FetchConfig::parse(fetch_concurrency, window_bytes).is_err(),
                "fetch_concurrency={fetch_concurrency:?} window_bytes={window_bytes:?} must be rejected",
            );
        }
    }
}
