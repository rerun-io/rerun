#![expect(clippy::needless_pass_by_value, clippy::unnecessary_wraps)]

use std::sync::Arc;
use std::time::Duration;

use crate::{AnalyticsEvent, Config, PostHogBatch, PostHogEvent};

#[derive(thiserror::Error, Debug)]
pub enum PipelineError {
    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Serde(#[from] serde_json::Error),
}

/// Wasm event pipeline.
///
/// Unlike the native pipeline, this one is not backed by a WAL. All events are immediately sent as they are recorded.
#[derive(Debug)]
pub struct Pipeline {
    analytics_id: Arc<str>,
    session_id: Arc<str>,

    /// Drop every event, see [`Config::is_first_run`].
    is_first_run: bool,
}

impl Pipeline {
    // NOTE: different from the native URL, this one is _specifically_ for web.
    const URL: &'static str = "https://tel.rerun.io/api/pog";

    pub(crate) fn new(config: &Config, _tick: Duration) -> Result<Option<Self>, PipelineError> {
        Ok(Some(Self {
            analytics_id: config.analytics_id.as_str().into(),
            session_id: config.session_id.to_string().into(),
            is_first_run: config.is_first_run(),
        }))
    }

    pub fn record(&self, event: AnalyticsEvent) {
        if self.is_first_run {
            return;
        }

        // send all events immediately, ignore all errors

        let analytics_id = self.analytics_id.clone();
        let session_id = self.session_id.clone();

        let events = [PostHogEvent::from_event(
            &self.analytics_id,
            &self.session_id,
            &event,
        )];
        let batch = PostHogBatch::from_events(&events);
        let json = match serde_json::to_string_pretty(&batch) {
            Ok(json) => json,
            Err(err) => {
                re_log::debug_once!("failed to send event: {err}");
                return;
            }
        };
        re_log::trace!("Sending analytics: {json}");
        let request = re_http::client()
            .post(Self::URL)
            .timeout(re_http::SMALL_REQUEST_TIMEOUT)
            .header(re_http::header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(json);
        re_http::spawn(async move {
            match re_http::fetch(request).await {
                Ok(response) => {
                    if !response.is_success() {
                        re_log::debug_once!(
                            "Failed to send analytics down the sink: HTTP request failed: {} {}",
                            response.status,
                            response.text().unwrap_or("")
                        );
                        return;
                    }

                    re_log::trace!(
                        ?response,
                        %analytics_id,
                        %session_id,
                        "events successfully flushed"
                    );
                }
                Err(err) => {
                    re_log::debug_once!("Failed to send analytics down the sink: {err}");
                }
            }
        });
    }
}
