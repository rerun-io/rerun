//! The server half of `ReverseViewerControlService`, defined by `reverse_viewer_control.proto`.
//!
//! A viewer that cannot serve gRPC, like the web viewer, subscribes here instead of serving
//! `ViewerControlService`. [`ReverseViewerControlHandler`] also implements
//! `ViewerControlService`, forwarding each call to the subscribed viewer, so whoever controls that
//! viewer uses the same client as for a viewer that serves gRPC.
//!
//! ## The secret
//!
//! The server listens on a loopback port. Every process on this machine can reach it, and so can
//! every web page in a browser on this machine: CORS keeps out pages from most origins, but not
//! the other processes, nor the pages served from this machine. Whoever subscribes gets the
//! controller's requests and answers them. A rogue subscriber could feed the agent false answers, and
//! would also take over from the viewer that the user opened. So only that viewer may call.
//!
//! For that, each handler makes a random [`Secret`]: a v4 UUID, with 122 random bits.
//! `viewer_open_web` of `rerun mcp` puts it in the fragment of the link that it returns, and the
//! agent gives that link only to the user. A browser does not send the fragment to the server of
//! the page, and the hosted web viewer removes it from the address bar once it has read it. The
//! viewer then sends the secret in [`RERUN_HTTP_HEADER_VIEWER_CONTROL_SECRET`] on every call.
//! [`SecretCheck`] refuses a call without it before decoding the request.

use std::collections::{HashMap, VecDeque};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll, Waker};

use futures::channel::oneshot;
use parking_lot::Mutex;
use subtle::ConstantTimeEq as _;
use tonic::service::interceptor::InterceptedService;

use re_protos::headers::RERUN_HTTP_HEADER_VIEWER_CONTROL_SECRET;
use re_protos::reverse_viewer_control::v1alpha1::{
    RespondRequest, RespondResponse, SubscribeRequest, SubscribeResponse, ViewerControlError,
    ViewerControlErrorCode, respond_request,
    reverse_viewer_control_service_server::{
        ReverseViewerControlService, ReverseViewerControlServiceServer,
    },
    subscribe_response,
};
use re_protos::viewer_control::v1alpha1::{
    EguiInspectRequest, EguiInspectResponse, ViewerControlRequest, ViewerControlResponse,
    viewer_control_service_server::{ViewerControlService, ViewerControlServiceServer},
};

use crate::viewer::REQUEST_TIMEOUT;

/// A controller call beyond this many outstanding requests fails with `RESOURCE_EXHAUSTED`.
const MAX_OUTSTANDING_REQUESTS: usize = 64;

/// Serves `ReverseViewerControlService` to the viewer that knows the secret, and
/// `ViewerControlService` to whoever controls that viewer.
///
/// Cheap to clone: every clone serves the same subscription.
#[derive(Clone)]
pub struct ReverseViewerControlHandler {
    inner: Arc<Inner>,
}

/// What a viewer must send in [`RERUN_HTTP_HEADER_VIEWER_CONTROL_SECRET`], in its [`Display`] form.
///
/// See "The secret" in the module docs for why, and how the viewer gets it.
///
/// [`Display`]: std::fmt::Display
pub struct Secret(uuid::Uuid);

impl Secret {
    fn random() -> Self {
        Self(uuid::Uuid::new_v4())
    }

    /// Whether `candidate` is this secret, in its [`Display`](std::fmt::Display) form.
    ///
    /// Constant time, so that the time to refuse a guess does not leak the secret.
    fn is(&self, candidate: &[u8]) -> bool {
        let mut buffer = uuid::Uuid::encode_buffer();
        let secret = self.0.simple().encode_lower(&mut buffer);
        candidate.ct_eq(secret.as_bytes()).into()
    }
}

impl std::fmt::Display for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0.simple(), f)
    }
}

/// Identifies one subscription of a viewer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubscriptionId(u64);

impl std::fmt::Display for SubscriptionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// Identifies one request to a viewer, as `request_id` in the proto messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct RequestId(u64);

impl std::fmt::Display for RequestId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

struct Inner {
    secret: Secret,

    /// The next id of a request or a subscription. Starts at 1, since 0 means unset.
    next_id: AtomicU64,

    /// `Some` while a viewer is subscribed.
    subscription: Mutex<Option<Subscription>>,
}

