//! A stand-in for a running viewer's `ViewerControlService`, for tests of the MCP server.

use std::sync::Arc;

use egui_inspection::protocol::{self, Response};
use futures::StreamExt as _;
use re_protos::headers::RERUN_HTTP_HEADER_VIEWER_CONTROL_SECRET;
use re_protos::reverse_viewer_control::v1alpha1::{
    RespondRequest, SubscribeRequest, SubscribeResponse, ViewerControlError, respond_request,
    reverse_viewer_control_service_client::ReverseViewerControlServiceClient, subscribe_response,
};
use re_protos::reverse_viewer_control::{LINK_ENDPOINT_PARAMETER, LINK_SECRET_KEY};
use re_protos::viewer_control::v1alpha1::{
    EguiInspectRequest, EguiInspectResponse, GetStateResponse, SaveScreenshotRequest,
    SaveScreenshotResponse, ViewerControlRequest, ViewerControlResponse, ViewerId,
    viewer_control_request as request, viewer_control_response as response,
    viewer_control_service_server::{ViewerControlService, ViewerControlServiceServer},
};
use url::Url;

/// Answers just enough of `ViewerControlService` to connect and read the viewer's state.
pub struct FakeViewer {
    /// What `GetState` reports as the viewer's id.
    viewer_id: Option<ViewerId>,
}

impl FakeViewer {
    /// Serve a viewer that reports `viewer_id` on `addr`, until the returned task is aborted.
    pub fn serve(
        addr: std::net::SocketAddr,
        viewer_id: Option<ViewerId>,
    ) -> tokio::task::JoinHandle<()> {
        let service = Self::service(viewer_id);
        tokio::spawn(async move {
            if let Err(err) = tonic::transport::Server::builder()
                .add_service(service)
                .serve(addr)
                .await
            {
                re_log::error!("The fake viewer stopped serving: {err}\nAddress: {addr}");
            }
        })
    }

    /// Serve a viewer that reports `viewer_id` on a free port, and return its endpoint.
    pub async fn serve_on_free_port(viewer_id: Option<ViewerId>) -> Url {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a free port");
        let addr = listener.local_addr().expect("a local address");
        tokio::spawn(
            tonic::transport::Server::builder()
                .add_service(Self::service(viewer_id))
                .serve_with_incoming(tonic::transport::server::TcpIncoming::from(listener)),
        );
        Url::parse(&format!("http://{addr}")).expect("a valid URL")
    }

    /// Follow a link from `viewer_open_web` as a web viewer would: subscribe to the server it
    /// names, and answer as a viewer that reports `viewer_id`, until the returned task is aborted.
    pub async fn open_link_as_web_viewer(
        link: &Url,
        viewer_id: Option<ViewerId>,
    ) -> tokio::task::JoinHandle<()> {
        let endpoint = link
            .query_pairs()
            .find_map(|(key, value)| (key == LINK_ENDPOINT_PARAMETER).then(|| value.into_owned()))
            .expect("an endpoint in the query");
        let secret: tonic::metadata::AsciiMetadataValue = link
            .fragment()
            .and_then(|fragment| fragment.strip_prefix(LINK_SECRET_KEY)?.strip_prefix('='))
            .expect("a secret in the fragment")
            .parse()
            .expect("an ASCII secret");

        let channel = tonic::transport::Endpoint::from_shared(endpoint)
            .expect("a valid endpoint")
            .connect()
            .await
            .expect("the server listens");
        let mut client = ReverseViewerControlServiceClient::with_interceptor(
            channel,
            move |mut request: tonic::Request<()>| {
                request
                    .metadata_mut()
                    .insert(RERUN_HTTP_HEADER_VIEWER_CONTROL_SECRET, secret.clone());
                Ok(request)
            },
        );
        let mut requests = client
            .subscribe(SubscribeRequest {})
            .await
            .expect("the right secret")
            .into_inner();

        let viewer = Arc::new(Self { viewer_id });
        tokio::spawn(async move {
            while let Some(Ok(SubscribeResponse { request_id, kind })) = requests.next().await {
                let result = viewer.answer(kind).await.unwrap_or_else(|err| {
                    respond_request::Result::Error(ViewerControlError {
                        code: err.code() as i32,
                        message: err.message().to_owned(),
                    })
                });
                let response = RespondRequest {
                    request_id,
                    result: Some(result),
                };
                if let Err(err) = client.respond(response).await {
                    re_log::warn!("The fake web viewer failed to answer: {err}");
                }
            }
        })
    }

    async fn answer(
        &self,
        kind: Option<subscribe_response::Kind>,
    ) -> tonic::Result<respond_request::Result> {
        match kind {
            Some(subscribe_response::Kind::ViewerControl(request)) => self
                .viewer_control(tonic::Request::new(request))
                .await
                .map(|response| respond_request::Result::ViewerControl(response.into_inner())),
            Some(subscribe_response::Kind::EguiInspect(request)) => self
                .egui_inspect(tonic::Request::new(request))
                .await
                .map(|response| respond_request::Result::EguiInspect(response.into_inner())),
            None => Err(tonic::Status::invalid_argument("unknown kind of request")),
        }
    }

    fn service(viewer_id: Option<ViewerId>) -> ViewerControlServiceServer<Self> {
        ViewerControlServiceServer::new(Self { viewer_id })
    }
}

#[tonic::async_trait]
impl ViewerControlService for FakeViewer {
    async fn viewer_control(
        &self,
        request: tonic::Request<ViewerControlRequest>,
    ) -> tonic::Result<tonic::Response<ViewerControlResponse>> {
        let kind = match request.into_inner().kind {
            Some(request::Kind::GetLogs(_)) => response::Kind::GetLogs(Default::default()),
            Some(request::Kind::GetState(_)) => response::Kind::GetState(GetStateResponse {
                viewer_id: self.viewer_id.as_ref().map(|id| id.as_str().to_owned()),
                ..Default::default()
            }),
            Some(request::Kind::ListCommands(_)) => {
                response::Kind::ListCommands(Default::default())
            }
            // Claims to have saved it, but writes no file.
            Some(request::Kind::SaveScreenshot(SaveScreenshotRequest {
                file_path: Some(_),
                ..
            })) => response::Kind::SaveScreenshot(SaveScreenshotResponse { png: None }),
            // A 2×1 PNG.
            Some(request::Kind::SaveScreenshot(SaveScreenshotRequest {
                file_path: None, ..
            })) => {
                let mut png = std::io::Cursor::new(Vec::new());
                image::RgbImage::new(2, 1)
                    .write_to(&mut png, image::ImageFormat::Png)
                    .map_err(|err| tonic::Status::internal(err.to_string()))?;
                response::Kind::SaveScreenshot(SaveScreenshotResponse {
                    png: Some(png.into_inner()),
                })
            }
            _ => return Err(tonic::Status::unimplemented("not part of the fake")),
        };
        Ok(tonic::Response::new(ViewerControlResponse {
            kind: Some(kind),
        }))
    }

    async fn egui_inspect(
        &self,
        _request: tonic::Request<EguiInspectRequest>,
    ) -> tonic::Result<tonic::Response<EguiInspectResponse>> {
        let info = Response::Info {
            label: Some("fake viewer".to_owned()),
            egui_version: String::new(),
        };
        let response =
            protocol::encode_body(&info).map_err(|err| tonic::Status::internal(err.to_string()))?;
        Ok(tonic::Response::new(EguiInspectResponse { response }))
    }
}
