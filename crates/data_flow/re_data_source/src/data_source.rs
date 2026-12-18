use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
use anyhow::Context as _;
use re_async::AsyncRuntimeHandle;
use re_log_channel::{LogReceiver, LogSource, RecordingOpenBehavior};
use re_log_types::RecordingId;
use re_redap_client::ConnectionRegistryHandle;

use crate::stream_rrd_from_http::stream_from_http_to_channel;

pub type AuthErrorHandler =
    Arc<dyn Fn(re_uri::DatasetUri, &re_redap_client::ClientCredentialsError) + Send + Sync>;

/// Somewhere we can get Rerun logging data from.
// TODO(emilk): there is a lot of overlap between this and `ViewerUrl`
#[derive(Clone, Debug)]
#[cfg_attr(not(target_arch = "wasm32"), derive(PartialEq, Eq))]
pub enum LogDataSource {
    /// A remote file, served over http.
    ///
    /// Could be an `.rrd` recording, `.rbl` blueprint, `.mcap`, `.png`, `.glb`, etc.
    HttpUrl {
        /// The full URL, including any query parameters (e.g. the signature of a presigned URL).
        url: url::Url,
    },

    /// A local file.
    File {
        /// How we got to know about the file.
        file_source: re_log_msg::FileSource,

        /// The file's path or, on web, its display name.
        path: std::path::PathBuf,

        /// Recordings holding shared assets.
        ///
        /// They are registered with the file's dataset before the file is opened, and only when
        /// the file goes to the internal catalog with the "Load files via Viewer catalog" setting
        /// on.
        #[cfg(not(target_arch = "wasm32"))]
        assets: Vec<std::path::PathBuf>,

        /// The browser file selected through the file dialog or drag-and-drop.
        #[cfg(target_arch = "wasm32")]
        file: web_sys::File,
    },

    // RRD data streaming in from standard input.
    #[cfg(not(target_arch = "wasm32"))]
    Stdin,

    /// A `rerun://` URI pointing to a recording.
    RedapDatasetSegment {
        uri: re_uri::DatasetUri,

        open_behavior: RecordingOpenBehavior,
    },

    /// A `rerun+http://` URI pointing to a Rerun Relay.
    RedapRelay(re_uri::RelayUri),
}

/// Options for [`LogDataSource::from_uri`].
#[derive(Clone, Debug, Default)]
pub struct FromUriOptions {
    /// If `true`, accept extensionless HTTP URLs for magic-bytes-based format detection.
    ///
    /// This should be `true` at external entry points (CLI, explicit user URL input),
    /// but `false` when parsing URLs from viewer-internal links, where extensionless
    /// URLs (e.g. `https://rerun.com/docs/log/tutorial`) should fall through to be opened in
    /// the browser.
    pub accept_extensionless_http: bool,
}

/// Which variant of [`LogDataSource`] a [`LogDataSourceAnalytics`] is about.
#[derive(Clone, Copy, Debug)]
pub enum LogDataSourceType {
    /// [`LogDataSource::File`].
    FilePath,

    /// [`LogDataSource::HttpUrl`].
    HttpUrl,

    /// [`LogDataSource::RedapDatasetSegment`].
    RedapDatasetSegment,

    /// [`LogDataSource::RedapRelay`].
    RedapRelay,

    /// `LogDataSource::Stdin`, which only native builds have.
    Stdin,
}

