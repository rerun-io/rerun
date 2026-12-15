//! The gRPC half of the `ViewerControlService` API, defined by `viewer_control.proto`.
//! That file lists every place an operation has to be added.
//!
//! Nothing here knows what any operation does. The request goes as-is over the log channel to the
//! viewer's UI thread (see `app/viewer_control`), and the viewer answers with the matching
//! response or a coded failure, which we turn into a gRPC status.
//!
//! `EguiInspect` is the second endpoint rather than an operation of the first: its payload is an
//! opaque body of another protocol, not something the viewer is being asked to do.

use re_log_channel::{
    DataSourceMessage, InspectError, LogSender, UiCallback, VIEWER_CONTROL_TIMEOUT,
    ViewerControlCommand, ViewerControlErrorCode,
};
use re_protos::viewer_control::v1alpha1::viewer_control_service_server::{
    self, ViewerControlServiceServer,
};
use re_protos::viewer_control::v1alpha1::{
    EguiInspectRequest, EguiInspectResponse, ViewerControlRequest, ViewerControlResponse,
};

/// Serves the `ViewerControlService` API for the viewer that reads a [`LogSender`]'s channel.
pub struct ViewerControlHandler {
    log_tx: LogSender,
}

impl ViewerControlHandler {
    /// The service, to be served (loopback-only) on the port of the viewer's server.
    ///
    /// Every request is sent on `log_tx`, so the viewer must read its channel.
    pub fn grpc_service(log_tx: LogSender) -> ViewerControlServiceServer<Self> {
        re_log::debug!("Serving ViewerControlService to clients on this machine");
        ViewerControlServiceServer::new(Self { log_tx })
            .max_decoding_message_size(re_redap_client::MAX_DECODING_MESSAGE_SIZE)
    }

    /// Hand a command to the viewer's UI thread.
    ///
    /// If the viewer is gone, the command and its `on_done` are dropped,
    /// which the caller sees as a canceled reply.
    async fn push(&self, command: ViewerControlCommand) {
        let log_tx = self.log_tx.clone();

        // `send` blocks while the viewer is behind on its backlog, so keep it off the async runtime.
        let send = tokio::task::spawn_blocking(move || {
            // If the viewer is gone, this drops `on_done`, which cancels the reply.
            log_tx.send(DataSourceMessage::ViewerControl(command)).ok();
        });

        send.await.ok(); // A panic in `send` also drops `on_done`.
    }
}

#[tonic::async_trait]
impl viewer_control_service_server::ViewerControlService for ViewerControlHandler {
    async fn viewer_control(
        &self,
        request: tonic::Request<ViewerControlRequest>,
    ) -> tonic::Result<tonic::Response<ViewerControlResponse>> {
        let request = request.into_inner();
        if request.kind.is_none() {
            return Err(tonic::Status::invalid_argument(
                "`ViewerControlRequest.kind` is unset",
            ));
        }
        re_log::debug!(
            "ViewerControlService server got a `{}` request",
            request.kind_name()
        );

        let (done_tx, done_rx) = futures::channel::oneshot::channel();
        let on_done = UiCallback::new(move |result| {
            done_tx.send(result).ok();
        });

        let exchange = async {
            self.push(ViewerControlCommand::ViewerControl { request, on_done })
                .await;
            done_rx.await
        };

        match tokio::time::timeout(VIEWER_CONTROL_TIMEOUT, exchange).await {
            Ok(Ok(Ok(response))) => Ok(tonic::Response::new(response)),
            Ok(Ok(Err(err))) => Err(match err.code {
                ViewerControlErrorCode::InvalidArgument => {
                    tonic::Status::invalid_argument(err.message)
                }
                ViewerControlErrorCode::NotFound => tonic::Status::not_found(err.message),
                ViewerControlErrorCode::FailedPrecondition => {
                    tonic::Status::failed_precondition(err.message)
                }
                ViewerControlErrorCode::Internal => tonic::Status::internal(err.message),
            }),
            Ok(Err(_)) => Err(tonic::Status::internal(
                "viewer dropped the request before responding (is a viewer running?)",
            )),
            Err(_) => Err(tonic::Status::deadline_exceeded(
                "viewer did not answer in time",
            )),
        }
    }

    /// Run one `egui_inspection` exchange against the viewer.
    ///
    /// The bodies are MessagePack-encoded `egui_inspection` protocol enums, opaque to us: we
    /// forward the bytes, and the viewer decodes, services, and re-encodes them. Decode and
    /// encode failures surface as gRPC errors rather than inside the response body.
    async fn egui_inspect(
        &self,
        request: tonic::Request<EguiInspectRequest>,
    ) -> tonic::Result<tonic::Response<EguiInspectResponse>> {
        re_log::debug!("ViewerControlService server got an `EguiInspect` request");
        let (done_tx, done_rx) = futures::channel::oneshot::channel();
        let on_done = UiCallback::new(move |result| {
            done_tx.send(result).ok();
        });

        let exchange = async {
            self.push(ViewerControlCommand::EguiInspect {
                request: request.into_inner().request,
                on_done,
            })
            .await;
            done_rx.await
        };

        match tokio::time::timeout(VIEWER_CONTROL_TIMEOUT, exchange).await {
            Ok(Ok(Ok(response))) => Ok(tonic::Response::new(EguiInspectResponse { response })),
            Ok(Ok(Err(err @ InspectError::DecodeRequest(_)))) => {
                Err(tonic::Status::invalid_argument(err.to_string()))
            }
            Ok(Ok(Err(err @ InspectError::EncodeResponse(_)))) => {
                Err(tonic::Status::internal(err.to_string()))
            }
            Ok(Err(_)) => Err(tonic::Status::internal(
                "viewer dropped the inspect request before responding (is a viewer running?)",
            )),
            Err(_) => Err(tonic::Status::deadline_exceeded(
                "viewer did not answer the inspect request in time",
            )),
        }
    }
}
