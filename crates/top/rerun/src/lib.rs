#![allow(clippy::iter_over_hash_type)]

//! # Rerun - Visualize streams of multimodal data.
//!
//! Add the `rerun` library to your crate with `cargo add rerun`.
//!
//! There is also a `rerun` binary.
//! The binary is required in order to stream log data
//! over the networks, and to open our `.rrd` data files.
//! If you need it, install the `rerun` binary with `cargo install rerun-cli --locked`.
//!
//!
//! ## Feature flags
#![doc = document_features::document_features!()]
//!
//!
//! ## Links
//! - [Examples](https://github.com/rerun-io/rerun/tree/latest/examples/rust)
//! - [High-level docs](https://rerun.io/docs)
//! - [Rust API docs](https://docs.rs/rerun/)
//! - [Troubleshooting](https://www.rerun.io/docs/getting-started/install-rerun#troubleshooting)
//!
//! There are many different ways of sending data to the Rerun Viewer depending on what you're
//! trying to achieve and whether the viewer is running in the same process as your code, in
//! another process, or even as a separate web application.
//!
//! Checkout [SDK Operating Modes](https://www.rerun.io/docs/log/sinks-and-modes#operating-modes) for an
//! overview of what's possible and how.
//!
//! If you get stuck on anything, open an issue at <https://github.com/rerun-io/rerun/issues>.
//! You can also ask questions on the [Rerun Discord](https://discord.gg/Gcm8BbTaAj).
//!
//!
//! ## Using the `rerun` binary
//! The `rerun` binary is required in order to stream log data
//! over the networks, and to open our `.rrd` data files.
//!
//! The binary can act either as a server, a viewer, or both,
//! depending on which options you use when you start it.
//!
//! Install it with `cargo install rerun-cli --locked`.
//!
//! Running just `rerun` will start the viewer, waiting for the logging library to connect
//! using [`RecordingStreamBuilder::connect_grpc`] (see below).
//!
//! You can run `rerun --help` for more info.
//!
//!
//! ## Using the `rerun` library
//! #### Logging
//! You first create a [`RecordingStream`] using [`RecordingStreamBuilder`].
//! You then use it to log some [`archetypes`] to a given [`EntityPath`] using [`RecordingStream::log`]:
//!
//! ```no_run
//! # use rerun::external::image;
//! # fn capture_image() -> image::DynamicImage { Default::default() }
//! # fn positions() -> Vec<rerun::Position3D> { Default::default() }
//! # fn colors() -> Vec<rerun::Color> { Default::default() }
//! // Stream log data to an awaiting `rerun` process.
//! let rec = rerun::RecordingStreamBuilder::new("rerun_example_app").connect_grpc()?;
//!
//! let points: Vec<rerun::Position3D> = positions();
//! let colors: Vec<rerun::Color> = colors();
//! let image: image::DynamicImage = capture_image();
//!
//! rec.set_time_sequence("frame", 42);
//! rec.log("path/to/points", &rerun::Points3D::new(points).with_colors(colors))?;
//! rec.log("path/to/image", &rerun::Image::from_color_model_and_tensor(rerun::ColorModel::RGB, image)?)?;
//!
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! #### Streaming to disk
//! Streaming data to a file on disk using the `.rrd` format:
//!
//! ```no_run
//! let rec = rerun::RecordingStreamBuilder::new("rerun_example_app").save("my_data.rrd")?;
//!
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! #### Buffering
//! You can buffer the log messages in memory and then show them in an embedded viewer:
//!
//! ```no_run
//! # let main_thread_token = re_capabilities::MainThreadToken::i_promise_i_am_on_the_main_thread();
//! # fn log_to(rec: &rerun::RecordingStream) {}
//! let (rec, storage) = rerun::RecordingStreamBuilder::new("rerun_example_app").memory()?;
//! log_to(&rec);
//!
//! // Will block program execution!
//! rerun::native_viewer::show(main_thread_token, storage.take());
//!
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! ```ignore
//! cargo install rerun --locked
//! rerun --help
//! ```
//!
//!
//! ## Forwarding text log events to Rerun
//! See [`Logger`].
//!

#![warn(missing_docs)] // Let's keep the this crate well-documented!

#[cfg(feature = "run")]
mod commands;

#[cfg(feature = "rrd")]
pub mod rrd;

#[cfg(feature = "sdk")]
mod sdk;

#[cfg(all(feature = "clap", not(target_arch = "wasm32")))]
pub mod clap;