impl LogDataSource {
    /// Tries to classify a URI into a [`LogDataSource`].
    ///
    /// Tries to figure out if it looks like a local path,
    /// a web-socket address, a grpc url, a http url, etc.
    ///
    /// Note that not all URLs are log data sources!
    /// For instance a pure server or entry url is not a source of log data.
    pub fn from_uri(
        _file_source: re_log_msg::FileSource,
        input: &str,
        options: &FromUriOptions,
    ) -> Option<Self> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            fn looks_like_a_file_path(input: &str) -> bool {
                // Files must have a supported extension.
                let file_extension = input
                    .rsplit_once('.')
                    .map_or(input, |(_, extension)| extension);
                if !re_importer::is_supported_file_extension(file_extension) {
                    return false;
                }

                if input.starts_with('/')
                    || input.starts_with("./")
                    || input.starts_with("../")
                    || looks_like_windows_abs_path(input)
                {
                    return true;
                }

                if url::Url::parse(input).is_ok() {
                    // An explicit URI scheme cannot name a local path. Windows paths are handled
                    // above because the URL parser interprets their drive letter as a scheme.
                    return false;
                }

                // Multiple dots probably indicate a URL, such as `example.com/foo.zip`.
                input.split('.').count() == 2
            }

            // Reading from standard input in non-TTY environments (e.g. GitHub Actions, but I'm sure we can
            // come up with more convoluted than that…) can lead to many unexpected,
            // platform-specific problems that aren't even necessarily consistent across runs.
            //
            // In order to avoid having to swallow errors based on unreliable heuristics (or inversely:
            // throwing errors when we shouldn't), we just make reading from standard input explicit.
            if input == "-" {
                return Some(Self::Stdin);
            }

            if input == "/" {
                // Technically an existing path, but not likely what the user wants.
                // In particular, when typing `/` in the command palette,
                // we don't want to offer opening the entire filesystem.
                return None;
            }