struct Subscription {
    id: SubscriptionId,
    queued: VecDeque<QueuedRequest>,

    /// Only requests that the stream has yielded may receive a reply.
    in_flight: HashMap<RequestId, PendingReply>,

    /// Wakes the stream on enqueue or replacement if it last polled an empty queue.
    stream_waker: Option<Waker>,
}

/// The request and its reply sender stay together until the stream yields the request.
struct QueuedRequest {
    request: SubscribeResponse,
    reply: PendingReply,
}

/// Where the answer to one request goes, by the kind of request.
enum PendingReply {
    ViewerControl(oneshot::Sender<tonic::Result<ViewerControlResponse>>),
    EguiInspect(oneshot::Sender<tonic::Result<EguiInspectResponse>>),
}

impl PendingReply {
    /// Deliver the answer, reporting whether the viewer answered a waiting request correctly.
    fn complete(
        self,
        request_id: RequestId,
        result: Option<respond_request::Result>,
    ) -> tonic::Result<()> {
        use respond_request::Result as Answer;

        let was_waited_for = match (self, result) {
            (Self::ViewerControl(reply_tx), Some(Answer::ViewerControl(response))) => {
                reply_tx.send(Ok(response)).is_ok()
            }
            (Self::EguiInspect(reply_tx), Some(Answer::EguiInspect(response))) => {
                reply_tx.send(Ok(response)).is_ok()
            }
            (pending_reply, Some(Answer::Error(err))) => pending_reply.fail(status_of(err)),
            (pending_reply, _) => {
                if pending_reply.fail(tonic::Status::internal(
                    "The viewer gave an answer that does not match the request",
                )) {
                    return Err(tonic::Status::invalid_argument(format!(
                        "`result` is unset, or does not match the kind of request {request_id}"
                    )));
                }
                false
            }
        };
        if was_waited_for {
            Ok(())
        } else {
            // The caller stopped waiting, e.g. because it timed out, just before this answer.
            Err(no_request_waits(request_id))
        }
    }

    /// Fail the request. Returns whether its caller still waited for an answer.
    fn fail(self, status: tonic::Status) -> bool {
        match self {
            Self::ViewerControl(reply_tx) => reply_tx.send(Err(status)).is_ok(),
            Self::EguiInspect(reply_tx) => reply_tx.send(Err(status)).is_ok(),
        }
    }
}

impl ReverseViewerControlHandler {
    /// A handler with a new random secret, see [`Self::secret`].
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner {
                secret: Secret::random(),
                next_id: AtomicU64::new(1),
                subscription: Mutex::new(None),
            }),
        }
    }

    /// What a viewer must send in [`RERUN_HTTP_HEADER_VIEWER_CONTROL_SECRET`] on every call.
    pub fn secret(&self) -> &Secret {
        &self.inner.secret
    }

    /// The service that a viewer subscribes to.
    ///
    /// Refuses a call without the secret before decoding its request, so that a caller without
    /// the secret cannot make this process buffer a large message.
    pub fn reverse_service(
        &self,
    ) -> InterceptedService<ReverseViewerControlServiceServer<Self>, SecretCheck> {
        // An answer can carry a screenshot.
        let service = ReverseViewerControlServiceServer::new(self.clone())
            .max_decoding_message_size(re_redap_client::MAX_DECODING_MESSAGE_SIZE);
        InterceptedService::new(
            service,
            SecretCheck {
                inner: Arc::clone(&self.inner),
            },
        )
    }

    /// The `ViewerControlService` of the subscribed viewer.
    ///
    /// Only for use in this process: it does not check the secret, so never serve it.
    pub fn viewer_service(&self) -> ViewerControlServiceServer<Self> {
        ViewerControlServiceServer::new(self.clone())
            .max_decoding_message_size(re_redap_client::MAX_DECODING_MESSAGE_SIZE)
    }

    /// Identifies the current subscription, `None` while no viewer is subscribed.
    pub fn subscription_id(&self) -> Option<SubscriptionId> {
        self.inner
            .subscription
            .lock()
            .as_ref()
            .map(|subscription| subscription.id)
    }

    /// Send `kind` to the subscribed viewer, and wait for its answer.
    async fn call<T>(
        &self,
        kind: subscribe_response::Kind,
        pending_reply: impl FnOnce(oneshot::Sender<tonic::Result<T>>) -> PendingReply,
    ) -> tonic::Result<T> {
        let request_id = RequestId(self.inner.next_id.fetch_add(1, Ordering::Relaxed));
        let (reply_tx, reply_rx) = oneshot::channel();
        let stream_waker = {
            let mut subscription = self.inner.subscription.lock();
            let Some(subscription) = subscription.as_mut() else {
                return Err(tonic::Status::unavailable("No viewer is subscribed"));
            };
            if MAX_OUTSTANDING_REQUESTS <= subscription.queued.len() + subscription.in_flight.len()
            {
                return Err(tonic::Status::resource_exhausted(format!(
                    "The viewer already has {MAX_OUTSTANDING_REQUESTS} outstanding requests"
                )));
            }
            subscription.queued.push_back(QueuedRequest {
                request: SubscribeResponse {
                    request_id: request_id.0,
                    kind: Some(kind),
                },
                reply: pending_reply(reply_tx),
            });
            subscription.stream_waker.take()
        };
        if let Some(waker) = stream_waker {
            waker.wake();
        }

        let _forget = ForgetOnDrop {
            inner: &self.inner,
            request_id,
        };
        match tokio::time::timeout(REQUEST_TIMEOUT, reply_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(oneshot::Canceled)) => Err(tonic::Status::unavailable(
                "The viewer unsubscribed or was replaced before answering",
            )),
            Err(_elapsed) => Err(tonic::Status::deadline_exceeded(format!(
                "The viewer did not answer within {REQUEST_TIMEOUT:?}"
            ))),
        }
    }
}