/// Methods for spawning the native viewer and streaming the SDK log stream to it.
#[cfg(all(feature = "sdk", feature = "native_viewer"))]
pub mod native_viewer;

/// Runtime reflection types used when extending the viewer.
#[cfg(feature = "native_viewer")]
pub mod reflection {
    pub use re_viewer::{ViewApplicability, ViewReflection};
}

#[cfg(feature = "demo")]
pub mod demo_util;

#[cfg(feature = "log")]
pub mod log_integration;

#[cfg(feature = "run")]
pub use commands::{CallSource, run};
#[cfg(feature = "log")]
pub use log_integration::Logger;
#[cfg(feature = "log")]
pub use re_log::default_log_filter;
#[cfg(feature = "sdk")]
pub use sdk::*;

/// All the types required by the dataframe API.
#[cfg(feature = "dataframe")]
pub mod dataframe {
    pub use re_dataframe::*;
}

pub use re_capabilities::MainThreadToken;

/// Everything needed to build custom `ChunkStoreSubscriber`s.
pub use re_entity_db::external::re_chunk_store::{
    ChunkStore, ChunkStoreConfig, ChunkStoreDiff, ChunkStoreDiffAddition, ChunkStoreDiffDeletion,
    ChunkStoreDiffVirtualAddition, ChunkStoreEvent, ChunkStoreGeneration, ChunkStoreHandle,
    ChunkStoreSubscriber,
};
pub use re_log_types::StoreKind;

/// To register a new external importer, simply add an executable in your $PATH whose name
/// starts with this prefix.
// NOTE: this constant is duplicated in `re_data_source` to avoid an extra dependency here.
pub const EXTERNAL_IMPORTER_PREFIX: &str = "rerun-importer-";

/// When an external importer is asked to load some data that it doesn't know
/// how to load, it should exit with this exit code.
// NOTE: Always keep in sync with other languages.
// NOTE: this constant is duplicated in `re_data_source` to avoid an extra dependency here.
pub const EXTERNAL_IMPORTER_INCOMPATIBLE_EXIT_CODE: i32 = 66;

/// Re-exports of other crates.
pub mod external {
    #[cfg(feature = "db_local")]
    pub use ::re_db_local;
    pub use ::re_entity_db::external::*;
    #[cfg(feature = "clap")]
    #[cfg(not(target_arch = "wasm32"))]
    pub use clap;
    #[cfg(any(feature = "run", feature = "native_viewer"))]
    pub use re_crash_handler;
    #[cfg(feature = "run")]
    pub use re_data_source;
    #[cfg(any(feature = "sdk", feature = "server"))]
    pub use re_sdk::external::*;
    #[cfg(feature = "sdk")]
    pub use re_sdk_types;
    #[cfg(feature = "sdk")]
    pub use re_sdk_types::external::*;
    #[cfg(feature = "native_viewer")]
    pub use re_viewer;
    #[cfg(feature = "native_viewer")]
    // Work around for a nightly rust ICE
    // TODO(isse): Remove once https://github.com/rust-lang/rust/issues/158686 is fixed.
    #[doc(no_inline)]
    pub use re_viewer::external::*;
    pub use {
        ::re_arrow_util, ::re_build_info, ::re_entity_db, ::re_error, ::re_format, anyhow, arrow,
    };
}

#[cfg(all(test, feature = "sdk"))]
mod tests {
    /// Regression test for checking that `RowId`s are generated in-order (when single-threaded).
    ///
    /// Out-of-order row IDs is technically fine, but can cause unnecessary performance issues.
    ///
    /// See for instance <https://github.com/rerun-io/rerun/issues/4415>.
    #[test]
    fn test_row_id_order() {
        let mut hooks = re_chunk::BatcherHooks::NONE;
        hooks.on_insert = Some(std::sync::Arc::new(|rows| {
            if let [.., penultimate, ultimate] = rows {
                assert!(
                    penultimate.row_id <= ultimate.row_id,
                    "Rows coming to batcher out-of-order"
                );
            }
        }));
        let (rec, _mem_storage) = crate::RecordingStreamBuilder::new("rerun_example_test")
            .batcher_hooks(hooks)
            .memory()
            .expect("failed to create memory recording stream");

        for _ in 0..10 {
            rec.log(
                "foo",
                &crate::Points2D::new([(1.0, 2.0), (3.0, 4.0)]).with_radii([1.0]),
            )
            .expect("failed to log Points2D");
        }
    }
}