            let path = std::path::PathBuf::from(input);
            let path = file_url_to_path(input)
                .or_else(|| (path.exists() || looks_like_a_file_path(input)).then_some(path));
            if let Some(path) = path {
                return Some(Self::File {
                    file_source: _file_source,
                    path,
                    assets: Vec::new(),
                });
            }
        }

        // A dataset url without a segment names no data to load.
        if let Ok(uri) = input.parse::<re_uri::DatasetUri>()
            && uri.segment_id.is_some()
        {
            Some(Self::RedapDatasetSegment {
                uri,
                open_behavior: RecordingOpenBehavior::OpenAndSelect,
            })
        } else if let Ok(uri) = input.parse::<re_uri::RelayUri>() {
            Some(Self::RedapRelay(uri))
        } else {
            // Only do magic bytes loading if the url has a protocol
            // without this, `anything` or `xyz` would be a proper url we'd try to load from
            let mut was_proper_http_url = true;
            let url = url::Url::parse(input)
                .or_else(|_| {
                    was_proper_http_url = false;
                    url::Url::parse(&format!("http://{input}"))
                })
                .ok()?;

            // `data:` and `blob:` URLs are only supported on the web.
            #[cfg(target_arch = "wasm32")]
            if url.scheme() == "data" || url.scheme() == "blob" {
                return Some(Self::HttpUrl { url });
            }

            // We can only load http/s urls, so don't try to load any other schemes
            if url.scheme() != "http" && url.scheme() != "https" {
                return None;
            }

            let path = url.path();
            let extension = std::path::Path::new(path)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("");

            // If the url contains a `?url=…` param, it'll be parsed as a `ViewerUrl` later
            // so don't try loading it as a `HttpUrl` if it doesn't have a file extension we know.
            let contains_viewer_query_url_param = url.query_pairs().any(|(key, _)| key == "url");

            if re_importer::is_supported_file_extension(extension) {
                Some(Self::HttpUrl { url })
            } else if options.accept_extensionless_http
                && extension.is_empty()
                && was_proper_http_url
                && !contains_viewer_query_url_param
            {
                // No extension — accept the URL and try to detect format after download
                Some(Self::HttpUrl { url })
            } else if contains_viewer_query_url_param {
                // This is a web viewer URL with a `?url=` parameter.
                // Extract the URL parameter and try to parse it as a redap URI.
                let (_, value) = url.query_pairs().find(|(key, _)| key == "url")?;
                if let Ok(uri) = value.parse::<re_uri::DatasetUri>()
                    && uri.segment_id.is_some()
                {
                    Some(Self::RedapDatasetSegment {
                        uri,
                        open_behavior: RecordingOpenBehavior::OpenAndSelect,
                    })
                } else if let Ok(uri) = value.parse::<re_uri::RelayUri>() {
                    Some(Self::RedapRelay(uri))
                } else {
                    None
                }
            } else {
                None // Has an extension but it's not one we support
            }
        }
    }

    /// Stream the data from the given data source.
    ///
    /// Will do minimal checks (e.g. that the file exists), for synchronous errors,
    /// but the loading is done in a background task.
    ///
    /// `on_redap_err` should handle authentication errors by showing a login prompt.
    pub fn stream(
        self,
        async_runtime: &AsyncRuntimeHandle,
        on_auth_err: AuthErrorHandler,
        connection_registry: &ConnectionRegistryHandle,
    ) -> anyhow::Result<LogReceiver> {
        self.stream_with_options(
            async_runtime,
            on_auth_err,
            connection_registry,
            re_redap_client::StreamingOptions::default(),
        )
    }

    /// Like [`Self::stream`], but with additional options controlling streaming behavior.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            clippy::unnecessary_wraps,
            reason = "Native file imports can fail synchronously"
        )
    )]
    pub fn stream_with_options(
        self,
        async_runtime: &AsyncRuntimeHandle,
        on_auth_err: AuthErrorHandler,
        connection_registry: &ConnectionRegistryHandle,
        streaming_options: re_redap_client::StreamingOptions,
    ) -> anyhow::Result<LogReceiver> {
        re_tracing::profile_function!();

        match self {
            Self::HttpUrl { url } => {
                let extension = std::path::Path::new(url.path())
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .unwrap_or_default()
                    .to_lowercase();
                let is_rrd = matches!(extension.as_str(), "rrd" | "rbl");
                if is_rrd {
                    Ok(stream_from_http_to_channel(url))
                } else {
                    Ok(crate::fetch_file_from_http::fetch_and_load(&url))
                }
            }

            Self::File {
                file_source,
                path,
                #[cfg(not(target_arch = "wasm32"))]
                    assets: _,
                #[cfg(target_arch = "wasm32")]
                file,
            } => {
                let (tx, rx) = re_log_channel::log_channel(LogSource::File { path: path.clone() });

                // This recording will be communicated to all `Importer`s, which may or may not
                // decide to use it depending on whether they want to share a common recording
                // or not.
                let shared_recording_id = RecordingId::random();
                let settings = re_importer::ImporterSettings {
                    opened_store_id: file_source.recommended_store_id().cloned(),
                    force_store_info: file_source.force_store_info(),
                    ..re_importer::ImporterSettings::recommended(shared_recording_id)
                };

                #[cfg(not(target_arch = "wasm32"))]
                re_importer::import_from_path(&settings, file_source, &path, &tx)
                    .with_context(|| format!("{path:?}"))?;

                #[cfg(target_arch = "wasm32")]
                async_runtime.spawn_future(async move {
                    re_log::debug!("Reading {}…", path.display());
                    let bytes = match re_web::fs::read_file(file).await {
                        Ok(bytes) => bytes,
                        Err(err) => {
                            tx.quit(Some(Box::new(err))).ok();
                            return;
                        }
                    };
                    re_log::debug!(
                        "{} was {}",
                        path.display(),
                        re_format::format_bytes(bytes.len() as _)
                    );

                    if let Err(err) = re_importer::import_from_file_contents(
                        &settings,
                        file_source,
                        &path,
                        std::borrow::Cow::Borrowed(&bytes),
                        &tx,
                    ) {
                        tx.quit(Some(Box::new(err))).ok();
                    }
                });

                Ok(rx)
            }

            #[cfg(not(target_arch = "wasm32"))]
            Self::Stdin => {
                let (tx, rx) = re_log_channel::log_channel(LogSource::Stdin);

                crate::load_stdin::load_stdin(tx).with_context(|| "stdin".to_owned())?;

                Ok(rx)
            }

            Self::RedapDatasetSegment { uri, open_behavior } => {
                let (tx, rx) =
                    re_log_channel::log_channel(re_log_channel::LogSource::RedapGrpcStream {
                        uri: uri.clone(),
                        open_behavior,
                    });

                let connection = connection_registry.connection_handle(uri.origin.clone());
                let uri_clone = uri.clone();
                let tx_err = tx.clone();
                let stream_segment = async move {
                    let client = connection.client().await?;
                    re_redap_client::stream_blueprint_and_segment_from_server(
                        client,
                        tx,
                        uri_clone,
                        streaming_options,
                    )
                    .await
                };

                async_runtime.spawn_future(async move {
                    if let Err(err) = stream_segment.await {
                        if let Some(err) = err.as_client_credentials_error() {
                            on_auth_err(uri, err);
                        } else {
                            tx_err.quit(Some(Box::new(err))).ok();
                        }
                    }
                });
                Ok(rx)
            }

            Self::RedapRelay(uri) => Ok(re_relay_client::stream(async_runtime, uri)),
        }
    }

    /// Returns analytics data for this data source.
    pub fn analytics(&self) -> LogDataSourceAnalytics {
        match self {
            Self::HttpUrl { url, .. } => {
                let file_extension = std::path::Path::new(url.path())
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|s| s.to_lowercase());
                LogDataSourceAnalytics {
                    source_type: LogDataSourceType::HttpUrl,
                    file_extension,
                    file_source: None,
                }
            }

            Self::File {
                file_source, path, ..
            } => {
                let file_extension = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|s| s.to_lowercase());
                LogDataSourceAnalytics {
                    source_type: LogDataSourceType::FilePath,
                    file_extension,
                    file_source: Some(Self::file_source_to_analytics_str(file_source)),
                }
            }

            #[cfg(not(target_arch = "wasm32"))]
            Self::Stdin => LogDataSourceAnalytics {
                source_type: LogDataSourceType::Stdin,
                file_extension: None,
                file_source: None,
            },

            Self::RedapDatasetSegment { .. } => LogDataSourceAnalytics {
                source_type: LogDataSourceType::RedapDatasetSegment,
                file_extension: None,
                file_source: None,
            },

            Self::RedapRelay(_) => LogDataSourceAnalytics {
                source_type: LogDataSourceType::RedapRelay,
                file_extension: None,
                file_source: None,
            },
        }
    }

    fn file_source_to_analytics_str(file_source: &re_log_msg::FileSource) -> &'static str {
        use re_log_msg::FileSource;
        match file_source {
            FileSource::Cli => "cli",
            FileSource::Uri => "uri",
            FileSource::DragAndDrop { .. } => "drag_and_drop",
            FileSource::FileDialog { .. } => "file_dialog",
            FileSource::Sdk => "sdk",
        }
    }

    /// Convert the data source to a URI string, if possible.
    #[cfg_attr(
        not(target_arch = "wasm32"),
        expect(clippy::unnecessary_wraps, reason = "Wasm data sources may lack a URI")
    )]
    pub fn as_uri(&self) -> Option<String> {
        match self {
            Self::HttpUrl { url, .. } => Some(url.to_string()),
            #[cfg(not(target_arch = "wasm32"))]
            Self::File { path, .. } => Some(format!("file://{}", path.display())),
            #[cfg(target_arch = "wasm32")]
            Self::File { .. } => None,
            #[cfg(not(target_arch = "wasm32"))]
            Self::Stdin => Some("-".to_owned()),
            Self::RedapDatasetSegment { uri, .. } => Some(uri.to_string()),
            Self::RedapRelay(uri) => Some(uri.to_string()),
        }
    }
}

