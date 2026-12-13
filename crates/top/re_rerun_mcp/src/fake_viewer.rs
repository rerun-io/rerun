//! A stand-in for a running viewer's `ViewerControlService`, for tests of the MCP server.

use egui_inspection::protocol::{self, Response};
use re_protos::viewer_control::v1alpha1::{
    EguiInspectRequest, EguiInspectResponse, GetStateResponse, ViewerControlRequest,
    ViewerControlResponse, viewer_control_request as request, viewer_control_response as response,
    viewer_control_service_server::{ViewerControlService, ViewerControlServiceServer},
};
use url::Url;

/// Answers just enough of `ViewerControlService` to connect and read the viewer's state.
pub struct FakeViewer {
    /// What `GetState` reports as the viewer's id.
    viewer_id: Option<String>,
}

impl FakeViewer {
    /// Serve a viewer that reports `viewer_id` on `addr`, until the returned task is aborted.
    pub fn serve(
        addr: std::net::SocketAddr,
        viewer_id: Option<&str>,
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
    pub async fn serve_on_free_port(viewer_id: Option<&str>) -> Url {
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

    fn service(viewer_id: Option<&str>) -> ViewerControlServiceServer<Self> {
        ViewerControlServiceServer::new(Self {
            viewer_id: viewer_id.map(str::to_owned),
        })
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
                viewer_id: self.viewer_id.clone(),
                ..Default::default()
            }),
            Some(request::Kind::ListCommands(_)) => {
                response::Kind::ListCommands(Default::default())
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