/// Refuses the calls that lack the secret of a [`ReverseViewerControlHandler`].
#[derive(Clone)]
pub struct SecretCheck {
    inner: Arc<Inner>,
}

impl tonic::service::Interceptor for SecretCheck {
    fn call(&mut self, request: tonic::Request<()>) -> tonic::Result<tonic::Request<()>> {
        let Some(secret) = request
            .metadata()
            .get(RERUN_HTTP_HEADER_VIEWER_CONTROL_SECRET)
        else {
            return Err(tonic::Status::unauthenticated(format!(
                "Missing `{RERUN_HTTP_HEADER_VIEWER_CONTROL_SECRET}`"
            )));
        };
        if self.inner.secret.is(secret.as_bytes()) {
            Ok(request)
        } else {
            Err(tonic::Status::unauthenticated(format!(
                "Wrong `{RERUN_HTTP_HEADER_VIEWER_CONTROL_SECRET}`"
            )))
        }
    }
}

/// Removes a request that is no longer waited for, so that a late answer gets `NOT_FOUND`.
struct ForgetOnDrop<'a> {
    inner: &'a Inner,
    request_id: RequestId,
}

impl Drop for ForgetOnDrop<'_> {
    fn drop(&mut self) {
        if let Some(subscription) = self.inner.subscription.lock().as_mut()
            && subscription.in_flight.remove(&self.request_id).is_none()
        {
            subscription
                .queued
                .retain(|queued| queued.request.request_id != self.request_id.0);
        }
    }
}

/// The requests to a subscribed viewer.
///
/// Dropping it, e.g. when the viewer goes away, ends its subscription, unless another one replaced
/// it already.
pub struct RequestStream {
    inner: Arc<Inner>,
    subscription_id: SubscriptionId,

    /// Whether the stream has told the viewer that another subscription replaced it.
    told_replaced: bool,
}

