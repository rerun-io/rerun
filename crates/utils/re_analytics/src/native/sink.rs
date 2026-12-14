use super::AbortSignal;
use crate::{AnalyticsEvent, AnalyticsId, PostHogBatch, PostHogEvent, SessionId};

/// Failed to send analytics events.
#[derive(Debug, thiserror::Error)]
enum SendError {
    #[error("Failed to serialize analytics events: {0}")]
    Serialize(#[source] serde_json::Error),

    #[error("HTTP request failed: {0}")]
    Http(re_http::Error),
}

#[derive(Default, Debug, Clone)]
pub(crate) struct PostHogSink {}

impl PostHogSink {
    /// Our public telemetry endpoint.
    const URL: &'static str = "https://tel.rerun.io";

    #[expect(clippy::unused_self)]
    pub(crate) fn send(
        &self,
        analytics_id: &AnalyticsId,
        session_id: &SessionId,
        events: &[AnalyticsEvent],
        abort_signal: &AbortSignal,
    ) {
        let num_events = events.len();
        let on_done = {
            let analytics_id = analytics_id.clone();
            let session_id = session_id.clone();
            let abort_signal = abort_signal.clone();
            move |result: Result<re_http::BufferedResponse, SendError>| match result {
                Ok(response) => {
                    if !response.is_success() {
                        let err = format!(
                            "HTTP request failed: {} {}",
                            response.status,
                            response.text().unwrap_or("")
                        );
                        re_log::debug!("Failed to send analytics down the sink: {err}");
                        return abort_signal.abort();
                    }

                    re_log::trace!(
                        ?response,
                        %analytics_id,
                        %session_id,
                        num_events = num_events,
                        "events successfully flushed"
                    );
                }
                Err(err) => {
                    re_log::debug!("Failed to send analytics down the sink: {err}");
                    abort_signal.abort();
                }
            }
        };

        let events = events
            .iter()
            .map(|event| PostHogEvent::from_event(analytics_id, session_id, event))
            .collect::<Vec<_>>();
        let batch = PostHogBatch::from_events(&events);

        let json = match serde_json::to_string_pretty(&batch) {
            Ok(json) => json,
            Err(err) => return on_done(Err(SendError::Serialize(err))),
        };
        re_log::trace!("Sending analytics: {json}");
        let request = re_http::client()
            .post(Self::URL)
            .timeout(re_http::SMALL_REQUEST_TIMEOUT)
            .header(re_http::header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(json);
        re_http::spawn(async move {
            on_done(re_http::fetch(request).await.map_err(SendError::Http));
        });
    }
}
