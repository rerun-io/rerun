//! Process-wide network-concurrency limits.
//!
//! The limited resources here (DNS resolver, ephemeral ports, the server's
//! stream limiter) are per-process, so a per-query cap would multiply across
//! co-tenant queries.

/// Read a non-empty, trimmed environment variable.
///
/// Returns `Some(trimmed)` when the variable is set to a non-empty,
/// valid-Unicode value. Returns `None` when unset, empty, or
/// whitespace-only. Logs an error and returns `None` if the value
/// is not valid Unicode.
fn read_env_trimmed(key: &str) -> Option<String> {
    match std::env::var(key) {
        Ok(v) => {
            let trimmed = v.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            }
        }
        Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => {
            re_log::error!("{key}: value is not valid Unicode; using default");
            None
        }
    }
}

/// Parse a positive `usize` from a pre-trimmed string, falling back to
/// `default` when unparsable or ≤ 0.
fn parse_usize_or_default(key: &str, raw: &str, default: usize) -> usize {
    match raw.parse::<i64>() {
        Ok(n) if n > 0 => n as usize,
        Ok(_) => {
            re_log::error!("{key}={raw:?} must be > 0; falling back to default {default}");
            default
        }
        Err(err) => {
            re_log::error!(
                "{key}={raw:?} could not be parsed as a positive integer ({err}); \
                 falling back to default {default}",
            );
            default
        }
    }
}

/// Resolve a positive-integer environment variable, falling back to the
/// default when unset, empty, unparsable, or ≤ 0.
fn read_env_usize(key: &str, default: usize) -> usize {
    match read_env_trimmed(key) {
        Some(raw) => parse_usize_or_default(key, &raw, default),
        None => default,
    }
}

/// Default process-wide ceiling on concurrent in-flight direct-URL fetch
/// requests, enforced by [`direct_fetch_semaphore`].
///
/// The direct-fetch path has two independent concurrency layers — planned
/// batches in flight, each fanning out to the per-batch adaptive
/// concurrency (`calculate_adaptive_concurrency`, up to 130). Their product
/// is unbounded by either layer alone, and a burst that large storms the OS
/// DNS resolver (`getaddrinfo` returns spurious `EAI_NONAME`), failing
/// whole queries. This ceiling composes the two layers into one bound.
/// 128 ≈ the per-batch adaptive ceiling, so a lone batch is essentially
/// unaffected; the cap only bites when multiple batches would otherwise
/// multiply. Overridable via [`ENV_DIRECT_FETCH_MAX_CONCURRENCY`].
const DEFAULT_DIRECT_FETCH_MAX_CONCURRENCY: usize = 128;

/// Env override for [`DEFAULT_DIRECT_FETCH_MAX_CONCURRENCY`]. A positive
/// integer; invalid/≤0 values log an error and fall back to the default,
/// which is then floored at 1.
const ENV_DIRECT_FETCH_MAX_CONCURRENCY: &str = "RERUN_DIRECT_FETCH_MAX_CONCURRENCY";

/// Process-wide ceiling on concurrent in-flight direct-URL fetch requests.
///
/// See [`DEFAULT_DIRECT_FETCH_MAX_CONCURRENCY`] for why this bound exists.
/// Resolved once from [`ENV_DIRECT_FETCH_MAX_CONCURRENCY`] on first use and
/// shared process-wide: the resources it protects — the DNS resolver,
/// ephemeral ports, the local socket stack — are per-process, and so is
/// the fetch client, so a per-query cap would multiply across co-tenant
/// queries.
pub fn direct_fetch_semaphore() -> &'static tokio::sync::Semaphore {
    static SEM: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    SEM.get_or_init(|| {
        let permits = read_env_usize(
            ENV_DIRECT_FETCH_MAX_CONCURRENCY,
            DEFAULT_DIRECT_FETCH_MAX_CONCURRENCY,
        )
        .max(1);
        re_log::debug!("direct-fetch concurrency cap = {permits}");
        tokio::sync::Semaphore::new(permits)
    })
}

/// Default process-wide ceiling on concurrent in-flight `query_dataset` streams.
///
/// A scan runs its `query_dataset` requests concurrently. Each open stream is a
/// socket against the server's `QueryDataset` stream-concurrency limiter, so
/// this is bounded *process-wide* rather than
/// per-query. Overridable via [`ENV_QUERY_DATASET_MAX_CONCURRENCY`].
const DEFAULT_QUERY_DATASET_MAX_CONCURRENCY: usize = 16;

/// Env override for [`DEFAULT_QUERY_DATASET_MAX_CONCURRENCY`]. A positive
/// integer; invalid/≤0 values fall back to the default, then floored at 1.
const ENV_QUERY_DATASET_MAX_CONCURRENCY: &str = "RERUN_QUERY_DATASET_MAX_CONCURRENCY";

/// Resolved process-wide `query_dataset` concurrency ceiling.
///
/// Doubles as the local `buffer_unordered` fan-out width in the scan loop, so a
/// single query buffers exactly as many requests as can ever hold a permit
/// (the semaphore only bites once a second co-tenant query contends for slots).
/// Resolved once from [`ENV_QUERY_DATASET_MAX_CONCURRENCY`] on first use.
pub fn query_dataset_max_concurrency() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| {
        read_env_usize(
            ENV_QUERY_DATASET_MAX_CONCURRENCY,
            DEFAULT_QUERY_DATASET_MAX_CONCURRENCY,
        )
        .max(1)
    })
}

/// Process-wide ceiling on concurrent in-flight `query_dataset` streams.
///
/// See [`DEFAULT_QUERY_DATASET_MAX_CONCURRENCY`] for why this is bounded
/// process-wide rather than per-query. Sized from
/// [`query_dataset_max_concurrency`] and shared across all scans in the process.
pub fn query_dataset_semaphore() -> &'static tokio::sync::Semaphore {
    static SEM: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    SEM.get_or_init(|| {
        let permits = query_dataset_max_concurrency();
        re_log::debug!("query_dataset concurrency cap = {permits}");
        tokio::sync::Semaphore::new(permits)
    })
}

/// Environment variables of the removed v1 pipeline. They have no effect, so
/// setting one warns once per process.
const REMOVED_V1_ENV_VARS: &[&str] = &[
    "RERUN_ADAPTIVE_SEGMENT_ADMISSION",
    "RERUN_PIPELINE_BUDGET_FRACTION",
    "RERUN_PIPELINE_BUDGET_MAX",
    "RERUN_PIPELINE_BUDGET_MIN",
    "RERUN_SEGMENT_ADMISSION_CAP",
];

/// Warn once per process about set-but-inert v1 pipeline env vars.
pub fn warn_removed_v1_env_vars() {
    static ONCE: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| {
        for key in REMOVED_V1_ENV_VARS {
            if read_env_trimmed(key).is_some() {
                re_log::warn!(
                    "{key} no longer has any effect: the v1 dataset-query pipeline was removed. \
                     The streaming pipeline is tuned via RERUN_DATAFRAME_WINDOW_BYTES and \
                     RERUN_DATAFRAME_FETCH_CONCURRENCY."
                );
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_usize_accepts_positive_and_rejects_rest() {
        assert_eq!(parse_usize_or_default("K", "8", 1), 8);
        assert_eq!(parse_usize_or_default("K", "0", 7), 7);
        assert_eq!(parse_usize_or_default("K", "-3", 7), 7);
        assert_eq!(parse_usize_or_default("K", "x", 7), 7);
    }
}