impl futures::Stream for RequestStream {
    type Item = tonic::Result<SubscribeResponse>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.told_replaced {
            return Poll::Ready(None);
        }
        let mut subscription = this.inner.subscription.lock();
        let Some(subscription) = subscription
            .as_mut()
            .filter(|sub| sub.id == this.subscription_id)
        else {
            this.told_replaced = true;
            return Poll::Ready(Some(Err(tonic::Status::aborted(
                "Another viewer subscribed in place of this one",
            ))));
        };
        if let Some(QueuedRequest { request, reply }) = subscription.queued.pop_front() {
            subscription
                .in_flight
                .insert(RequestId(request.request_id), reply);
            Poll::Ready(Some(Ok(request)))
        } else {
            subscription.stream_waker = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

impl Drop for RequestStream {
    fn drop(&mut self) {
        let ended = self
            .inner
            .subscription
            .lock()
            .take_if(|sub| sub.id == self.subscription_id);
        // Dropping the senders wakes their callers outside the subscription lock.
        drop(ended);
    }
}

#[tonic::async_trait]
impl ReverseViewerControlService for ReverseViewerControlHandler {
    type SubscribeStream = RequestStream;

    async fn subscribe(
        &self,
        _request: tonic::Request<SubscribeRequest>,
    ) -> tonic::Result<tonic::Response<Self::SubscribeStream>> {
        let subscription_id = SubscriptionId(self.inner.next_id.fetch_add(1, Ordering::Relaxed));
        let previous = self.inner.subscription.lock().replace(Subscription {
            id: subscription_id,
            queued: VecDeque::new(),
            in_flight: HashMap::new(),
            stream_waker: None,
        });
        if let Some(waker) = previous.and_then(|sub| sub.stream_waker) {
            waker.wake();
        }

        Ok(tonic::Response::new(RequestStream {
            inner: Arc::clone(&self.inner),
            subscription_id,
            told_replaced: false,
        }))
    }

    async fn respond(
        &self,
        request: tonic::Request<RespondRequest>,
    ) -> tonic::Result<tonic::Response<RespondResponse>> {
        let RespondRequest { request_id, result } = request.into_inner();
        let request_id = RequestId(request_id);
        let pending_reply = self
            .inner
            .subscription
            .lock()
            .as_mut()
            .and_then(|subscription| subscription.in_flight.remove(&request_id))
            .ok_or_else(|| no_request_waits(request_id))?;

        pending_reply.complete(request_id, result)?;
        Ok(tonic::Response::new(RespondResponse {}))
    }
}

#[tonic::async_trait]
impl ViewerControlService for ReverseViewerControlHandler {
    async fn viewer_control(
        &self,
        request: tonic::Request<ViewerControlRequest>,
    ) -> tonic::Result<tonic::Response<ViewerControlResponse>> {
        let kind = subscribe_response::Kind::ViewerControl(request.into_inner());
        self.call(kind, PendingReply::ViewerControl)
            .await
            .map(tonic::Response::new)
    }

    async fn egui_inspect(
        &self,
        request: tonic::Request<EguiInspectRequest>,
    ) -> tonic::Result<tonic::Response<EguiInspectResponse>> {
        let kind = subscribe_response::Kind::EguiInspect(request.into_inner());
        self.call(kind, PendingReply::EguiInspect)
            .await
            .map(tonic::Response::new)
    }
}

fn no_request_waits(request_id: RequestId) -> tonic::Status {
    tonic::Status::not_found(format!("No request {request_id} waits for an answer"))
}

/// The gRPC status for a failure that the viewer reported in its answer.
///
/// The proto maps an unset or unknown code, which `code()` reads as `Unspecified`, to `INTERNAL`.
fn status_of(err: ViewerControlError) -> tonic::Status {
    let code = match err.code() {
        ViewerControlErrorCode::InvalidArgument => tonic::Code::InvalidArgument,
        ViewerControlErrorCode::NotFound => tonic::Code::NotFound,
        ViewerControlErrorCode::FailedPrecondition => tonic::Code::FailedPrecondition,
        ViewerControlErrorCode::Unspecified | ViewerControlErrorCode::Internal => {
            tonic::Code::Internal
        }
    };
    tonic::Status::new(code, err.message)
}

#[cfg(test)]
mod tests {
    use futures::StreamExt as _;
    use re_protos::viewer_control::v1alpha1::{
        GetStateRequest, GetStateResponse, ViewerControlOp as _, viewer_control_request,
        viewer_control_response,
    };

    use super::*;

    type GetStateCall<'a> =
        futures::future::BoxFuture<'a, tonic::Result<tonic::Response<ViewerControlResponse>>>;

    fn add_secret<T>(mut request: tonic::Request<T>, secret: &str) -> tonic::Request<T> {
        request.metadata_mut().insert(
            RERUN_HTTP_HEADER_VIEWER_CONTROL_SECRET,
            secret.parse().expect("ASCII"),
        );
        request
    }

    /// Serve `handler` on a free loopback port, and connect to it.
    async fn serve(handler: &ReverseViewerControlHandler) -> tonic::transport::Channel {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a free port");
        let addr = listener.local_addr().expect("a local address");
        tokio::spawn(
            tonic::transport::Server::builder()
                .add_service(handler.reverse_service())
                .serve_with_incoming(tonic::transport::server::TcpIncoming::from(listener)),
        );
        tonic::transport::Endpoint::from_shared(format!("http://{addr}"))
            .expect("a valid endpoint")
            .connect()
            .await
            .expect("the server is up")
    }

    async fn subscribe(handler: &ReverseViewerControlHandler) -> RequestStream {
        handler
            .subscribe(tonic::Request::new(SubscribeRequest {}))
            .await
            .expect("the right secret")
            .into_inner()
    }

    /// Poll the call until it has queued its request and is waiting for the viewer.
    async fn start_get_state(handler: &ReverseViewerControlHandler) -> GetStateCall<'_> {
        let request = GetStateRequest {}.into_envelope();
        let mut call = handler.viewer_control(tonic::Request::new(request));
        assert!(
            futures::poll!(&mut call).is_pending(),
            "expected a waiting call"
        );
        call
    }

    async fn get_state<'a>(
        handler: &'a ReverseViewerControlHandler,
        stream: &mut RequestStream,
    ) -> (RequestId, GetStateCall<'a>) {
        let call = start_get_state(handler).await;
        let request = stream
            .next()
            .await
            .expect("a request")
            .expect("not an error");
        assert!(matches!(
            request.kind,
            Some(subscribe_response::Kind::ViewerControl(
                ViewerControlRequest {
                    kind: Some(viewer_control_request::Kind::GetState(_))
                }
            ))
        ));
        (RequestId(request.request_id), call)
    }

