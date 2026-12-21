use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use re_protos::common::v1alpha1::ext;
#[cfg(unix)]
use tokio::signal::unix::{SignalKind, signal};
#[cfg(windows)]
use tokio::signal::windows::{ctrl_break, ctrl_close};
use tracing::{info, warn};

use crate::{NamedPath, NamedPathCollection, ServerBuilder, ServerHandle};

const DEFAULT_HOST: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

// ---

#[derive(Clone, Debug, clap::Parser)]
#[clap(author, version, about)]
pub struct Args {
    /// IP address to listen on.
    ///
    /// The default is `127.0.0.1` and so only accepts connections from this machine.
    /// Use `0.0.0.0` to also accept connections from other machines.
    #[clap(long, default_value_t = DEFAULT_HOST)]
    pub host: IpAddr,

    /// Port to bind to.
    #[clap(long, short = 'p', default_value_t = 51234)]
    pub port: u16,

    /// Configure a persistent local directory (repeatable). Relative paths use the server's working directory at startup.
    #[clap(long, value_name = "ALIAS=PATH")]
    pub storage: Vec<crate::LocalStorageLocation>,

    /// Configure an existing local directory as read-only (repeatable). Writes to it are refused; registration still reads from it.
    #[clap(long, value_name = "ALIAS=PATH")]
    pub read_only_storage: Vec<crate::LocalStorageLocation>,

    /// Override the `default_storage` directory in the viewer's data directory.
    /// Equivalent to `--storage default=<PATH>`.
    #[clap(long, value_name = "PATH")]
    pub default_storage: Option<crate::LocalStoragePath>,

    /// Use a private temporary directory removed on shutdown. Cannot be combined with --storage, --read-only-storage, or --default-storage.
    #[clap(long, conflicts_with_all = ["storage", "read_only_storage", "default_storage"])]
    pub temporary: bool,

    // TODO(ab): expose this to the CLI
    /// Load a set of RRDs as a dataset (can be specified multiple times).
    ///
    /// All the paths in the path collections must point at RRD files. Directories are not
    /// supported.
    #[clap(skip)]
    pub datasets: Vec<NamedPathCollection>,

    /// Load a directory of RRD as dataset (can be specified multiple times).
    /// You can specify only a path or provide a name such as
    /// `-d my_dataset=./path/to/files`
    #[clap(long = "dataset", short = 'd', value_name = "[NAME=]DIR_PATH")]
    pub dataset_prefixes: Vec<NamedPath>,

    /// Load a lance file as a table (can be specified multiple times).
    /// You can specify only a path or provide a name such as
    /// `-t my_table=./path/to/table`
    #[clap(long = "table", short = 't', value_name = "[NAME=]TABLE_PATH")]
    pub tables: Vec<NamedPath>,

    /// Artificial latency to add to each request (in milliseconds).
    #[clap(long, default_value_t = 0)]
    pub latency_ms: u16,

    /// Artificial bandwidth limit for responses (e.g. '10MiB' for 10 mebibytes per second).
    #[clap(long, value_parser = parse_bandwidth_limit)]
    pub bandwidth_limit: Option<u64>,

    /// Additional origin patterns allowed to make cross-origin requests to the server
    /// (can be specified multiple times).
    ///
    /// By default, only `localhost`, `127.0.0.1`, `[::1]`, `rerun.com`, `rerun.io`, and their subdomains are allowed.
    /// Patterns are matched against the full `Origin` header value,
    /// using glob-style matching where `*` matches any sequence of characters.
    #[clap(long = "cors-allow-origin")]
    pub cors_allow_origin: Vec<String>,
}

/// The `--bandwidth-limit` argument is not a valid bandwidth.
#[derive(Debug, thiserror::Error)]
#[error("expected a bandwidth like '10MB' or '1GiB', got {0:?}")]
struct InvalidBandwidthLimit(String);

fn parse_bandwidth_limit(s: &str) -> Result<u64, InvalidBandwidthLimit> {
    re_format::parse_bytes(s)
        .and_then(|b| u64::try_from(b).ok())
        .ok_or_else(|| InvalidBandwidthLimit(s.to_owned()))
}

impl Default for Args {
    fn default() -> Self {
        Self {
            host: DEFAULT_HOST,
            port: 51234,
            storage: vec![],
            read_only_storage: vec![],
            default_storage: None,
            temporary: false,
            datasets: vec![],
            dataset_prefixes: vec![],
            tables: vec![],
            latency_ms: 0,
            bandwidth_limit: None,
            cors_allow_origin: Vec::new(),
        }
    }
}

