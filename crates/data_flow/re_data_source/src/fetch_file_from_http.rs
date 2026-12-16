use std::path::{Path, PathBuf};

use re_log::ResultExt as _;
use re_log_channel::{LogReceiver, LogSender, LogSource, url_display_name};
use re_log_msg::FileSource;
use re_log_types::RecordingId;

/// Fetch a file from an HTTP URL and load it using all available importers.
///
/// Unlike RRD streaming which decodes incrementally, this downloads the entire file
/// first, then passes the bytes through [`re_importer::import_from_file_contents`].
///
/// This works for all file types supported by the importers (MCAP, images, 3D models, etc.).
pub fn fetch_and_load(url: &url::Url) -> LogReceiver {
    let filename = PathBuf::from(
        url.path_segments()
            .and_then(|mut segments| segments.next_back())
            .unwrap_or("downloaded_file"),
    );

    let (tx, rx) = re_log_channel::log_channel(LogSource::HttpStream { url: url.clone() });

    re_log::debug!("Fetching file from {:?}…", url_display_name(url));

    let request = re_http::client().get(url.clone());
    let url = url.clone();
    re_http::spawn(async move {
        let result = re_http::fetch(request).await;
        let load = move || load_response(result, &filename, &url, &tx);
        cfg_select! {
            target_arch = "wasm32" => { load(); }
            _ => {
                // Importing can block, e.g. on an external importer, so keep it off the HTTP runtime.
                if let Err(err) = std::thread::Builder::new()
                    .name("fetch_and_load".to_owned())
                    .spawn(load)
                {
                    re_log::error!("Failed to spawn a thread for loading the file: {err}");
                }
            }
        }
    });

    rx
}

fn load_response(
    result: Result<re_http::BufferedResponse, re_http::Error>,
    filename: &Path,
    url: &url::Url,
    tx: &LogSender,
) {
    match result {
        Ok(response) => {
            if !response.is_success() {
                re_log::error!(
                    url = url_display_name(url),
                    "Failed to fetch: {}",
                    response.status
                );
                tx.quit(Some(Box::new(std::io::Error::other(format!(
                    "Failed to fetch file: HTTP {}",
                    response.status
                )))))
                .warn_on_err_once("Failed to send quit marker");
                return;
            }

            re_log::debug!(
                "Fetched {} ({}), loading…",
                url_display_name(url),
                re_format::format_bytes(response.bytes.len() as f64)
            );

            // If the URL-derived filename has no recognized extension,
            // try to detect the format from Content-Type header or magic bytes.
            let filename = detect_filename(filename, &response);

            let shared_recording_id = RecordingId::random();
            let settings = re_importer::ImporterSettings {
                force_store_info: true,
                ..re_importer::ImporterSettings::recommended(shared_recording_id)
            };

            if let Err(err) = re_importer::import_from_file_contents(
                &settings,
                FileSource::Uri,
                &filename,
                std::borrow::Cow::Borrowed(&response.bytes),
                tx,
            ) {
                re_log::error!(path = %filename.display(), "Failed to load: {err}");
                tx.quit(Some(Box::new(err)))
                    .warn_on_err_once("Failed to send quit marker");
            }

            // `import_from_file_contents` internally calls `send()` which calls `tx.quit(None)`
            // when all data has been forwarded, so we don't need to call it here on success.
        }
        Err(err) => {
            re_log::error!(url = url_display_name(url), "Failed to fetch: {err}");
            tx.quit(Some(Box::new(std::io::Error::other(format!(
                "Failed to fetch file: {err}",
            )))))
            .warn_on_err_once("Failed to send quit marker");
        }
    }
}

/// If `url_filename` has no recognized extension, try to detect the format
/// from the Content-Type header, then from magic bytes.
fn detect_filename(url_filename: &Path, response: &re_http::BufferedResponse) -> PathBuf {
    let has_known_extension = url_filename
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(re_importer::is_supported_file_extension);

    if has_known_extension {
        return url_filename.to_owned();
    }

    let with_extension = |ext: &str| {
        let mut filename = url_filename.as_os_str().to_owned();
        filename.push(".");
        filename.push(ext);
        PathBuf::from(filename)
    };

    // Try Content-Type header
    if let Some(content_type) = response.content_type()
        && let Some(ext) = re_importer::content_type_to_extension(content_type)
    {
        return with_extension(&ext);
    }

    // Try magic bytes
    if let Some(ext) = re_importer::detect_format_from_bytes(&response.bytes) {
        return with_extension(&ext);
    }

    url_filename.to_owned()
}
