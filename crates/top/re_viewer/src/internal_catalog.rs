//! The in-process "internal catalog" [`re_db_local`].
//!
//! The app hosts a single in-process [`re_db_local`] (the "internal catalog").
//! The viewer then loads local resources by registering them with that catalog and opening the
//! resulting redap segment URI, instead of importing them directly.
//!
//! The viewer talks to the catalog in-process via [`InternalCatalog::connection`].
//! On native, the same handler and its upload route are also served on the Viewer server's port so
//! that other local processes can reach it.
//! The served endpoint is restricted to connections from the local machine.

#[cfg(not(target_arch = "wasm32"))]
use std::net::SocketAddr;
use std::sync::Arc;

use re_db_local::RerunCloudHandlerBuilder;
use re_redap_client::Connection;

#[cfg(not(target_arch = "wasm32"))]
use {
    re_db_local::RerunCloudHandler,
    re_protos::cloud::v1alpha1::rerun_cloud_service_server::RerunCloudServiceServer,
};

/// The in-process internal catalog.
pub struct InternalCatalog {
    /// The in-process connection the viewer uses to talk to the catalog.
    pub connection: Connection,

    /// The single handler shared between [`Self::connection`] and [`Self::grpc_service`].
    #[cfg(not(target_arch = "wasm32"))]
    handler: Arc<RerunCloudHandler>,

    #[cfg(not(target_arch = "wasm32"))]
    write_upload_route: axum::routing::MethodRouter,

    #[cfg(target_arch = "wasm32")]
    opfs_root: std::path::PathBuf,
}

impl InternalCatalog {
    /// The origin under which the catalog is registered.
    pub fn origin(&self) -> &re_uri::Origin {
        self.connection.origin()
    }

    /// The filesystem root used for objects staged for this catalog.
    pub fn storage_dir(&self) -> &std::path::Path {
        cfg_select! {
            target_arch = "wasm32" => &self.opfs_root,
            _ => self.handler.default_storage_dir(),
        }
    }

    /// The catalog as a gRPC service, to be served (loopback-only) on the Viewer server's port.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn grpc_service(&self) -> RerunCloudServiceServer<RerunCloudHandler> {
        RerunCloudServiceServer::from_arc(self.handler.clone())
            .max_decoding_message_size(re_redap_client::MAX_DECODING_MESSAGE_SIZE)
    }

    /// For testing: who is subscribed to the catalog's events.
    #[cfg(feature = "testing")]
    #[cfg(not(target_arch = "wasm32"))]
    pub fn watch_events_subscribers(&self) -> re_db_local::WatchEventsSubscribers {
        self.handler.watch_events_subscribers()
    }

    /// The HTTP endpoint for redeeming write grants.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn write_upload_route(&self) -> axum::routing::MethodRouter {
        self.write_upload_route.clone()
    }
}

/// Build the in-process internal catalog, addressed at the Viewer server's port.
#[cfg(not(target_arch = "wasm32"))]
pub fn build(relay_addr: SocketAddr, build_info: re_build_info::BuildInfo) -> InternalCatalog {
    let origin = re_uri::Origin::http_local_host(relay_addr.port());
    let (handler, write_upload_route) = RerunCloudHandlerBuilder::new_temporary(build_info)
        .build_with_write_access()
        .expect("failed to build internal catalog");
    let handler = Arc::new(handler);
    let connection = Connection::from_service(
        origin,
        handler.clone(),
        re_db_local::capabilities(),
        re_db_local::PROTOCOL_LEVEL,
    );

    InternalCatalog {
        connection,
        handler,
        write_upload_route,
    }
}

/// Build the in-process internal catalog.
#[cfg(target_arch = "wasm32")]
pub fn build(build_info: re_build_info::BuildInfo) -> InternalCatalog {
    let handler = Arc::new(RerunCloudHandlerBuilder::new(build_info).build());

    // The Wasm catalog lives purely in-process; the loopback address is a stable identity for the
    // in-memory handler (matching the native construction), not a reachable endpoint.
    let origin = re_uri::Origin::http_local_host(0);

    let connection = Connection::from_service(
        origin,
        handler,
        re_db_local::capabilities(),
        re_db_local::PROTOCOL_LEVEL,
    );

    InternalCatalog {
        connection,
        opfs_root: re_web::fs::root(),
    }
}