impl Args {
    /// Waits for the server to start, and return a handle to it.
    ///
    /// Use [`ServerHandle::connect_addr`] for the address to connect to.
    ///
    /// `build_info` describes the binary hosting the server, and is what the server reports
    /// from its version endpoints.
    pub async fn create_server_handle(
        self,
        build_info: re_build_info::BuildInfo,
    ) -> anyhow::Result<ServerHandle> {
        let Self {
            host,
            port,
            mut storage,
            read_only_storage,
            temporary,
            default_storage,
            datasets,
            dataset_prefixes,
            tables,
            latency_ms,
            bandwidth_limit,
            cors_allow_origin,
        } = self;

        if let Some(path) = default_storage {
            storage.push(crate::LocalStorageLocation::default_at(path)?);
        }
        storage.extend(
            read_only_storage
                .into_iter()
                .map(crate::LocalStorageLocation::read_only),
        );

        anyhow::ensure!(
            !temporary || storage.is_empty(),
            "temporary mode cannot be combined with configured storage locations"
        );

        let server_builder = ServerBuilder::bind(SocketAddr::new(host, port))?;

        let (handler, write_upload_route) = {
            let mut builder = if temporary {
                crate::RerunCloudHandlerBuilder::new_temporary(build_info.clone())
            } else {
                crate::RerunCloudHandlerBuilder::new_with_storage(build_info.clone(), storage)
            };

            for NamedPathCollection { name, paths } in datasets {
                builder = builder
                    .with_rrds_as_dataset(
                        name,
                        paths,
                        ext::IfDuplicateBehavior::Error,
                        crate::OnError::Continue,
                    )
                    .await?;
            }

            for dataset_prefix in &dataset_prefixes {
                builder = builder
                    .with_directory_as_dataset(
                        dataset_prefix,
                        ext::IfDuplicateBehavior::Error,
                        crate::OnError::Continue,
                    )
                    .await?;
            }

            #[cfg_attr(not(feature = "lance"), expect(clippy::never_loop))]
            for table in &tables {
                cfg_select! {
                    feature = "lance" => {
                        builder = builder
                            .with_directory_as_table(table, ext::IfDuplicateBehavior::Error)
                            .await?;
                    }
                    _ => {
                        _ = table;
                        anyhow::bail!("re_db_local was not compiled with the 'lance' feature");
                    }
                }
            }

            builder.build_with_write_access()?
        };
        let handler = handler.with_catalog_growth_reports();
        let watch_events_subscribers = handler.watch_events_subscribers();
        let rerun_cloud_server =
            re_protos::cloud::v1alpha1::rerun_cloud_service_server::RerunCloudServiceServer::new(
                handler,
            )
            .max_decoding_message_size(re_relay_server::MAX_DECODING_MESSAGE_SIZE)
            .max_encoding_message_size(re_relay_server::MAX_ENCODING_MESSAGE_SIZE);

        let version = build_info.to_string();
        let server_builder = server_builder
            .with_service(rerun_cloud_server)
            .with_http_route(
                "/version",
                axum::routing::get(move || std::future::ready(version.clone())),
            )
            .with_http_route("/upload/{grant}", write_upload_route)
            .with_artificial_latency(std::time::Duration::from_millis(latency_ms as _))
            .with_bandwidth_limit(bandwidth_limit)
            .with_cors_allowed_origins(cors_allow_origin);

        let server = server_builder.build();
        let async_runtime =
            re_async::AsyncRuntimeHandle::from_current_tokio_runtime_or_wasmbindgen()?;

        let server_handle = server.start(&async_runtime).await?;

        re_analytics::record(|| re_analytics::event::DbLocalStarted {
            listens_beyond_localhost: !host.is_loopback(),
        });

        Ok(server_handle.with_watch_events_subscribers(watch_events_subscribers))
    }

    pub async fn run_async(self, build_info: re_build_info::BuildInfo) -> anyhow::Result<()> {
        let mut server_handle = self.create_server_handle(build_info).await?;

        #[cfg(unix)]
        let mut term_signal = signal(SignalKind::terminate())?;
        #[cfg(windows)]
        let mut term_signal = ctrl_close()?;

        #[cfg(unix)]
        let mut int_signal = signal(SignalKind::interrupt())?;
        #[cfg(windows)]
        let mut int_signal = ctrl_break()?;

        tokio::select! {
            _ = term_signal.recv() => {
                info!("received SIGTERM, gracefully shutting down");
            }

            _ = int_signal.recv() => {
                info!("received SIGINT, gracefully shutting down");
            }

            () = server_handle.wait_for_shutdown() => {
                warn!("gRPC endpoint shut down on its own, terminating redap-server");
            }
        }

        Ok(())
    }
}