/// Analytics data extracted from a [`LogDataSource`].
#[derive(Clone, Debug)]
pub struct LogDataSourceAnalytics {
    /// The type of data source.
    pub source_type: LogDataSourceType,

    /// The file extension if applicable (e.g., "rrd", "png", "glb").
    pub file_extension: Option<String>,

    /// How the file was opened (e.g., "cli", `file_dialog`, `drag_and_drop`).
    /// Only applicable for file-based sources.
    pub file_source: Option<&'static str>,
}

/// Whether `input` is an absolute Windows path, i.e. a UNC path or one behind a drive letter.
///
/// See <https://learn.microsoft.com/en-us/dotnet/standard/io/file-path-formats>.
#[cfg(not(target_arch = "wasm32"))]
fn looks_like_windows_abs_path(input: &str) -> bool {
    let path = input.as_bytes();
    path.starts_with(br"\\")
        || (path.get(1).copied() == Some(b':')
            && matches!(path.get(2).copied(), Some(b'/' | b'\\')))
}

/// The local path a `file://` URL names, e.g. `/tmp/a b.rrd` for `file:///tmp/a%20b.rrd`.
///
/// The meaning of a `file://` URL is platform-specific, so this follows the host platform:
/// a drive letter and a host naming a UNC share are only paths on Windows.
/// `None` for anything that is not a `file://` URL naming a path on this platform.
#[cfg(not(target_arch = "wasm32"))]
fn file_url_to_path(input: &str) -> Option<std::path::PathBuf> {
    let url = url::Url::parse(input).ok()?;
    if url.scheme() != "file" || url.path() == "/" {
        // A pathless URL such as `file://foo` names no file, and `Url::to_file_path`
        // debug-asserts on one when compiled for Windows.
        return None;
    }
    url.to_file_path().ok()
}

