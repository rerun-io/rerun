//! The client half of `ReverseViewerControlService`, defined by `reverse_viewer_control.proto`.
//!
//! A web viewer cannot serve `ViewerControlService`, so it subscribes to whoever controls it, e.g.
//! `rerun mcp`, and receives the same requests that way. Each request goes to the UI thread like
//! a call of `WebHandle::viewer_control`, and its answer goes back with `Respond`.

use futures::StreamExt as _;
use futures::channel::oneshot;

use re_log_channel::{
    DataSourceMessage, InspectError, LogSender, LogSource, UiCallback, ViewerControlCommand,
};
use re_protos::headers::RERUN_HTTP_HEADER_VIEWER_CONTROL_SECRET;
use re_protos::reverse_viewer_control::Secret;
use re_protos::reverse_viewer_control::v1alpha1::{
    RespondRequest, SubscribeRequest, SubscribeResponse, ViewerControlError,
    ViewerControlErrorCode, respond_request,
    reverse_viewer_control_service_client::ReverseViewerControlServiceClient, subscribe_response,
};
use re_protos::viewer_control::v1alpha1::{EguiInspectRequest, EguiInspectResponse};

/// Why the subscription ended.
#[derive(Debug, thiserror::Error)]
enum SubscriptionError {
    #[error(transparent)]
    Connect(#[from] re_redap_client::ApiError),

    #[error("{}", .0.message())]
    Grpc(#[from] tonic::Status),
}

impl crate::App {
    /// Subscribe to the `ReverseViewerControlService` at `origin` with `secret`, and answer its
    /// requests until the subscription ends.
    ///
    /// Only a controller on this machine may subscribe.
    pub(crate) fn subscribe_to_viewer_control(&mut self, origin: re_uri::Origin, secret: &Secret) {
        if !origin.is_localhost() {
            // Anyone can make a link, and a controller sees all that the viewer shows.
            re_log::warn!(
                "Failed subscribing as a ReverseViewerControlService client to {origin}: \
                Only a controller on this machine may control this viewer"
            );
            return;
        }
        let secret: tonic::metadata::AsciiMetadataValue = match secret.to_string().parse() {
            Ok(secret) => secret,
            Err(err) => {
                re_log::warn!(
                    "Failed subscribing as a ReverseViewerControlService client: \
                    invalid secret: {err}"
                );
                return;
            }
        };

        let (log_tx, log_rx) = re_log_channel::log_channel(LogSource::ReverseViewerControl {
            origin: origin.clone(),
        });
        self.add_log_receiver(log_rx);

        let async_runtime = self.async_runtime.clone();
        self.async_runtime.spawn_future(async move {
            match serve(&async_runtime, origin.clone(), secret, log_tx).await {
                Ok(()) => re_log::info!(
                    "The ReverseViewerControlService server at {origin} ended the subscription of \
                    this viewer, so it no longer controls it"
                ),
                Err(SubscriptionError::Grpc(status)) if status.code() == tonic::Code::Aborted => {
                    re_log::info!(
                        "The ReverseViewerControlService server at {origin} now controls another \
                        viewer in place of this one"
                    );
                }
                Err(err) => re_log::warn!(
                    "The subscription of this viewer as a ReverseViewerControlService client of \
                    {origin} failed: {err}"
                ),
            }
        });
    }
}

/// Answer every request of the subscription, each one as soon as the viewer has.
async fn serve(
    async_runtime: &re_async::AsyncRuntimeHandle,
    origin: re_uri::Origin,
    secret: tonic::metadata::AsciiMetadataValue,
    log_tx: LogSender,
) -> Result<(), SubscriptionError> {
    re_log::info!("Subscribing as a ReverseViewerControlService client to {origin}");
    let channel = re_redap_client::channel(origin.clone()).await?;
    let mut client = ReverseViewerControlServiceClient::with_interceptor(
        channel,
        move |mut request: tonic::Request<()>| {
            request
                .metadata_mut()
                .insert(RERUN_HTTP_HEADER_VIEWER_CONTROL_SECRET, secret.clone());
            Ok(request)
        },
    )
    .max_decoding_message_size(re_redap_client::MAX_DECODING_MESSAGE_SIZE);
    let mut requests = client.subscribe(SubscribeRequest {}).await?.into_inner();
    re_log::info!(
        "Subscribed as a ReverseViewerControlService client to {origin}, which now controls this \
        viewer"
    );

    while let Some(request) = requests.next().await {
        let SubscribeResponse { request_id, kind } = request?;
        re_log::debug!("ReverseViewerControlService client got request {request_id}");
        let mut client = client.clone();
        let log_tx = log_tx.clone();
        async_runtime.spawn_future(async move {
            let response = RespondRequest {
                request_id,
                result: Some(answer(&log_tx, kind).await),
            };
            match client.respond(response).await {
                Ok(_) => {}
                Err(err) if err.code() == tonic::Code::NotFound => {
                    re_log::debug!(
                        "The ReverseViewerControlService server no longer waits for request \
                        {request_id}"
                    );
                }
                Err(err) => re_log::warn!(
                    "Failed to send the answer to request {request_id} to the \
                    ReverseViewerControlService server: {}",
                    err.message()
                ),
            }
        });
    }
    Ok(())
}

/// Have the viewer carry out one request, and wait for its answer.
async fn answer(
    log_tx: &LogSender,
    kind: Option<subscribe_response::Kind>,
) -> respond_request::Result {
    use respond_request::Result as Answer;

    match kind {
        Some(subscribe_response::Kind::ViewerControl(request)) => {
            let (reply_tx, reply_rx) = oneshot::channel();
            let on_done = UiCallback::new(move |result| {
                reply_tx.send(result).ok();
            });
            send(
                log_tx,
                ViewerControlCommand::ViewerControl { request, on_done },
            );
            match reply_rx.await {
                Ok(Ok(response)) => Answer::ViewerControl(response),
                Ok(Err(err)) => error(code_of(err.code), err.message),
                Err(oneshot::Canceled) => dropped(),
            }
        }

        Some(subscribe_response::Kind::EguiInspect(EguiInspectRequest { request })) => {
            let (reply_tx, reply_rx) = oneshot::channel();
            let on_done = UiCallback::new(move |result| {
                reply_tx.send(result).ok();
            });
            send(
                log_tx,
                ViewerControlCommand::EguiInspect { request, on_done },
            );
            match reply_rx.await {
                Ok(Ok(response)) => Answer::EguiInspect(EguiInspectResponse { response }),
                Ok(Err(err @ InspectError::DecodeRequest(_))) => {
                    error(ViewerControlErrorCode::InvalidArgument, err.to_string())
                }
                Ok(Err(err @ InspectError::EncodeResponse(_))) => {
                    error(ViewerControlErrorCode::Internal, err.to_string())
                }
                Err(oneshot::Canceled) => dropped(),
            }
        }

        None => error(
            ViewerControlErrorCode::InvalidArgument,
            "This viewer does not know this kind of request. Is it older than its controller?",
        ),
    }
}

/// Hand a command to the UI thread.
fn send(log_tx: &LogSender, command: ViewerControlCommand) {
    // If the viewer is gone, this drops the command's `on_done`, which `answer` reports.
    log_tx.send(DataSourceMessage::ViewerControl(command)).ok();
}

fn dropped() -> respond_request::Result {
    error(
        ViewerControlErrorCode::Internal,
        "The viewer dropped the request without answering",
    )
}

fn error(code: ViewerControlErrorCode, message: impl Into<String>) -> respond_request::Result {
    respond_request::Result::Error(ViewerControlError {
        code: code as i32,
        message: message.into(),
    })
}

fn code_of(code: re_log_channel::ViewerControlErrorCode) -> ViewerControlErrorCode {
    match code {
        re_log_channel::ViewerControlErrorCode::InvalidArgument => {
            ViewerControlErrorCode::InvalidArgument
        }
        re_log_channel::ViewerControlErrorCode::NotFound => ViewerControlErrorCode::NotFound,
        re_log_channel::ViewerControlErrorCode::FailedPrecondition => {
            ViewerControlErrorCode::FailedPrecondition
        }
        re_log_channel::ViewerControlErrorCode::Internal => ViewerControlErrorCode::Internal,
    }
}