    async fn respond(
        handler: &ReverseViewerControlHandler,
        request_id: RequestId,
        result: Option<respond_request::Result>,
    ) -> tonic::Result<()> {
        let request_id = request_id.0;
        handler
            .respond(tonic::Request::new(RespondRequest { request_id, result }))
            .await
            .map(|_| ())
    }

    fn get_state_response(viewer_id: &str) -> respond_request::Result {
        respond_request::Result::ViewerControl(ViewerControlResponse {
            kind: Some(viewer_control_response::Kind::GetState(GetStateResponse {
                viewer_id: Some(viewer_id.to_owned()),
                ..Default::default()
            })),
        })
    }

    fn error(code: i32) -> respond_request::Result {
        respond_request::Result::Error(ViewerControlError {
            code,
            message: "nope".to_owned(),
        })
    }

    async fn status_of_call(call: GetStateCall<'_>) -> tonic::Code {
        call.await.expect_err("a failed call").code()
    }

    #[tokio::test]
    async fn a_request_reaches_the_subscribed_viewer_and_its_answer_comes_back() {
        let handler = ReverseViewerControlHandler::new();
        let mut stream = subscribe(&handler).await;

        let (request_id, call) = get_state(&handler, &mut stream).await;
        assert_ne!(request_id.0, 0, "0 means unset");
        respond(&handler, request_id, Some(get_state_response("web")))
            .await
            .expect("answers a waiting request");

        let response = call.await.expect("the answer").into_inner();
        assert!(matches!(
            response.kind,
            Some(viewer_control_response::Kind::GetState(GetStateResponse { viewer_id: Some(id), .. })) if id == "web"
        ));

        let err = respond(&handler, request_id, Some(get_state_response("web")))
            .await
            .expect_err("answered already");
        assert_eq!(err.code(), tonic::Code::NotFound);
    }

    #[tokio::test]
    async fn only_calls_with_the_secret_are_served() {
        use re_protos::reverse_viewer_control::v1alpha1::reverse_viewer_control_service_client::ReverseViewerControlServiceClient;

        let handler = ReverseViewerControlHandler::new();
        let channel = serve(&handler).await;
        let client = |secret: Option<&str>| {
            let secret = secret.map(str::to_owned);
            ReverseViewerControlServiceClient::with_interceptor(channel.clone(), move |request| {
                Ok(match &secret {
                    Some(secret) => add_secret(request, secret),
                    None => request,
                })
            })
        };
        let nothing_waits = RespondRequest {
            request_id: 1,
            result: None,
        };

        let right = handler.secret().to_string();
        let almost = &right[1..];
        for (secret, problem) in [
            (None, "Missing"),
            (Some("wrong"), "Wrong"),
            (Some(almost), "Wrong"),
        ] {
            let err = client(secret)
                .subscribe(SubscribeRequest {})
                .await
                .expect_err("subscribed without the secret");
            assert_eq!(err.code(), tonic::Code::Unauthenticated);
            assert!(err.message().starts_with(problem), "{err}");
            let err = client(secret)
                .respond(nothing_waits.clone())
                .await
                .expect_err("answered without the secret");
            assert_eq!(err.code(), tonic::Code::Unauthenticated);
            assert!(err.message().starts_with(problem), "{err}");
        }
        assert_eq!(handler.subscription_id(), None);

        let err = client(Some(&right))
            .respond(nothing_waits)
            .await
            .expect_err("no request waits");
        assert_eq!(err.code(), tonic::Code::NotFound, "past the secret check");
    }

