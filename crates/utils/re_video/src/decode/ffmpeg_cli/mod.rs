mod ffmpeg;
mod ivf;
mod transcode;
mod version;

pub use ffmpeg::{Error, FFmpegCliDecoder};
pub use transcode::{TranscodedMp4, transcode_mp4};
pub use version::{
    FFMPEG_MINIMUM_VERSION_MAJOR, FFMPEG_MINIMUM_VERSION_MINOR, FFmpegVersion,
    FFmpegVersionParseError,
};

/// Download URL for the latest version of `FFmpeg` on the current platform.
/// None if the platform is not supported.
// TODO(andreas): as of writing, ffmpeg-sidecar doesn't define a download URL for linux arm.
pub fn ffmpeg_download_url() -> Option<url::Url> {
    let url = ffmpeg_sidecar::download::ffmpeg_download_url().ok()?;
    // `ffmpeg-sidecar` only has well-formed URLs.
    url.parse().ok()
}

/// The `ffmpeg` executable on `PATH`, if there is one.
///
/// Only a file lookup: unlike [`FFmpegVersion::for_executable_blocking`], it never waits on an
/// `ffmpeg` process, which can stall indefinitely on Windows.
pub fn ffmpeg_on_path() -> Option<std::path::PathBuf> {
    let file_name = format!("ffmpeg{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(&file_name))
        .find(|path| path.is_file())
}