#[cfg(test)]
mod tests {
    use re_log_msg::FileSource;

    use super::*;

    #[cfg(not(target_arch = "wasm32"))]
    fn path_of(url: &str) -> Option<std::path::PathBuf> {
        match LogDataSource::from_uri(FileSource::Uri, url, &FromUriOptions::default()) {
            Some(LogDataSource::File { path, .. }) => Some(path),
            Some(other) => panic!("{url} should be a file or nothing, got {other:?}"),
            None => None,
        }
    }

    #[cfg(unix)]
    #[test]
    fn file_urls_become_paths() {
        use std::path::PathBuf;

        assert_eq!(
            path_of("file:///tmp/a.rrd"),
            Some(PathBuf::from("/tmp/a.rrd"))
        );
        assert_eq!(
            path_of("file:///tmp/a%20b.rrd"),
            Some(PathBuf::from("/tmp/a b.rrd"))
        );
        assert_eq!(
            path_of("file://localhost/tmp/a.rrd"),
            Some(PathBuf::from("/tmp/a.rrd"))
        );
        assert_eq!(
            path_of("file://LOCALHOST/tmp/a.rrd"),
            Some(PathBuf::from("/tmp/a.rrd"))
        );
        assert_eq!(path_of("/tmp/a.rrd"), Some(PathBuf::from("/tmp/a.rrd")));

        // Only Windows has hosts and drive letters in its paths.
        assert_eq!(path_of("file://server/share/a.rrd"), None);
        assert_eq!(
            path_of("file:///C:/a.rrd"),
            Some(PathBuf::from("/C:/a.rrd"))
        );

        // Neither names a file.
        assert_eq!(path_of("file://foo"), None);
        assert_eq!(path_of("file:///"), None);
    }