    #[tokio::test]
    async fn a_call_without_a_subscribed_viewer_fails_at_once() {
        let handler = ReverseViewerControlHandler::new();
        let err = handler
            .viewer_control(tonic::Request::new(GetStateRequest {}.into_envelope()))
            .await
            .expect_err("no viewer");
        assert_eq!(err.code(), tonic::Code::Unavailable);
    }

    #[tokio::test]
    async fn a_new_subscription_aborts_the_old_one_and_fails_its_requests() {
        let handler = ReverseViewerControlHandler::new();
        let mut old_stream = subscribe(&handler).await;
        let (request_id, call) = get_state(&handler, &mut old_stream).await;
        let unread_call = start_get_state(&handler).await;

        let mut new_stream = subscribe(&handler).await;
        let err = old_stream
            .next()
            .await
            .expect("an item")
            .expect_err("the end of the old stream");
        assert_eq!(err.code(), tonic::Code::Aborted);
        assert!(
            old_stream.next().await.is_none(),
            "The unread request is gone"
        );
        assert_eq!(status_of_call(call).await, tonic::Code::Unavailable);
        assert_eq!(status_of_call(unread_call).await, tonic::Code::Unavailable);

        let err = respond(&handler, request_id, Some(get_state_response("web")))
            .await
            .expect_err("failed already");
        assert_eq!(err.code(), tonic::Code::NotFound);

        // Dropping the old stream must not end the new subscription.
        drop(old_stream);
        let (request_id, call) = get_state(&handler, &mut new_stream).await;
        respond(&handler, request_id, Some(get_state_response("web")))
            .await
            .expect("the new subscription serves");
        call.await.expect("the answer");
    }

    #[tokio::test]
    async fn a_viewer_that_goes_away_fails_its_requests_at_once() {
        let handler = ReverseViewerControlHandler::new();
        let mut stream = subscribe(&handler).await;
        let (_, call) = get_state(&handler, &mut stream).await;

        drop(stream);
        assert_eq!(handler.subscription_id(), None);
        assert_eq!(status_of_call(call).await, tonic::Code::Unavailable);
    }

    #[tokio::test(start_paused = true)]
    async fn replacing_an_idle_subscription_wakes_its_stream() {
        let handler = ReverseViewerControlHandler::new();
        let mut old_stream = subscribe(&handler).await;

        let (last, _new_stream) = tokio::select! {
            biased;
            () = tokio::time::sleep(REQUEST_TIMEOUT) => panic!("replacement did not wake the stream"),
            result = futures::future::join(old_stream.next(), subscribe(&handler)) => result,
        };
        let err = last
            .expect("the reason the stream ended")
            .expect_err("replaced");
        assert_eq!(err.code(), tonic::Code::Aborted);
        assert!(old_stream.next().await.is_none());
    }

    #[test]
    fn a_malformed_answer_after_the_caller_goes_away_is_not_found() {
        let (reply_tx, reply_rx) = oneshot::channel();
        drop(reply_rx);

        let err = PendingReply::ViewerControl(reply_tx)
            .complete(RequestId(1), None)
            .expect_err("the caller stopped waiting");
        assert_eq!(err.code(), tonic::Code::NotFound);
    }

    #[tokio::test]
    async fn a_wrong_answer_fails_the_request() {
        let handler = ReverseViewerControlHandler::new();
        let mut stream = subscribe(&handler).await;

        let egui_inspect = respond_request::Result::EguiInspect(EguiInspectResponse::default());
        for result in [None, Some(egui_inspect)] {
            let (request_id, call) = get_state(&handler, &mut stream).await;
            let err = respond(&handler, request_id, result)
                .await
                .expect_err("not an answer to `GetState`");
            assert_eq!(err.code(), tonic::Code::InvalidArgument);
            assert_eq!(status_of_call(call).await, tonic::Code::Internal);
        }
    }

    #[tokio::test]
    async fn a_reported_failure_keeps_its_code() {
        let handler = ReverseViewerControlHandler::new();
        let mut stream = subscribe(&handler).await;

        for (code, expected) in [
            (
                ViewerControlErrorCode::NotFound as i32,
                tonic::Code::NotFound,
            ),
            (
                ViewerControlErrorCode::Unspecified as i32,
                tonic::Code::Internal,
            ),
            (12345, tonic::Code::Internal),
        ] {
            let (request_id, call) = get_state(&handler, &mut stream).await;
            respond(&handler, request_id, Some(error(code)))
                .await
                .expect("a failure is an answer too");
            assert_eq!(status_of_call(call).await, expected, "code {code}");
        }
    }

    /// A viewer that subscribes over the network is controlled with the client of
    /// `ViewerControlService`, as if it served that itself.
    #[tokio::test]
    async fn a_viewer_subscribed_over_grpc_answers_the_viewer_control_client() {
        use re_protos::reverse_viewer_control::v1alpha1::reverse_viewer_control_service_client::ReverseViewerControlServiceClient;
        use re_protos::viewer_control::v1alpha1::viewer_control_service_client::ViewerControlServiceClient;

        let handler = ReverseViewerControlHandler::new();
        let secret = handler.secret().to_string();
        let mut viewer = ReverseViewerControlServiceClient::with_interceptor(
            serve(&handler).await,
            move |request: tonic::Request<()>| Ok(add_secret(request, &secret)),
        );
        let mut requests = viewer
            .subscribe(SubscribeRequest {})
            .await
            .expect("the right secret")
            .into_inner();

        let call = tokio::spawn({
            let mut client = ViewerControlServiceClient::new(handler.viewer_service());
            async move {
                client
                    .egui_inspect(EguiInspectRequest {
                        request: b"ping".to_vec(),
                    })
                    .await
            }
        });

        let request = requests
            .next()
            .await
            .expect("a request")
            .expect("not an error");
        let Some(subscribe_response::Kind::EguiInspect(EguiInspectRequest { request: bytes })) =
            request.kind
        else {
            panic!("expected `EguiInspect`, got {:?}", request.kind);
        };
        viewer
            .respond(RespondRequest {
                request_id: request.request_id,
                result: Some(respond_request::Result::EguiInspect(EguiInspectResponse {
                    response: bytes,
                })),
            })
            .await
            .expect("a waiting request");

        let response = call
            .await
            .expect("no panic")
            .expect("the viewer answers")
            .into_inner();
        assert_eq!(response.response, b"ping");
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_that_times_out_takes_no_late_answer() {
        let handler = ReverseViewerControlHandler::new();
        let mut stream = subscribe(&handler).await;
        let (request_id, call) = get_state(&handler, &mut stream).await;

        assert_eq!(status_of_call(call).await, tonic::Code::DeadlineExceeded);
        let err = respond(&handler, request_id, Some(get_state_response("web")))
            .await
            .expect_err("timed out already");
        assert_eq!(err.code(), tonic::Code::NotFound);
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_that_times_out_before_delivery_never_reaches_the_viewer() {
        let handler = ReverseViewerControlHandler::new();
        let mut stream = subscribe(&handler).await;
        let call = start_get_state(&handler).await;

        assert_eq!(status_of_call(call).await, tonic::Code::DeadlineExceeded);
        assert!(
            futures::poll!(stream.next()).is_pending(),
            "the expired request is gone"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn queued_and_in_flight_requests_share_the_limit() {
        let handler = ReverseViewerControlHandler::new();
        let mut stream = subscribe(&handler).await;
        let (_, _in_flight) = get_state(&handler, &mut stream).await;
        let mut queued = Vec::new();
        for _ in 1..MAX_OUTSTANDING_REQUESTS {
            queued.push(start_get_state(&handler).await);
        }

        let err = handler
            .viewer_control(tonic::Request::new(GetStateRequest {}.into_envelope()))
            .await
            .expect_err("the viewer is at capacity");
        assert_eq!(err.code(), tonic::Code::ResourceExhausted);

        drop(queued);
        assert!(
            futures::poll!(stream.next()).is_pending(),
            "canceled requests are gone"
        );
        let _next = start_get_state(&handler).await;
    }
}