    #[cfg(windows)]
    #[test]
    fn file_urls_become_paths() {
        use std::path::PathBuf;

        assert_eq!(
            path_of("file:///C:/a.rrd"),
            Some(PathBuf::from(r"C:\a.rrd"))
        );
        assert_eq!(
            path_of("file:///C:/a%20b.rrd"),
            Some(PathBuf::from(r"C:\a b.rrd"))
        );
        assert_eq!(
            path_of("file://localhost/C:/a.rrd"),
            Some(PathBuf::from(r"C:\a.rrd"))
        );
        assert_eq!(
            path_of("file://server/share/a%20b.rrd"),
            Some(PathBuf::from(r"\\server\share\a b.rrd"))
        );

        // A Windows path needs a drive letter or a host.
        assert_eq!(path_of("file:///tmp/a.rrd"), None);

        // Neither names a file.
        assert_eq!(path_of("file://foo"), None);
        assert_eq!(path_of("file:///"), None);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn test_data_source_from_uri() {
        let mut failed = false;

        let file = [
            "foo.rrd",
            "foo.png",
            "/foo/bar/baz.rbl",
            "D:/file.jpg",
            "D:\\file.jpg",
            "D:\\directory.with.dots\\file.jpg",
            "\\\\server.example\\share\\file.jpg", // https://learn.microsoft.com/en-us/dotnet/standard/io/file-path-formats#unc-paths
            "//server.example/share/file.jpg",
        ];
        let http = [
            "http://example.com/foo.rrd",
            "https://example.com/foo.rrd",
            "http://example.com/foo.rrd?useless_param=1",
            "example.zip/foo.rrd",
            "www.foo.zip/foo.rrd",
            "www.foo.zip/blueprint.rbl",
            "https://example.com/recording.mcap",
            "https://example.com/scene.glb",
            "https://example.com/photo.png",
            "https://example.com/video.mp4",
            // Since the path has an explicit extension, this will be parsed as a DataSource and
            // not a `ViewerUrl` (see invalid section below)
            "https://example.com/some-file.rrd?url=recording.rrd",
        ];
        // Extensionless URLs — only accepted when accept_extensionless_http is true
        let extensionless_http = [
            "https://example.com/download",
            "https://example.com/api/file?id=123",
            "https://storage.example.com/abc123?token=xyz",
            "https://example.com/files?my.id",
        ];
        let grpc = [
            // segment_id (new)
            "rerun://127.0.0.1:1234/dataset/1830B33B45B963E7774455beb91701ae/data?segment_id=sid",
            "rerun://127.0.0.1:1234/dataset/1830B33B45B963E7774455beb91701ae/data?segment_id=sid&time_range=timeline@1230ms..1m12s",
            "rerun+http://example.com/dataset/1830B33B45B963E7774455beb91701ae/data?segment_id=sid",
            // partition_id (legacy, for backward compatibility)
            "rerun://127.0.0.1:1234/dataset/1830B33B45B963E7774455beb91701ae/data?partition_id=pid",
        ];

        let relay = [
            "rerun+http://127.0.0.1:9876/relay",
            "rerun+https://127.0.0.1:9876/relay",
            "rerun+http://example.com/relay",
        ];

        let invalid = [
            // This will be ignored as a DataSource so it can later be parsed as a
            // `ViewerUrl` (due to the ?url=)
            "https://example.com/some-file?url=recording.rrd",
            // Extensionless urls need a proper http protocol present, otherwise even `aaaa` would
            // be parsed as an http url.
            "example.com/some-file",
            "aaaa",
            // `data:`/`blob:` URLs are only supported on the web; on native they're rejected.
            // See the wasm-only branch in `from_uri`.
            "data:application/octet-stream;base64,UlJEMAo=",
            "data:,inline-text",
            "blob:https://example.com/550e8400-e29b-41d4-a716-446655440000",
            // A `file://` URL with a host but no path names no file.
            "file://foo",
            "s3://example-bucket/recording.rrd",
            "gs://bucket/file.rrd",
            "ftp://host/file.rrd",
            "custom://host/file.rrd",
        ];

        let file_source = FileSource::DragAndDrop {
            recommended_store_id: None,
            force_store_info: false,
        };
        let default_options = FromUriOptions::default();
        let extensionless_options = FromUriOptions {
            accept_extensionless_http: true,
        };

        for uri in file {
            let data_source = LogDataSource::from_uri(file_source.clone(), uri, &default_options);
            if !matches!(data_source, Some(LogDataSource::File { .. })) {
                eprintln!(
                    "Expected {uri:?} to be categorized as File. Instead it got parsed as {data_source:?}"
                );
                failed = true;
            }
        }

        for uri in http {
            let data_source = LogDataSource::from_uri(file_source.clone(), uri, &default_options);
            if !matches!(data_source, Some(LogDataSource::HttpUrl { .. })) {
                eprintln!(
                    "Expected {uri:?} to be categorized as HttpUrl. Instead it got parsed as {data_source:?}"
                );
                failed = true;
            }
        }

        // Extensionless URLs are accepted when accept_extensionless_http is true
        for uri in extensionless_http {
            let data_source =
                LogDataSource::from_uri(file_source.clone(), uri, &extensionless_options);
            if !matches!(data_source, Some(LogDataSource::HttpUrl { .. })) {
                eprintln!(
                    "Expected {uri:?} to be categorized as HttpUrl (with accept_extensionless_http=true). Instead it got parsed as {data_source:?}"
                );
                failed = true;
            }

            // …but rejected when accept_extensionless_http is false
            let data_source = LogDataSource::from_uri(file_source.clone(), uri, &default_options);
            if data_source.is_some() {
                eprintln!(
                    "Expected {uri:?} to be None (with accept_extensionless_http=false). Instead it got parsed as {data_source:?}"
                );
                failed = true;
            }
        }

        for uri in grpc {
            let data_source = LogDataSource::from_uri(file_source.clone(), uri, &default_options);
            if !matches!(data_source, Some(LogDataSource::RedapDatasetSegment { .. })) {
                eprintln!(
                    "Expected {uri:?} to be categorized as redap dataset segment. Instead it got parsed as {data_source:?}"
                );
                failed = true;
            }
        }

        for uri in relay {
            let data_source = LogDataSource::from_uri(file_source.clone(), uri, &default_options);
            if !matches!(data_source, Some(LogDataSource::RedapRelay { .. })) {
                eprintln!(
                    "Expected {uri:?} to be categorized as RedapRelay. Instead it got parsed as {data_source:?}"
                );
                failed = true;
            }
        }

        for uri in invalid {
            let data_source =
                LogDataSource::from_uri(file_source.clone(), uri, &extensionless_options);
            if data_source.is_some() {
                eprintln!("Expected {uri:?} to be None. Instead it got parsed as {data_source:?}");
                failed = true;
            }
        }

        assert!(!failed, "one or more test cases failed");
    }

    #[test]
    fn test_data_source_from_viewer_url() {
        // This is the sort of url:s we get when sharing copying links from the web viewer:

        let url = "https://customer.cloud.rerun.io/?url=rerun%3A%2F%2Fapi.customer.cloud.rerun.io%3A443%2Fdataset%2F18A23D2FAC59F8572563b312ef21f53b%3Fsegment_id%3Dthe_segment_name";

        let data_source = LogDataSource::from_uri(FileSource::Cli, url, &FromUriOptions::default());
        assert_eq!(
            data_source,
            Some(LogDataSource::RedapDatasetSegment {
                uri: re_uri::DatasetUri {
                    origin: "api.customer.cloud.rerun.io:443".parse().unwrap(),
                    dataset_id: "18A23D2FAC59F8572563b312ef21f53b".parse().unwrap(),
                    resource: re_uri::DatasetResource::Segments,
                    segment_id: Some("the_segment_name".into()),
                    fragment: Default::default(),
                },
                open_behavior: RecordingOpenBehavior::OpenAndSelect,
            })
        );
    }
}
