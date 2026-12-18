use std::fmt::Write as _;
use std::net::IpAddr;
use std::time::Duration;

use clap::{CommandFactory as _, Subcommand};
use itertools::Itertools as _;
use re_data_source::{AuthErrorHandler, LogDataSource};
use re_error::{try_eprintln, try_println};
use re_log_channel::{DataSourceMessage, LogReceiver, LogReceiverSet, SmartMessagePayload};
#[cfg(feature = "server")]
use re_relay_server::IfPortInUse;
#[cfg(feature = "web_viewer")]
use re_sdk::web_viewer::WebViewerConfig;
use tokio::runtime::Runtime;

#[cfg(feature = "auth")]
use super::auth::AuthCommands;
use crate::CallSource;
#[cfg(feature = "analytics")]
use crate::commands::AnalyticsCommands;
use crate::commands::DownloadCommand;
use crate::commands::DumpPuffinCommand;
#[cfg(feature = "importers")]
use crate::commands::McapCommands;
#[cfg(feature = "native_viewer")]
use crate::commands::McpCommand;
use crate::commands::RrdCommands;
use crate::commands::ServersCommands;

use super::cli_data_source::local_recordings_for_assets;

// ---

const LONG_ABOUT: &str = r#"
The Rerun command-line interface:
* Spawn viewers to visualize Rerun recordings and other supported formats.
* Start a Rerun Relay to share recordings over the network, on native or web.
* Inspect, edit and filter Rerun recordings.
"#;

/// `(name, description)` pairs, shown in `rerun --help` and in the generated CLI manual.
///
/// A description may span several lines; the manual joins them.
const ENVIRONMENT_VARIABLES: &[(&str, &str)] = &[
    (
        "RERUN_CHUNK_MAX_BYTES",
        "Maximum chunk size threshold for the compactor.",
    ),
    (
        "RERUN_CHUNK_MAX_ROWS",
        "Maximum chunk row count threshold for the compactor (sorted chunks).",
    ),
    (
        "RERUN_CHUNK_MAX_ROWS_IF_UNSORTED",
        "Maximum chunk row count threshold for the compactor (unsorted chunks).",
    ),
    (
        "RERUN_SHADER_PATH",
        "The search path for shader/shader-imports. Only available in developer builds.",
    ),
    (
        "RERUN_TRACK_ALLOCATIONS",
        "Track memory allocations to diagnose memory leaks in the viewer.\nWARNING: slows down the viewer by a lot!",
    ),
    (
        "RERUN_MAPBOX_ACCESS_TOKEN",
        "The Mapbox access token to use the Mapbox-provided backgrounds in the map view.",
    ),
    (
        "RUST_LOG",
        "Change the log level of the viewer, e.g. `RUST_LOG=debug`.",
    ),
    (
        "WGPU_BACKEND",
        "Overwrites the graphics backend used, must be one of `vulkan`, `metal`, `dx12`, or `gl`.\nDefault is `dx12` on Windows, `metal` on Mac, and `vulkan` on Linux. What is\nsupported depends on your OS.",
    ),
    (
        "WGPU_POWER_PREF",
        "Overwrites the power setting used for choosing a graphics adapter, must be `high`\nor `low`. (Default is `high`)",
    ),
];

/// `(description, command)` pairs, shown in `rerun --help` and in the generated CLI manual.
const EXAMPLES: &[(&str, &str)] = &[
    (
        "Open a Rerun Viewer that listens for incoming SDK connections",
        "rerun",
    ),
    (
        "Load some files and show them in the Rerun Viewer",
        "rerun recording.rrd mesh.obj image.png https://example.com/recording.rrd",
    ),
    (
        "Open an .rrd file and stream it to a Web Viewer",
        "rerun recording.rrd --web-viewer",
    ),
    (
        "Host a web Viewer, and a Rerun Relay that buffers log messages from the logging SDK and serves them to Viewers",
        "rerun --serve-web",
    ),
    (
        "Host a web Viewer, and a Rerun Relay that serves a recording from a file to any connecting Rerun Viewers",
        "rerun --serve-web recording.rrd",
    ),
    (
        "Host a Rerun Relay without spawning a Viewer",
        "rerun --serve-relay",
    ),
    (
        "Open a Viewer connected to the default Rerun Relay, while hosting its Viewer server on a free port",
        "rerun --connect",
    ),
    (
        "Connect to a Rerun Relay",
        "rerun rerun+http://localhost:9877/relay",
    ),
    (
        "Listen for incoming gRPC connections from the logging SDK and stream the results to disk",
        "rerun --save new_recording.rrd",
    ),
];

fn environment_variables_and_examples() -> String {
    const NAME_WIDTH: usize = 25;
    let indent = " ".repeat(4 + NAME_WIDTH + 1);

    let mut out = String::from("\nEnvironment variables:\n");
    for (name, description) in ENVIRONMENT_VARIABLES {
        let description = description.lines().join(&format!("\n{indent}"));
        if name.len() <= NAME_WIDTH {
            writeln!(out, "    {name:<NAME_WIDTH$} {description}").ok();
        } else {
            writeln!(out, "    {name}\n{indent}{description}").ok();
        }
    }

    out += "\n\nExamples:\n";
    for (description, command) in EXAMPLES {
        write!(out, "    {description}:\n        {command}\n\n").ok();
    }
    out
}

const DEFAULT_VIEWER_SERVER_PORT: u16 = 9876;

/// Diagnostic for callers still using the retired MCP subcommand.
#[cfg(feature = "native_viewer")]
const VIEWER_MCP_MIGRATION: &str = "`rerun viewer-mcp` has moved to `rerun mcp`";

/// Port argument that accepts either a port number or `auto`.
///
/// `auto` will use the default port, but find a free one if it's already in use.
#[derive(Debug, Clone)]
enum PortArg {
    Port(u16),
    Auto,
}

impl PortArg {
    fn port(&self) -> u16 {
        match self {
            Self::Port(port) => *port,
            Self::Auto => DEFAULT_VIEWER_SERVER_PORT,
        }
    }

    fn is_auto(&self) -> bool {
        matches!(self, Self::Auto)
    }
}

impl std::fmt::Display for PortArg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Port(port) => write!(f, "{port}"),
            Self::Auto => write!(f, "auto"),
        }
    }
}

/// Error returned when parsing a [`PortArg`] from a string.
#[derive(Debug, thiserror::Error)]
#[error("invalid port: {0}")]
struct InvalidPortArgError(#[source] std::num::ParseIntError);

impl std::str::FromStr for PortArg {
    type Err = InvalidPortArgError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.eq_ignore_ascii_case("auto") {
            Ok(Self::Auto)
        } else {
            s.parse::<u16>()
                .map(Self::Port)
                .map_err(InvalidPortArgError)
        }
    }
}

#[derive(Debug, clap::Parser)]
#[clap(
    long_about = LONG_ABOUT,
    // Place most of the help last, as that is most visible in the terminal.
    after_long_help = environment_variables_and_examples()
)]
struct Args {
    // Note: arguments are sorted lexicographically for nicer `--help` message.
    //
    // We also use `long_help` on some arguments for more compact formatting.
    //
    #[command(subcommand)]
    command: Option<Command>,

    /// A path to a `.rrd` file to register as an asset of every dataset containing a specified local recording.
    ///
    /// Assets hold static data, such as a mesh or a robot model, that is shared by every recording
    /// in the dataset. Can be specified multiple times. Every asset applies to all local `.rrd`
    /// recordings on the command line, regardless of argument order, so
    /// `rerun --asset mesh.rrd robot.rrd other.rrd --asset urdf.rrd` registers both assets with
    /// the datasets of both recordings.
    ///
    /// See <https://rerun.com/docs/manage/catalog-object-model#assets>
    ///
    /// The files are then loaded through the Viewer catalog, which turns on the
    /// "Load files via Viewer catalog" setting if it is off.
    #[clap(long = "asset", value_name = "PATH")]
    assets: Vec<std::path::PathBuf>,

    /// What bind address IP to use.
    ///
    /// The default is `127.0.0.1` and only accepts connections from this machine.
    /// `0.0.0.0` will listen on all IPv4 interfaces, and `::` on all interfaces, IPv6 and IPv4.
    #[clap(long, default_value = "127.0.0.1")]
    bind: IpAddr,

    #[clap(
        long,
        long_help = r"An upper limit on how much memory the Rerun Viewer should use.
When this limit is reached, Rerun will drop the oldest data.
Example: `16GiB` or `50%` (of system total).
You can also set this in the settings panel."
    )]
    memory_limit: Option<String>,

    #[clap(
        long,
        default_value = "1GiB",
        long_help = r"An upper limit on how much memory the Rerun Relay should use, e.g. with `--serve-relay` or `--serve-web`.
The server buffers log messages for the benefit of late-arriving viewers.
When this limit is reached, Rerun will drop the oldest data.
Example: `16GiB` or `50%` (of system total)."
    )]
    server_memory_limit: String,

    /// If true, play back the most recent data first when new clients connect.
    #[clap(long)]
    newest_first: bool,

    /// Additional origin patterns allowed to make CORS requests to the gRPC server.
    ///
    /// Use this when hosting a custom viewer on a different domain.
    /// Patterns are matched against the full Origin header (e.g. `https://example.com:8080`),
    /// using glob-style matching where `*` matches any sequence of characters.
    /// Can be specified multiple times.
    ///
    /// Examples:
    ///   `--cors-allow-origin "https://*.example.com"`
    ///   `--cors-allow-origin "https://example.com:8080"`
    ///   `--cors-allow-origin "https://example.com:*"`
    #[clap(long)]
    cors_allow_origin: Vec<String>,

    #[clap(
        long,
        default_value_t = true,
        long_help = r"Whether the Rerun Viewer should persist the state of the viewer to disk.
When persisted, the state will be stored at the following locations:
- Linux: `/home/UserName/.local/share/rerun`
- macOS: `/Users/UserName/Library/Application Support/rerun`
- Windows: `C:\Users\UserName\AppData\Roaming\rerun`"
    )]
    persist_state: bool,

    /// What port the local Viewer server listens on.
    ///
    /// The default port is 9876 when not using `--connect`.
    /// Use `auto` to always start a new viewer with a free port if the default is taken.
    #[clap(long)]
    port: Option<PortArg>,

    /// Alias for `--port auto`. Always start a new viewer.
    ///
    /// If the port is already in use, a free port will be picked automatically.
    #[clap(long, conflicts_with = "port")]
    new: bool,

    /// Start with the puffin profiler running.
    #[clap(long)]
    profile: bool,

    /// Stream incoming log events to an .rrd file at the given path.
    #[clap(long)]
    save: Option<String>,

    /// Take a screenshot of the app and quit.
    /// We use this to generate screenshots of our examples.
    /// Useful together with `--window-size`.
    #[clap(long)]
    screenshot_to: Option<std::path::PathBuf>,

    /// This will host a web-viewer over HTTP, and a gRPC server,
    /// unless one or more URIs are provided that can be viewed directly in the web viewer.
    ///
    /// If started, the web server will act as a Rerun Relay, listening for incoming connections from
    /// logging SDKs, and forwarding it to Rerun viewers.
    //
    // TODO(andreas): The Rust/Python APIs deprecated `serve_web` and instead encourage separate usage of `rec.serve_relay()` + `rerun::serve_web_viewer()` instead.
    // It's worth considering doing the same here.
    #[clap(long)]
    serve_web: bool,

    /// Host a Rerun Relay, without a Viewer.
    ///
    /// The Rerun Relay listens for incoming connections from logging SDKs,
    /// and forwards their data to Rerun Viewers.
    #[clap(long)]
    serve_relay: bool,

    // TODO(RR-6696): remove the deprecated `--serve-grpc`.
    /// The deprecated old name of `--serve-relay`.
    #[clap(long, hide = true)]
    serve_grpc: bool,

    /// Connect the Viewer to an existing Rerun Relay.
    ///
    /// The native Viewer still starts its local Viewer server on a free port by default.
    /// Use `--port` to select its port.
    ///
    /// Optionally accepts a URL or port for the upstream Rerun Relay.
    ///
    /// A port expands to `rerun+http://127.0.0.1:<PORT>/relay`.
    /// A URL's scheme must be one of `rerun://`, `rerun+http://`, or `rerun+https://`,
    /// and its pathname must be `/relay` (`/proxy` is also accepted).
    ///
    /// The default is `rerun+http://127.0.0.1:9876/relay`.
    #[clap(long, value_name = "url/port")]
    #[expect(clippy::option_option)] // Tri-state: none, --connect, --connect <url/port>.
    connect: Option<Option<String>>,

    /// This is a hint that we expect a recording to stream in very soon.
    ///
    /// This is set by the `spawn()` method in our logging SDK.
    ///
    /// The viewer will respond by fading in the welcome screen,
    /// instead of showing it directly.
    /// This ensures that it won't blink for a few frames before switching to the recording.
    #[clap(long)]
    expect_data_soon: bool,

    /// The number of compute threads to use.
    ///
    /// If zero, the same number of threads as the number of cores will be used.
    /// If negative, will use that much fewer threads than cores.
    ///
    /// Rerun will still use some additional threads for I/O.
    #[clap(
        long,
        short = 'j',
        default_value = "-2", // save some CPU for the main thread and the rest of the users system
    )]
    threads: i32,

    #[clap(long_help = r"Any combination of:
- A gRPC url to a Rerun server
- A path to a Rerun .rrd recording
- A path to a Rerun .rbl blueprint
- An HTTP(S) URL to an .rrd or .rbl file to load
- A path to an image or mesh, or any other file that Rerun can load (see https://rerun.com/docs/convert/open-any-file#importers)

If no arguments are given, a server will be hosted which a Rerun SDK can connect to.")]
    url_or_paths: Vec<String>,

    /// Print version and quit.
    #[clap(long)]
    version: bool,

    /// Start the viewer in the browser (instead of locally).
    ///
    /// Requires Rerun to have been compiled with the `web_viewer` feature.
    ///
    /// This implies `--serve-web`.
    #[clap(long)]
    web_viewer: bool,

    /// What port do we listen to for hosting the web viewer over HTTP.
    /// A port of 0 will pick a random port.
    // Default is `re_web_viewer_server::DEFAULT_WEB_VIEWER_SERVER_PORT`, can't use symbollically if `web_viewer` feature is disabled
    #[clap(long, default_value_t = 9090)]
    web_viewer_port: u16,

    /// Hide the normal Rerun welcome screen.
    #[clap(long)]
    hide_welcome_screen: bool,

    /// Detach the native Rerun Viewer process from the invoking process.
    ///
    /// Ignored for any command that doesn't spawn a viewer.
    #[clap(long)]
    detach_process: bool,

    /// Marks the relaunched child of a detached Rerun Viewer.
    #[clap(long, hide = true)]
    detached_process_child: bool,

    /// Run the viewer in headless mode (no OS window).
    ///
    /// The viewer is driven by an offscreen `egui_kittest` harness, while the
    /// gRPC server keeps running so SDK clients can still log data and request
    /// screenshots via `save_screenshot`.
    #[clap(long)]
    headless: bool,

    /// Run the viewer in the context of an integration test.
    ///
    /// This isolates the viewer from the developer's environment so tests are reproducible:
    /// it does not read or write persisted viewer state (blueprints, panel layout, recent
    /// servers), does not use stored redap credentials, and does not record analytics.
    ///
    /// Intended to be used together with `--headless` when driving the viewer over
    /// `egui_inspection` from an integration test.
    ///
    /// Hidden from `--help` and the generated CLI manual: it's a testing-only flag, not part of
    /// the public interface.
    #[clap(long, hide = true)]
    integration_test: bool,

    /// Set the screen resolution (in logical points), e.g. "1920x1080".
    /// Useful together with `--screenshot-to`.
    #[clap(long)]
    window_size: Option<String>,

    /// Override the default graphics backend and for a specific one instead.
    ///
    /// When using `--web-viewer` this should be one of: `webgpu`, `webgl`.
    ///
    /// When starting a native viewer instead this should be one of:
    ///
    /// * `dx12` (Windows only, the default on Windows)
    ///
    /// * `vulkan` (Linux & Windows only, the default on Linux)
    ///
    /// * `gl` (Linux & Windows only)
    ///
    /// * `metal` (macOS only)
    //
    // GL could be enabled on MacOS via `angle` but given prior issues with ANGLE this seems to be a bad idea!
    #[clap(long)]
    renderer: Option<String>,

    /// Overwrites hardware acceleration option for video decoding.
    ///
    /// By default uses the last provided setting, which is `auto` if never configured.
    ///
    /// Depending on the decoder backend, these settings are merely hints and may be ignored.
    /// However, they can be useful in some situations to work around issues.
    ///
    /// Possible values:
    ///
    /// * `auto`
    ///   May use hardware acceleration if available and compatible with the codec.
    ///
    /// * `prefer_software`
    ///   Should use a software decoder even if hardware acceleration is available.
    ///   If no software decoder is present, this may cause decoding to fail.
    ///
    /// * `prefer_hardware`
    ///   Should use a hardware decoder.
    ///   If no hardware decoder is present, this may cause decoding to fail.
    #[clap(long, verbatim_doc_comment)]
    video_decoder: Option<String>,

    // ----------------------------------------------------------------------------
    // Debug-options:
    /// Ingest data and then quit once the goodbye message has been received.
    ///
    /// Used for testing together with `RERUN_PANIC_ON_WARN=1`.
    ///
    /// Fails if no messages are received, or if no messages are received within a dozen or so seconds.
    #[clap(long)]
    test_receive: bool,
}

impl Args {
    fn generate_markdown_manual() -> String {
        let mut out = String::new();

        fn generate_arg_doc(arg: &clap::Arg) -> String {
            let mut names = Vec::new();
            if let Some(short) = arg.get_short() {
                names.push(format!("-{short}"));
            }
            if let Some(long) = arg.get_long() {
                names.push(format!("--{long}"));
            }

            let values = arg.get_value_names().map_or_else(String::new, |values| {
                values
                    .iter()
                    .map(|v| format!("<{v}>"))
                    .collect_vec()
                    .join(", ")
            });

            let help = if let Some(help) = arg.get_long_help() {
                Some(
                    help.to_string()
                        .lines()
                        .map(|line| format!("> {line}").trim().to_owned())
                        .collect_vec()
                        .join("\n"),
                )
            } else {
                arg.get_help().map(|help| {
                    if help.to_string().ends_with('?') {
                        format!("> {help}")
                    } else {
                        format!("> {help}.")
                    }
                    .trim()
                    .to_owned()
                })
            };

            let rendered = if names.is_empty() {
                format!("* `{values}`")
            } else {
                format!("* `{} {values}`", names.join(", "))
            }
            .trim()
            .to_owned();

            let rendered = if let Some(help) = help {
                format!("{rendered}\n{help}")
            } else {
                rendered
            }
            .trim()
            .to_owned();

            // Flags like `bool` switches report `true`/`false` as possible values,
            // but they take no value on the command line.
            let possible_values = if arg.get_action().takes_values() {
                arg.get_possible_values()
                    .into_iter()
                    .filter(|pv| !pv.is_hide_set())
                    .collect_vec()
            } else {
                Vec::new()
            };
            let rendered = if possible_values.is_empty() {
                rendered
            } else {
                let possible_values = possible_values
                    .iter()
                    .map(|pv| {
                        if let Some(help) = pv.get_help() {
                            format!("> * `{}`: {help}", pv.get_name())
                        } else {
                            format!("> * `{}`", pv.get_name())
                        }
                    })
                    .collect_vec()
                    .join("\n");
                format!("{rendered}\n>\n> Possible values:\n>\n{possible_values}")
            };

            let defaults = arg.get_default_values();
            if defaults.is_empty() {
                rendered
            } else {
                let defaults = defaults
                    .iter()
                    .map(|v| format!("`{}`", v.to_string_lossy().trim()))
                    .collect_vec()
                    .join(", ");
                format!("{rendered}\n>\n> [Default: {defaults}]")
                    .trim()
                    .to_owned()
            }
        }

        fn generate_markdown_manual(
            full_name: Vec<String>,
            out: &mut String,
            cmd: &mut clap::Command,
        ) {
            let name = cmd.get_name();

            if name == "help" {
                return;
            }

            let any_subcommands = cmd
                .get_subcommands()
                .any(|cmd| cmd.get_name() != "help" && !cmd.is_hide_set());
            let any_positional_args = cmd.get_arguments().any(|arg| arg.is_positional());
            let any_floating_args = cmd.get_arguments().any(|arg| {
                !arg.is_positional() && !arg.is_hide_set() && arg.get_long() != Some("help")
            });

            let full_name =
                std::iter::chain(full_name, std::iter::once(name.to_owned())).collect_vec();

            if !any_positional_args && !any_floating_args && !any_subcommands {
                return;
            }

            // E.g. "## rerun analytics"
            let header = format!("{} {}", "##", full_name.join(" "))
                .trim()
                .to_owned();

            // E.g. "**Usage**: `rerun [OPTIONS] [URL_OR_PATHS]… [COMMAND]`"
            let usage = {
                let usage = cmd.render_usage().to_string();
                let (_, usage) = usage.split_at(7);
                let full_name = {
                    let mut full_name = full_name.clone();
                    _ = full_name.pop();
                    full_name
                };

                let mut rendered = String::new();
                if let Some(about) = cmd.get_long_about() {
                    write!(rendered, "{about}\n\n").ok();
                } else if let Some(about) = cmd.get_about() {
                    write!(rendered, "{about}.\n\n").ok();
                }
                rendered += format!("**Usage**: `{} {usage}`", full_name.join(" ")).trim();

                rendered
            };

            // E.g.:
            // """
            // **Commands**
            //
            // * `analytics`: Configure the behavior of our analytics
            // * `rrd`: Manipulate the contents of .rrd and .rbl files
            // * `reset`: Reset the memory of the Rerun Viewer
            // """
            let commands = any_subcommands.then(|| {
                let commands = cmd
                    .get_subcommands_mut()
                    .filter(|cmd| cmd.get_name() != "help" && !cmd.is_hide_set())
                    .map(|cmd| {
                        let name = cmd.get_name().to_owned();
                        let help = cmd.render_help().to_string();
                        let help = help.split_once('\n').map_or("", |(help, _)| help).trim();
                        // E.g. "`analytics`:  Configure the behavior of our analytics"
                        format!("* `{name}`: {help}.")
                    })
                    .collect_vec()
                    .join("\n");

                format!("**Commands**\n\n{commands}")
            });

            // E.g.:
            // """
            // **Arguments**
            //
            // `[URL_OR_PATHS]…`
            // > Any combination of:
            // > - A gRPC url to a Rerun server
            // > - A path to a Rerun .rrd recording
            // > - A path to a Rerun .rbl blueprint
            // > - An HTTP(S) URL to an .rrd or .rbl file to load
            // > - A path to an image or mesh, or any other file that Rerun can load (see https://rerun.com/docs/convert/open-any-file#importers)
            // >
            // > If no arguments are given, a server will be hosted which a Rerun SDK can connect to.
            // """
            let positionals = any_positional_args.then(|| {
                let arguments = cmd
                    .get_arguments()
                    .filter(|arg| arg.is_positional())
                    .map(generate_arg_doc)
                    .collect_vec()
                    .join("\n\n");

                format!("**Arguments**\n\n{arguments}")
            });

            // E.g.:
            // """
            // **Options**
            //
            // `--bind <BIND>`
            // > What bind address IP to use.
            // >
            // > [default: ::]
            // """
            let floatings = any_floating_args.then(|| {
                let options = cmd
                    .get_arguments()
                    .filter(|arg| {
                        !arg.is_positional() && !arg.is_hide_set() && arg.get_long() != Some("help")
                    })
                    .map(generate_arg_doc)
                    .collect_vec()
                    .join("\n\n");

                format!("**Options**\n\n{options}")
            });

            let is_root = full_name.len() == 1;

            let environment_variables = is_root.then(|| {
                let variables = ENVIRONMENT_VARIABLES
                    .iter()
                    .map(|(name, description)| {
                        format!("* `{name}`: {}", description.lines().join(" "))
                    })
                    .join("\n");
                format!("**Environment variables**\n\n{variables}")
            });

            let examples = is_root.then(|| {
                let examples = EXAMPLES
                    .iter()
                    .map(|(description, command)| format!("# {description}\n{command}"))
                    .join("\n\n");
                format!("**Examples**\n\n```sh\n{examples}\n```")
            });

            *out += &[
                Some(header),
                Some(usage),
                commands,
                positionals,
                floatings,
                environment_variables,
                examples,
            ]
            .into_iter()
            .flatten()
            .collect_vec()
            .join("\n\n");

            *out += "\n\n";

            for cmd in cmd.get_subcommands_mut() {
                if cmd.is_hide_set() {
                    continue;
                }
                generate_markdown_manual(full_name.clone(), out, cmd);
            }
        }

        generate_markdown_manual(Vec::new(), &mut out, &mut Self::command());

        out.trim().replace("...", "…") // NOLINT
    }
}

// Commands sorted alphabetically:
#[derive(Debug, Clone, Subcommand)]
enum Command {
    /// Configure the behavior of our analytics.
    #[cfg(feature = "analytics")]
    #[command(subcommand)]
    Analytics(AnalyticsCommands),

    /// Log in to Rerun DB and manage access tokens.
    #[cfg(feature = "auth")]
    #[command(subcommand)]
    Auth(AuthCommands),

    /// Download recordings and save them as .rrd files.
    ///
    /// Supports downloading from Rerun DB as well as any other supported URI.
    Download(DownloadCommand),

    /// Dump a puffin profiler recording (`.puffin` file) as JSON.
    ///
    /// The output can be large; redirect it to a file and query it with e.g. `jq`.
    #[command(name = "dump-puffin")]
    DumpPuffin(DumpPuffinCommand),

    /// Generates the Rerun CLI manual (markdown).
    ///
    /// Example: `rerun man > docs/content/reference/cli.md`
    #[command(name = "man")]
    Manual,

    #[cfg(feature = "importers")]
    #[command(subcommand)]
    Mcap(McapCommands),

    /// Run an MCP server that lets an agent drive a running Rerun Viewer and read a catalog.
    ///
    /// Register it with your agent using `claude mcp add rerun -- rerun mcp` or
    /// `codex mcp add rerun -- rerun mcp`, or add an `mcp.json` entry with
    /// `"command": "rerun"` and `"args": ["mcp"]`.
    ///
    /// See <https://rerun.com/docs/agents/mcp> for details.
    #[cfg(feature = "native_viewer")]
    #[command(name = "mcp")]
    Mcp(McpCommand),

    /// Reset the memory of the Rerun Viewer.
    ///
    /// Only run this if you're having trouble with the Viewer,
    /// e.g. if it is crashing on startup.
    ///
    /// Rerun will forget all blueprints, as well as the native window's size, position and scale factor.
    #[cfg(feature = "native_viewer")]
    Reset,

    #[command(subcommand)]
    Rrd(RrdCommands),

    /// Rerun DB Local
    #[cfg(feature = "db_local")]
    #[command(name = "server")]
    Server(re_db_local::Args),

    /// Manage the Rerun DB servers that the Viewer, the CLI, and `rerun mcp` remember.
    #[command(subcommand)]
    Servers(ServersCommands),

    /// Catch stale MCP launch commands that would otherwise be parsed as data sources.
    #[cfg(feature = "native_viewer")]
    #[command(about = VIEWER_MCP_MIGRATION, hide = true)]
    ViewerMcp {
        #[arg(hide = true, trailing_var_arg = true, allow_hyphen_values = true)]
        _args: Vec<std::ffi::OsString>,
    },
}

/// Run the Rerun application and return an exit code.
///
/// This is used by the `rerun` binary and the Rerun Python SDK via `python -m rerun [args…]`.
///
/// This installs crash panic and signal handlers that sends analytics on panics and signals.
/// These crash reports includes a stacktrace. We make sure the file paths in the stacktrace
/// don't include and sensitive parts of the path (like user names), but the function names
/// are all included, which means you should ONLY call `run` from a function with
/// a non-sensitive name.
///
/// In the future we plan to support installing user plugins (that act like callbacks),
/// and when we do we must make sure to give users an easy way to opt-out of the
/// crash callstacks, as those could include the file and function names of user code.
//
// It would be nice to use [`std::process::ExitCode`] here but
// then there's no good way to get back at the exit code from python
pub fn run<I, T>(
    main_thread_token: crate::MainThreadToken,
    build_info: re_build_info::BuildInfo,
    call_source: CallSource,
    args: I,
) -> anyhow::Result<u8>
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    match run_inner(main_thread_token, build_info, call_source, args) {
        // Clean success when the reader of stdout exits, e.g. `rerun rrd print | head`
        Err(err) if re_error::is_output_closed_error(err.as_ref()) => Ok(0),

        res => res,
    }
}

fn run_inner<I, T>(
    main_thread_token: crate::MainThreadToken,
    build_info: re_build_info::BuildInfo,
    call_source: CallSource,
    args: I,
) -> anyhow::Result<u8>
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    re_tls::install_default_crypto_provider();

    if cfg!(feature = "analytics") {
        re_analytics::enable_in_this_process();
    }

    #[cfg(feature = "native_viewer")]
    re_memory::accounting_allocator::turn_on_tracking_if_env_var(
        re_viewer::env_vars::RERUN_TRACK_ALLOCATIONS,
    );

    #[cfg(not(target_arch = "wasm32"))]
    if cfg!(feature = "perf_telemetry") && re_log::env_var_is_truthy("TELEMETRY_ENABLED") {
        try_eprintln!("Disabling crash handler because of perf_telemetry/TELEMETRY_ENABLED")?; // Ask Clement why
    } else {
        re_crash_handler::install_crash_handlers(build_info.clone());
    }

    // There is always value in setting this, even if `re_perf_telemetry` is disabled. For example,
    // the Rerun versioning headers will automatically pick it up.
    //
    // Safety: anything touching the env is unsafe, tis what it is.
    #[expect(unsafe_code)]
    unsafe {
        std::env::set_var("OTEL_SERVICE_NAME", "rerun");
    }

    let raw_args = args.into_iter().map(Into::into).collect::<Vec<_>>();

    use clap::Parser as _;
    let mut args = Args::parse_from(raw_args.iter());
    let asset_recordings = local_recordings_for_assets(&args.url_or_paths, &args.assets)?;

    #[cfg(feature = "native_viewer")]
    if should_relaunch_detached(&args) {
        relaunch_detached(&raw_args)?;
        return Ok(0);
    }

    #[cfg(feature = "analytics")]
    if !args.integration_test {
        record_cli_command_analytics(&args, build_info.clone());
    }

    initialize_thread_pool(args.threads);

    if args.web_viewer {
        args.serve_web = true;
    }

    if args.serve_grpc {
        re_log::warn!("`--serve-grpc` is deprecated. Use `--serve-relay` instead.");
        args.serve_relay = true;
    }

    if args.version {
        try_println!("{build_info}")?;
        #[cfg(feature = "video")]
        try_println!(
            "Video features: {}",
            re_video::enabled_features().iter().join(" ")
        )?;
        // relint: allow(non_additive_feature): prints disabled-feature status message
        #[cfg(not(feature = "video"))]
        try_println!("Video features: (video support disabled in this build)")?;
        return Ok(0);
    }

    #[cfg(feature = "native_viewer")]
    let profiler = run_profiler(&args);

    // We don't want the runtime to run on the main thread, as we need that one for our UI.
    // So we can't call `block_on` anywhere in the entrypoint - we must call `tokio::spawn`
    // and synchronize the result using some other means instead.
    let tokio_runtime = initialize_tokio_runtime(args.threads)?;
    let _tokio_guard = tokio_runtime.enter();

    let res = if let Some(command) = args.command {
        match command {
            #[cfg(feature = "auth")]
            Command::Auth(cmd) => cmd.run(tokio_runtime.handle()).map_err(Into::into),

            #[cfg(feature = "analytics")]
            Command::Analytics(analytics) => analytics.run(&build_info).map_err(Into::into),

            Command::Download(cmd) => cmd.run(tokio_runtime.handle()),

            Command::DumpPuffin(cmd) => cmd.run(),

            Command::Manual => {
                let man = Args::generate_markdown_manual();
                let web_header = unindent::unindent(
                    "\
                    ---
                    title: ⌨️ CLI manual
                    order: 1150
                    description: Every command, flag, and option of the rerun command-line interface
                    ---

                    <!-- DO NOT EDIT! This file was auto-generated by `pixi run man`. -->\
                    ",
                );
                try_println!("{web_header}\n\n{man}")?;
                Ok(())
            }

            #[cfg(feature = "importers")]
            Command::Mcap(mcap) => mcap.run(),

            #[cfg(feature = "native_viewer")]
            Command::Mcp(mcp) => mcp.run(&tokio_runtime),

            #[cfg(feature = "native_viewer")]
            Command::Reset => re_viewer::reset_viewer_persistence(),

            Command::Rrd(rrd) => rrd.run(),

            #[cfg(feature = "db_local")]
            Command::Server(server) => tokio_runtime.block_on(server.run_async(build_info)),

            Command::Servers(servers) => servers.run(),

            #[cfg(feature = "native_viewer")]
            Command::ViewerMcp { .. } => anyhow::bail!(VIEWER_MCP_MIGRATION),
        }
    } else {
        #[cfg(all(not(target_arch = "wasm32"), feature = "perf_telemetry"))]
        let mut _telemetry = {
            // NOTE: We're just parsing the environment, hence the `vec![]` for CLI flags.
            use re_perf_telemetry::external::clap::Parser as _;
            let args = re_perf_telemetry::TelemetryArgs::parse_from::<_, String>(vec![]);

            // Remember: telemetry must be init in a Tokio context.
            tokio_runtime.block_on(async {
                re_perf_telemetry::Telemetry::init(
                    args,
                    re_perf_telemetry::TelemetryDropBehavior::Shutdown,
                )
                // Perf telemetry is a developer tool, it's not compiled into final user builds.
                .expect("could not start perf telemetry")
            })

            // TODO(tokio-rs/tracing#3239): The viewer will crash on exit because of what appears
            // to be a design flaw in `tracing-subscriber`'s shutdown implementation, specifically
            // it assumes that all the relevant thread-local state will be dropped in the proper
            // order, when really it won't and there's no way to guarantee that.
            // See <https://github.com/tokio-rs/tracing/issues/3239>.
            //
            // What happens in practice will depend on what you and all your dependencies are
            // doing. This problem has been seen before specifically for egui apps [1], but really
            // it has nothing to do with egui per se.
            // [1]: <https://github.com/smol-rs/polling/issues/231>
            //
            // Since this is a very niche feature only meant to be used for deep performance work,
            // I think this is fine for now (and I don't think there's anything we can do from
            // userspace anyhow, this is a pure `tracing` issue, unrelated to `re_perf_telemetry`).
        };

        run_impl(
            main_thread_token,
            build_info,
            call_source,
            args,
            asset_recordings,
            tokio_runtime.handle(),
            #[cfg(feature = "native_viewer")]
            profiler,
        )
    };

    match res {
        // Clean success
        Ok(()) => Ok(0),

        // Clean failure -- known error AddrInUse
        Err(err)
            if err
                .downcast_ref::<std::io::Error>()
                .is_some_and(|io_err| io_err.kind() == std::io::ErrorKind::AddrInUse) =>
        {
            re_log::warn!("{err:#}");
            Ok(1)
        }

        // Unclean failure -- re-raise exception
        Err(err) => Err(err),
    }
}

#[cfg(feature = "native_viewer")]
fn should_relaunch_detached(args: &Args) -> bool {
    // Destructure to ensure we consider all fields when adding new ones.
    let Args {
        detach_process,
        detached_process_child,
        command,
        serve_relay,
        serve_grpc,
        serve_web,
        web_viewer,
        save,
        test_receive,
        version,

        assets: _,
        headless: _,
        integration_test: _,
        bind: _,
        memory_limit: _,
        server_memory_limit: _,
        newest_first: _,
        cors_allow_origin: _,
        persist_state: _,
        port: _,
        new: _,
        profile: _,
        screenshot_to: _,
        connect: _,
        expect_data_soon: _,
        threads: _,
        url_or_paths: _,
        web_viewer_port: _,
        hide_welcome_screen: _,
        window_size: _,
        renderer: _,
        video_decoder: _,
    } = args;

    *detach_process
        && !detached_process_child
        && command.is_none()
        && !serve_relay
        && !serve_grpc
        && !serve_web
        && !web_viewer
        && save.is_none()
        && !test_receive
        && !version
}

#[cfg(feature = "native_viewer")]
fn detached_child_args(raw_args: &[std::ffi::OsString]) -> Vec<&std::ffi::OsStr> {
    let mut child_args = raw_args
        .iter()
        .skip(1)
        .map(std::ffi::OsString::as_os_str)
        .collect::<Vec<_>>();
    let insertion_index = child_args
        .iter()
        .position(|arg| *arg == std::ffi::OsStr::new("--"))
        .unwrap_or(child_args.len());
    child_args.insert(
        insertion_index,
        std::ffi::OsStr::new("--detached-process-child"),
    );
    child_args
}

#[cfg(feature = "native_viewer")]
fn relaunch_detached(raw_args: &[std::ffi::OsString]) -> anyhow::Result<()> {
    let executable = std::env::current_exe()
        .map_err(|err| anyhow::anyhow!("failed to locate the Rerun executable: {err}"))?;
    let mut command = std::process::Command::new(executable);
    command
        .args(detached_child_args(raw_args))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());

    #[cfg(target_family = "unix")]
    {
        use std::os::unix::process::CommandExt as _;

        // SAFETY: This runs in the forked child before exec and only calls the
        // async-signal-safe `setsid`.
        #[expect(unsafe_code)]
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    Err(std::io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt as _;

        const DETACHED_PROCESS: u32 = 0x0000_0008;
        command.creation_flags(DETACHED_PROCESS);
    }

    command
        .spawn()
        .map_err(|err| anyhow::anyhow!("failed to launch the detached Rerun Viewer: {err}"))?;
    Ok(())
}

fn run_impl(
    _main_thread_token: crate::MainThreadToken,
    _build_info: re_build_info::BuildInfo,
    _call_source: CallSource,
    args: Args,
    _asset_recordings: Vec<std::path::PathBuf>,
    tokio_runtime_handle: &tokio::runtime::Handle,
    #[cfg(feature = "native_viewer")] profiler: re_tracing::Profiler,
) -> anyhow::Result<()> {
    if !args.assets.is_empty() {
        anyhow::ensure!(
            !args.serve_relay
                && !args.serve_web
                && args.save.is_none()
                && !args.test_receive
                && args.connect.is_none(),
            "`--asset` only works when this command starts the Rerun Viewer itself"
        );
    }

    //TODO(#10068): populate token passed with `--token`
    let connection_registry = if args.integration_test {
        re_redap_client::ConnectionRegistry::new_without_stored_credentials()
    } else {
        re_redap_client::ConnectionRegistry::new_with_stored_credentials()
    };
    let async_runtime = re_async::AsyncRuntimeHandle::new_native(tokio_runtime_handle.clone());

    let wants_new = args.new || args.port.as_ref().is_some_and(PortArg::is_auto);
    let port = args
        .port
        .as_ref()
        .map_or(DEFAULT_VIEWER_SERVER_PORT, PortArg::port);

    let server_addr = if args.connect.is_some() && args.port.is_none() {
        std::net::SocketAddr::new(args.bind, 0)
    } else if wants_new
        && is_another_server_already_running(std::net::SocketAddr::new(args.bind, port))
    {
        re_log::info!("Default port {port} is already in use, using a free port instead.");
        std::net::SocketAddr::new(args.bind, 0)
    } else {
        std::net::SocketAddr::new(args.bind, port)
    };

    #[cfg(feature = "server")]
    let server_options = re_sdk::ServerOptions {
        playback_behavior: re_sdk::PlaybackBehavior::from_newest_first(args.newest_first),

        memory_limit: {
            re_log::debug!("Parsing --server-memory-limit (for the Rerun Relay)");
            let limit = args.server_memory_limit.as_str();
            re_log::debug!("Server memory limit: {limit}");
            re_memory::MemoryLimit::parse(limit)
                .map_err(|err| anyhow::format_err!("Bad --server-memory-limit: {err}"))?
        },

        cors_allowed_origins: args.cors_allow_origin.clone(),
    };

    // All URLs that we want to process.
    #[allow(clippy::allow_attributes, unused_mut)]
    let mut url_or_paths = args.url_or_paths.clone();

    // Treat `--connect` as another relay URL to process.
    #[cfg(feature = "server")]
    if let Some(connect) = args.connect.clone() {
        let uri = connect_relay_uri(connect)?;
        if args.port.is_some() && uri.origin().port == server_addr.port() {
            re_log::warn!(
                "The Viewer server and upstream Rerun Relay are both configured to use port {}.",
                server_addr.port()
            );
        }
        url_or_paths.push(uri.to_string());
    }

    // Now what do we do with the data?
    if args.test_receive || args.save.is_some() {
        let receivers = ReceiversFromUrlParams::new(
            url_or_paths,
            &UrlParamProcessingConfig::convert_everything_to_data_sources(),
            &connection_registry,
            &async_runtime,
            None,
        )?;
        save_or_test_receive(
            args.save,
            receivers,
            #[cfg(feature = "server")]
            server_addr,
            #[cfg(feature = "server")]
            server_options,
        )
    } else if args.serve_relay {
        cfg_select! {
            feature = "server" => {
                let receivers = ReceiversFromUrlParams::new(
                    url_or_paths,
                    &UrlParamProcessingConfig::convert_everything_to_data_sources(),
                    &connection_registry,
                    &async_runtime,
                    None,
                )?;
                serve_relay(receivers, tokio_runtime_handle, server_addr, server_options)
            }
            _ => Err(anyhow::anyhow!(
                "rerun-cli must be compiled with the 'server' feature enabled"
            )),
        }
    } else if args.serve_web {
        cfg_select! {
            not(feature = "server") => Err(anyhow::anyhow!( // relint: allow(non_additive_feature): returns error when server feature is disabled
                "Can't host server - rerun was not compiled with the 'server' feature"
            )),
            not(feature = "web_viewer") => Err(anyhow::anyhow!( // relint: allow(non_additive_feature): returns error when web_viewer feature is disabled
                "Can't host web-viewer - rerun was not compiled with the 'web_viewer' feature"
            )),
            _ => {
                // We always host the web-viewer in case the users wants it,
                // but we only open a browser automatically with the `--web-viewer` flag.
                let open_browser = args.web_viewer;

                let receivers = ReceiversFromUrlParams::new(
                    url_or_paths,
                    &UrlParamProcessingConfig::grpc_server_and_web_viewer(),
                    &connection_registry,
                    &async_runtime,
                    None,
                )?;
                let force_wgpu_backend = match args.renderer.as_deref().map(str::parse).transpose()
                {
                    Ok(backend) => backend,
                    Err(err) => {
                        re_log::error!("Ignoring `--renderer`: {err}");
                        None
                    }
                };
                #[cfg(all(feature = "server", feature = "web_viewer"))]
                serve_web(
                    receivers,
                    args.web_viewer_port,
                    force_wgpu_backend,
                    args.video_decoder,
                    server_addr,
                    server_options,
                    open_browser,
                )
            }
        }
    } else if !wants_new && args.connect.is_none() && is_another_server_already_running(server_addr)
    {
        if !args.assets.is_empty() {
            re_log::warn!(
                "`--asset` can't be passed on to an already open Viewer. Use `--port auto` to start a new one."
            );
        }

        let receivers = ReceiversFromUrlParams::new(
            url_or_paths,
            &UrlParamProcessingConfig::convert_everything_to_data_sources(),
            &connection_registry,
            &async_runtime,
            None,
        )?;
        connect_to_existing_server(receivers, server_addr)
    } else {
        cfg_select! {
            feature = "native_viewer" => start_native_viewer(
                &args,
                url_or_paths,
                _asset_recordings,
                _main_thread_token,
                _build_info,
                _call_source,
                async_runtime,
                profiler,
                connection_registry,
                #[cfg(feature = "server")]
                server_addr,
                #[cfg(feature = "server")]
                server_options,
            ),
            _ => Err(anyhow::anyhow!(
                "Can't start viewer - rerun was compiled without the 'native_viewer' feature"
            )),
        }
    }
}

#[cfg(feature = "native_viewer")]
#[allow(clippy::allow_attributes, unused_variables)]
fn start_native_viewer(
    args: &Args,
    url_or_paths: Vec<String>,
    asset_recordings: Vec<std::path::PathBuf>,
    _main_thread_token: re_viewer::MainThreadToken,
    _build_info: re_build_info::BuildInfo,
    call_source: CallSource,
    async_runtime: re_async::AsyncRuntimeHandle,
    profiler: re_tracing::Profiler,
    connection_registry: re_redap_client::ConnectionRegistryHandle,
    #[cfg(feature = "server")] server_addr: std::net::SocketAddr,
    #[cfg(feature = "server")] server_options: re_sdk::ServerOptions,
) -> anyhow::Result<()> {
    use re_viewer::external::{eframe, re_viewer_context};

    use re_ui::{UICommand, UICommandSender as _};
    use re_viewer_context::SystemCommandSender as _;

    use super::cli_data_source::take_asset_load_request;

    let connection_registry = connection_registry
        .with_default_connection_pool_size(re_redap_client::STREAMING_CONNECTION_POOL_SIZE);

    let startup_options = native_startup_options_from_args(args)?;

    let integration_test = args.integration_test;
    let renderer = args
        .renderer
        .as_deref()
        .and_then(re_viewer::external::re_renderer::device_caps::parse_forced_graphics_backend);
    let assets = args.assets.clone();
    let mut recordings = std::collections::HashSet::new();
    for recording in asset_recordings {
        let path = std::path::absolute(&recording).map_err(|err| {
            anyhow::anyhow!(
                "Failed to resolve absolute path: {err}\nFile path: {}",
                recording.display()
            )
        })?;
        recordings.insert(path);
    }
    let memory_limit = args
        .memory_limit
        .as_ref()
        .map(|memory_limit| {
            re_log::debug!("Parsing --memory-limit (for Viewer)");
            re_memory::MemoryLimit::parse(memory_limit)
        })
        .transpose()
        .map_err(|err| anyhow::format_err!("Bad --memory-limit: {err}"))?;

    let (command_tx, command_rx) = re_viewer_context::command_channel();

    let auth_error_handler = re_viewer::AppCore::auth_error_handler(command_tx.clone());

    // Start catching `re_log::info/warn/error` messages
    // so we can show them in the notification panel.
    // In particular: create this before calling `run_native_app`
    // so we catch any warnings produced during startup.
    let text_log_rx = re_viewer::register_text_log_receiver();

    // The in-process catalog connection must use the relay's bound address because `server_addr`
    // may contain port zero.
    #[cfg(feature = "server")]
    let (viewer_server_listener, internal_catalog, connection_registry, connect_hint) = {
        let listener = re_relay_server::ServerListener::bind(server_addr, IfPortInUse::Fail)?;
        let connect_hint = url_or_paths.is_empty().then(|| listener.connect_hint());
        let internal_catalog =
            re_viewer::internal_catalog::build(listener.local_addr(), _build_info.clone());
        let connection_registry = connection_registry.with_internal(
            internal_catalog.connection.clone(),
            internal_catalog.storage_dir().to_owned(),
        );
        (
            listener,
            internal_catalog,
            connection_registry,
            connect_hint,
        )
    };

    #[allow(clippy::allow_attributes, unused_mut)]
    let ReceiversFromUrlParams {
        mut log_receivers,
        urls_to_pass_on_to_viewer,
    } = ReceiversFromUrlParams::new(
        url_or_paths,
        &UrlParamProcessingConfig::native_viewer(),
        &connection_registry,
        &async_runtime,
        Some(auth_error_handler),
    )?;

    #[cfg(feature = "server")]
    let grpc_server_handle = {
        let (log_tx, log_rx) = re_log_channel::log_channel(viewer_server_listener.log_source());

        // The viewer-control service drives this viewer (e.g. for `rerun mcp`),
        // and talks to it over the same channel as the relay.
        let mut loopback_services = re_relay_server::LoopbackServices::default();
        loopback_services
            .add_service(internal_catalog.grpc_service())
            .add_service(re_viewer::ViewerControlHandler::grpc_service(
                log_tx.clone(),
            ))
            .add_http_route("/upload/{grant}", internal_catalog.write_upload_route());

        let handle = re_relay_server::spawn_with_services(
            viewer_server_listener,
            server_options,
            re_relay_server::shutdown::never(),
            loopback_services,
            log_tx,
        );
        log_receivers.push(log_rx);
        handle
    };

    let create_app = move |cc: &eframe::CreationContext<'_>| -> re_viewer::App {
        {
            let tx = command_tx.clone();
            let egui_ctx = cc.egui_ctx.clone();
            async_runtime.spawn_future(async move {
                // We catch ctrl-c commands so we can properly quit.
                // Without this, recent state changes might not be persisted.
                match tokio::signal::ctrl_c().await {
                    Ok(()) => {
                        re_log::info!("Caught Ctrl-C, quitting Rerun Viewer…");
                        tx.send_ui(UICommand::Quit);
                        egui_ctx.request_repaint();
                    }
                    Err(err) => {
                        re_log::error!("Failed to listen for ctrl-c signal: {err}");
                    }
                }
            });
        }
        let app_env = if integration_test {
            re_viewer::AppEnvironment::Test
        } else {
            call_source.app_env()
        };
        let mut app = re_viewer::App::with_commands(
            _main_thread_token,
            _build_info,
            app_env,
            startup_options,
            cc,
            Some(connection_registry.clone()),
            async_runtime,
            text_log_rx,
            (command_tx.clone(), command_rx),
        );

        if let Some(memory_limit) = memory_limit {
            app.app_options_mut().memory_limit = memory_limit;
        }

        if !assets.is_empty() {
            let app_options = app.app_options_mut();
            if !app_options.use_viewer_catalog {
                app_options.use_viewer_catalog = true;
                re_log::warn!(
                    "`--asset` needs the Viewer catalog, so \"Load files via Viewer catalog\" was turned on under Settings → Viewer catalog."
                );
            }
        }

        #[cfg(feature = "server")]
        {
            struct RelayHandleWrapper {
                handle: re_relay_server::MessageRelayHandle,
            }

            impl re_viewer::ExternalMemoryUser for RelayHandleWrapper {
                fn capture(&mut self) -> Option<re_byte_size::NamedMemUsageTree> {
                    self.handle
                        .capture_memory()
                        .map(|tree| re_byte_size::NamedMemUsageTree {
                            name: "GRPC Server".to_owned(),
                            value: tree,
                        })
                }
            }

            app.add_external_memory_user(Box::new(RelayHandleWrapper {
                handle: grpc_server_handle,
            }));

            // Only surface the hint when connecting an SDK is the sole way to get data in.
            if let Some(connect_hint) = connect_hint
                && app.redap_servers().is_empty()
            {
                use re_ui::notifications::{Notification, NotificationLevel};
                command_tx.send_system(re_viewer_context::SystemCommand::ShowNotification(
                    Notification::new(NotificationLevel::Info, connect_hint),
                ));
            }
        }

        app.set_profiler(profiler);
        for rx in log_receivers {
            app.add_log_receiver(rx);
        }
        for url in urls_to_pass_on_to_viewer {
            if let Some(request) = take_asset_load_request(&url, &mut recordings, &assets) {
                command_tx.send_system(request);
            } else {
                app.open_url_or_file(&url);
            }
        }
        if let Ok(url) = std::env::var("EXAMPLES_MANIFEST_URL") {
            match url.parse() {
                Ok(url) => app.set_examples_manifest_url(url),
                Err(err) => re_log::error!(?url, "Invalid `EXAMPLES_MANIFEST_URL`: {err}"),
            }
        }

        app
    };

    if args.headless {
        let window_size = args
            .window_size
            .as_deref()
            .map(parse_size)
            .transpose()?
            .map(|[w, h]| re_viewer::external::egui::Vec2::new(w, h));

        re_viewer::run_headless_app(Box::new(create_app), renderer, window_size)
            .map_err(|err| err.into())
    } else {
        re_viewer::run_native_app(
            _main_thread_token,
            Box::new(move |cc| Ok(Box::new(create_app(cc)))),
            renderer,
        )
        .map_err(|err| err.into())
    }
}

#[cfg(feature = "native_viewer")]
fn native_startup_options_from_args(args: &Args) -> anyhow::Result<re_viewer::StartupOptions> {
    re_tracing::profile_function!();

    let video_decoder_hw_acceleration = args.video_decoder.as_ref().and_then(|s| match s.parse() {
        Err(()) => {
            re_log::warn_once!("Failed to parse --video-decoder value: {s}. Ignoring.");
            None
        }
        Ok(hw_accell) => Some(hw_accell),
    });

    Ok(re_viewer::StartupOptions {
        hide_welcome_screen: args.hide_welcome_screen,
        detach_process: args.detach_process,
        persist_state: args.persist_state && !args.integration_test,
        is_in_notebook: false,
        screenshot_to_path_then_quit: args.screenshot_to.clone(),

        expect_data_soon: if args.expect_data_soon {
            Some(true)
        } else {
            None
        },

        // TODO(emilk): make it easy to set this on eframe instead
        resolution_in_points: if let Some(size) = &args.window_size {
            Some(parse_size(size)?)
        } else {
            None
        },
        video_decoder_hw_acceleration,

        ..Default::default()
    })
}

fn connect_to_existing_server(
    receivers: ReceiversFromUrlParams,
    server_addr: std::net::SocketAddr,
) -> anyhow::Result<()> {
    use re_sdk::sink::LogSink as _;

    let uri: re_uri::RelayUri = format!("rerun+http://{server_addr}/relay").parse()?;
    re_log::info!(%uri, "Another viewer is already running, streaming data to it. Use --port auto to force a new viewer.");
    let sink = re_sdk::sink::GrpcSink::new(uri);
    if !receivers.urls_to_pass_on_to_viewer.is_empty() {
        re_log::warn!(
            "The following URLs can't be passed to already open viewers yet: {:?}",
            receivers.urls_to_pass_on_to_viewer
        );
    }
    for rx in receivers.log_receivers {
        while rx.is_connected() {
            while let Ok(msg) = rx.recv() {
                if let Some(msg) = msg.into_data() {
                    match msg {
                        DataSourceMessage::LogMsg(log_msg) => {
                            sink.send(log_msg);
                        }
                        unsupported => {
                            re_log::error_once!(
                                "Can't pass on {} to the server",
                                unsupported.variant_name()
                            );
                        }
                    }
                }
            }
        }
    }
    sink.flush_blocking(Duration::MAX)?;

    Ok(())
}

#[cfg(all(feature = "server", feature = "web_viewer"))]
fn serve_web(
    receivers: ReceiversFromUrlParams,
    web_viewer_port: u16,
    force_wgpu_backend: Option<re_sdk::web_viewer::WebGraphicsBackend>,
    video_decoder: Option<String>,
    server_addr: std::net::SocketAddr,
    server_options: re_sdk::ServerOptions,
    open_browser: bool,
) -> anyhow::Result<()> {
    let ReceiversFromUrlParams {
        log_receivers,
        mut urls_to_pass_on_to_viewer,
    } = receivers;

    // Don't spawn a server if there's only a bunch of URIs that we want to view directly.
    let spawn_server = !log_receivers.is_empty() || urls_to_pass_on_to_viewer.is_empty();
    if spawn_server {
        // The relay URL must use the bound address because `server_addr` may contain port zero.
        let listener = re_relay_server::ServerListener::bind(server_addr, IfPortInUse::Fail)?;
        let connect_addr = listener.connect_addr();

        if connect_addr.port() == web_viewer_port {
            anyhow::bail!(
                "Trying to spawn a Web Viewer server on {}, but this port is \
                    already used by the server we're connecting to. Please specify a different port.",
                connect_addr.port()
            );
        }

        // Spawn a server which the Web Viewer can connect to.
        // All `rxs` are consumed by the server.
        // We don't render a dev panel here so we don't need to keep the handle.
        let _ = re_relay_server::spawn_from_rx_set(
            listener,
            server_options,
            re_relay_server::shutdown::never(),
            LogReceiverSet::new(log_receivers),
        );

        // Add the relay URL to the url parameters.
        let relay_url = format!("rerun+http://{connect_addr}/relay");

        re_log::debug_assert!(
            relay_url.parse::<re_uri::RedapUri>().is_ok(),
            "Expected a proper relay URI, but got {relay_url:?}"
        );

        urls_to_pass_on_to_viewer.push(relay_url);
    }

    // This is the server that serves the Wasm+HTML:
    WebViewerConfig {
        bind_ip: server_addr.ip(),
        web_port: re_web_viewer_server::WebViewerServerPort(web_viewer_port),
        if_port_in_use: IfPortInUse::Fail,
        connect_to: urls_to_pass_on_to_viewer,
        force_wgpu_backend,
        video_decoder,
        open_browser,
        assets_archive_path: None,
    }
    .host_web_viewer()?
    .block();

    Ok(())
}

#[cfg(feature = "server")]
fn serve_relay(
    receivers: ReceiversFromUrlParams,
    tokio_runtime_handle: &tokio::runtime::Handle,
    server_addr: std::net::SocketAddr,
    server_options: re_sdk::ServerOptions,
) -> anyhow::Result<()> {
    if !cfg!(feature = "server") {
        anyhow::bail!("Can't host server - rerun was not compiled with the 'server' feature");
    }

    receivers.error_on_unhandled_urls("--serve-relay")?;

    let listener = re_relay_server::ServerListener::bind(server_addr, IfPortInUse::Fail)?;

    let (signal, shutdown) = re_relay_server::shutdown::shutdown();
    // Spawn a server which the Web Viewer can connect to.
    // No dev panel in this mode, so we drop the handle.
    let _ = re_relay_server::spawn_from_rx_set(
        listener,
        server_options,
        shutdown,
        LogReceiverSet::new(receivers.log_receivers),
    );

    // Gracefully shut down the server on SIGINT
    tokio_runtime_handle.block_on(tokio::signal::ctrl_c()).ok();

    signal.stop();

    Ok(())
}

fn save_or_test_receive(
    save: Option<String>,
    receivers: ReceiversFromUrlParams,
    #[cfg(feature = "server")] server_addr: std::net::SocketAddr,
    #[cfg(feature = "server")] server_options: re_sdk::ServerOptions,
) -> anyhow::Result<()> {
    receivers.error_on_unhandled_urls(if save.is_none() {
        "--test-receive"
    } else {
        "--save"
    })?;

    #[allow(clippy::allow_attributes, unused_mut)]
    let mut log_receivers = receivers.log_receivers;

    #[cfg(feature = "server")]
    {
        let (log_rx, _handle) = re_relay_server::spawn_with_recv(
            re_relay_server::ServerListener::bind(server_addr, IfPortInUse::Fail)?,
            server_options,
            re_relay_server::shutdown::never(),
        );

        log_receivers.push(log_rx);
    }

    let receive_set = LogReceiverSet::new(log_receivers);

    if let Some(rrd_path) = save {
        Ok(stream_to_rrd_on_disk(&receive_set, &rrd_path.into())?)
    } else {
        assert_receive_into_entity_db(&receive_set).map(|_db| ())
    }
}

#[cfg(feature = "server")]
fn connect_relay_uri(connect: Option<String>) -> anyhow::Result<re_uri::RedapUri> {
    let url = match connect {
        None => "rerun+http://127.0.0.1:9876/relay".to_owned(),
        Some(port_or_url) => match port_or_url.parse::<u16>() {
            Ok(port) => format!("rerun+http://127.0.0.1:{port}/relay"),
            Err(_) => port_or_url,
        },
    };

    url.parse().map_err(|err| {
        anyhow::format_err!(
            "expected a port or a `/relay` endpoint (`/proxy` is also accepted): {err}"
        )
    })
}

fn is_another_server_already_running(server_addr: std::net::SocketAddr) -> bool {
    // Check if there is already a viewer running and if so, send the data to it.
    if re_tcp::is_anyone_listening(server_addr) {
        re_log::info!(
            %server_addr,
            "A process is already listening at this address. Assuming it's a Rerun Viewer."
        );
        true
    } else {
        false
    }
}

// NOTE: This is only used as part of end-to-end tests.
fn assert_receive_into_entity_db(rx: &LogReceiverSet) -> anyhow::Result<re_entity_db::EntityDb> {
    re_log::info!("Receiving messages into a EntityDb…");

    let mut rec: Option<re_entity_db::EntityDb> = None;
    let mut bp: Option<re_entity_db::EntityDb> = None;

    let mut num_messages = 0;

    let timeout = std::time::Duration::from_secs(12);

    loop {
        if !rx.is_connected() {
            anyhow::bail!("Channel disconnected without a Goodbye message.");
        }

        if let Some((_, msg)) = rx.recv_timeout(timeout) {
            re_log::info_once!("Received first message.");

            match msg.payload {
                SmartMessagePayload::Msg(msg) => {
                    match msg {
                        DataSourceMessage::RrdManifest { store_id, manifest } => {
                            let mut_db = match store_id.kind() {
                                re_log_types::StoreKind::Recording => {
                                    rec.get_or_insert_with(|| {
                                        re_entity_db::EntityDb::new(store_id.clone())
                                    })
                                }
                                re_log_types::StoreKind::Blueprint => bp.get_or_insert_with(|| {
                                    re_entity_db::EntityDb::new(store_id.clone())
                                }),
                            };

                            mut_db.add_rrd_manifest_message(manifest);
                        }

                        DataSourceMessage::RrdManifestComplete(store_id) => {
                            let mut_db = match store_id.kind() {
                                re_log_types::StoreKind::Recording => {
                                    rec.get_or_insert_with(|| {
                                        re_entity_db::EntityDb::new(store_id.clone())
                                    })
                                }
                                re_log_types::StoreKind::Blueprint => bp.get_or_insert_with(|| {
                                    re_entity_db::EntityDb::new(store_id.clone())
                                }),
                            };

                            mut_db.mark_rrd_manifest_complete();
                        }

                        DataSourceMessage::LogMsg(msg) => {
                            let mut_db = match msg.store_id().kind() {
                                re_log_types::StoreKind::Recording => {
                                    rec.get_or_insert_with(|| {
                                        re_entity_db::EntityDb::new(msg.store_id().clone())
                                    })
                                }
                                re_log_types::StoreKind::Blueprint => bp.get_or_insert_with(|| {
                                    re_entity_db::EntityDb::new(msg.store_id().clone())
                                }),
                            };

                            mut_db.add_log_msg(&msg)?;
                        }

                        DataSourceMessage::DefaultBlueprintRegistration(_) => {
                            anyhow::bail!(
                                "Received a blueprint registration which can't be stored in an EntityDb"
                            );
                        }

                        DataSourceMessage::TableMsg(_) => {
                            anyhow::bail!(
                                "Received a TableMsg which can't be stored in an EntityDb"
                            );
                        }

                        DataSourceMessage::ViewerControl(command) => {
                            anyhow::bail!(
                                "Received a viewer-control command which can't be stored in an EntityDb: {command:?}"
                            );
                        }
                    }

                    num_messages += 1;
                }

                re_log_channel::SmartMessagePayload::Flush { on_flush_done } => {
                    on_flush_done();
                }

                SmartMessagePayload::Quit(err) => {
                    if let Some(err) = err {
                        anyhow::bail!("data source has disconnected unexpectedly: {err}")
                    } else if let Some(db) = rec {
                        anyhow::ensure!(0 < num_messages, "No messages received");
                        re_log::info!("Successfully ingested {num_messages} messages.");
                        return Ok(db);
                    }
                    anyhow::bail!("EntityDb never initialized");
                }
            }
        } else {
            if let Some(db) = rec {
                // TODO(RR-3373): find a proper way to detect client disconnect without timing out.
                re_log::info!(
                    "Timed out after successfully receiving {num_messages} messages. Assuming the client disconnected cleanly.",
                );
                return Ok(db);
            }
            anyhow::bail!(
                "Didn't receive any messages within {} seconds. Giving up.",
                timeout.as_secs()
            );
        }
    }
}

// --- util ---

fn initialize_thread_pool(threads_args: i32) {
    // Name the rayon threads for the benefit of debuggers and profilers:
    let mut builder = rayon::ThreadPoolBuilder::new().thread_name(|i| format!("rayon-{i}"));

    if threads_args < 0 {
        match std::thread::available_parallelism() {
            Ok(cores) => {
                let threads = cores.get().saturating_sub((-threads_args) as _).max(1);
                re_log::debug!("Detected {cores} cores. Using {threads} compute threads.");
                builder = builder.num_threads(threads);
            }
            Err(err) => {
                re_log::warn!("Failed to query system of the number of cores: {err}.");
                // Let rayon decide for itself how many threads to use.
                // Its default is to use as many threads as we have cores,
                // (if rayon manages to figure out how many cores we have).
            }
        }
    } else if threads_args == 1 {
        // 1 means "single-threaded".
        // NOTE: we intentionally do NOT use `.use_current_thread()` here,
        // because that causes deadlocks when code does `rayon::spawn()`
        // followed by blocking on the result (e.g. in `load_file.rs`).
        builder = builder.num_threads(1);
        re_log::info!("Running in single-threaded mode.");
    } else {
        // 0 means "use all cores", and rayon understands that
        builder = builder.num_threads(threads_args as usize);
    }

    if let Err(err) = builder.build_global() {
        re_log::warn!("Failed to initialize rayon thread pool: {err}");
    }
}

fn initialize_tokio_runtime(threads_args: i32) -> std::io::Result<Runtime> {
    use std::sync::atomic::{AtomicUsize, Ordering};

    // Name the tokio threads for the benefit of debuggers and profilers:
    let mut builder = tokio::runtime::Builder::new_multi_thread(); // relint: allow(tokio_runtime): the CLI process owns this configurable runtime
    builder.thread_name_fn(|| {
        static ATOMIC_ID: AtomicUsize = AtomicUsize::new(0);
        let nr = ATOMIC_ID.fetch_add(1, Ordering::Relaxed);
        format!("tokio-#{nr}")
    });
    builder.enable_all();

    match threads_args.cmp(&0) {
        std::cmp::Ordering::Less => {
            if let Ok(cores) = std::thread::available_parallelism() {
                let threads = cores.get().saturating_sub((-threads_args) as _).max(1);
                builder.worker_threads(threads);
            }
        }
        std::cmp::Ordering::Equal => {
            // 0 means "use default" (typically num CPUs)
        }
        std::cmp::Ordering::Greater => {
            builder.worker_threads(threads_args as usize);
        }
    }

    builder.build()
}

#[cfg(feature = "native_viewer")]
fn run_profiler(args: &Args) -> re_tracing::Profiler {
    let mut profiler = re_tracing::Profiler::default();
    if args.profile {
        profiler.start();
    }
    profiler
}

#[cfg(feature = "native_viewer")]
fn parse_size(size: &str) -> anyhow::Result<[f32; 2]> {
    fn parse_size_inner(size: &str) -> Option<[f32; 2]> {
        let (w, h) = size.split_once('x')?;
        let w = w.parse().ok()?;
        let h = h.parse().ok()?;
        Some([w, h])
    }

    parse_size_inner(size)
        .ok_or_else(|| anyhow::anyhow!("Invalid size {size:?}, expected e.g. 800x600"))
}

// --- io ---

// TODO(cmc): dedicated module for io utils, especially stdio streaming in and out.

fn stream_to_rrd_on_disk(
    rx: &re_log_channel::LogReceiverSet,
    path: &std::path::PathBuf,
) -> Result<(), re_log_encoding::FileSinkError> {
    use re_log_encoding::FileSinkError;

    if path.exists() {
        re_log::warn!(?path, "Overwriting existing file");
    }

    re_log::info!("Saving incoming log stream to {path:?}. Abort with Ctrl-C.");

    let encoding_options = re_log_encoding::rrd::EncodingOptions::PROTOBUF_COMPRESSED;
    let file = std::fs::File::create(path).map_err(|err| FileSinkError::CreateFile {
        path: path.clone(),
        source: err,
    })?;
    let mut encoder = re_log_encoding::Encoder::new_eager(
        re_build_info::CrateVersion::LOCAL,
        encoding_options,
        file,
    )?;

    loop {
        if let Ok(msg) = rx.recv() {
            if let Some(payload) = msg.into_data() {
                match payload {
                    DataSourceMessage::LogMsg(log_msg) => {
                        encoder.append(&log_msg)?;
                    }
                    unsupported => {
                        re_log::error_once!(
                            "Received a {} which can't be stored in a file",
                            unsupported.variant_name()
                        );
                    }
                }
            }
        } else {
            re_log::info!("Log stream disconnected, stopping.");
            break;
        }
    }

    re_log::info!("File saved to {path:?}");

    Ok(())
}

/// Describes how to handle URLs passed on the CLI.
struct UrlParamProcessingConfig {
    data_sources_from_http_urls: bool,
    data_sources_from_redap_datasets: bool,
    data_source_from_filepaths: bool,
}

impl UrlParamProcessingConfig {
    /// Instruct to create data sources for everything we can.
    ///
    /// This is used for pure servers and file redirects.
    fn convert_everything_to_data_sources() -> Self {
        // Write to file makes everything it can a data source.
        Self {
            data_sources_from_http_urls: true,
            data_sources_from_redap_datasets: true,
            data_source_from_filepaths: true,
        }
    }

    #[allow(clippy::allow_attributes, dead_code)] // May be unused depending on feature flags.
    fn grpc_server_and_web_viewer() -> Self {
        // GRPC with web viewer can handle everything except files directly.
        Self {
            data_sources_from_http_urls: false,
            data_sources_from_redap_datasets: false,
            data_source_from_filepaths: true,
        }
    }

    #[allow(clippy::allow_attributes, dead_code)] // May be unused depending on feature flags.
    fn native_viewer() -> Self {
        // Native viewer passes everything on to the viewer unchanged.
        Self {
            data_sources_from_http_urls: false,
            data_sources_from_redap_datasets: false,
            data_source_from_filepaths: false,
        }
    }
}

/// Log receivers created from URLs or path parameters that were passed in on the CLI.
struct ReceiversFromUrlParams {
    /// Log receivers that we want to hook up to a connection or viewer.
    log_receivers: Vec<LogReceiver>,

    /// URLs that should be passed on to the viewer if possible.
    ///
    /// If we can't do that, we should error or warn, see [`Self::error_on_unhandled_urls`].
    urls_to_pass_on_to_viewer: Vec<String>,
}

impl ReceiversFromUrlParams {
    /// Processes all incoming URLs according to the given config.
    fn new(
        input_urls: Vec<String>,
        config: &UrlParamProcessingConfig,
        connection_registry: &re_redap_client::ConnectionRegistryHandle,
        async_runtime: &re_async::AsyncRuntimeHandle,
        auth_error_handler: Option<AuthErrorHandler>,
    ) -> anyhow::Result<Self> {
        let mut data_sources = Vec::new();
        let mut urls_to_pass_on_to_viewer = Vec::new();

        for url in input_urls {
            if let Some(data_source) = LogDataSource::from_uri(
                re_log_msg::FileSource::Cli,
                &url,
                &re_data_source::FromUriOptions {
                    accept_extensionless_http: true,
                },
            ) {
                match &data_source {
                    LogDataSource::HttpUrl { .. } => {
                        if config.data_sources_from_http_urls {
                            data_sources.push(data_source);
                        } else {
                            urls_to_pass_on_to_viewer.push(url);
                        }
                    }

                    LogDataSource::RedapRelay(..) | LogDataSource::RedapDatasetSegment { .. } => {
                        if config.data_sources_from_redap_datasets {
                            data_sources.push(data_source);
                        } else {
                            urls_to_pass_on_to_viewer.push(url);
                        }
                    }

                    LogDataSource::File { .. } => {
                        if config.data_source_from_filepaths {
                            data_sources.push(data_source);
                        } else {
                            urls_to_pass_on_to_viewer.push(url);
                        }
                    }

                    LogDataSource::Stdin => {
                        data_sources.push(data_source);
                    }
                }
            } else {
                // We don't have the full url parsing logic here. Just pass it on to the viewer!
                urls_to_pass_on_to_viewer.push(url);
            }
        }

        let auth_error_handler = auth_error_handler.unwrap_or_else(|| {
            std::sync::Arc::new(|uri, err| {
                re_log::error!(?uri, "Authentication error for data source: {err}");
            })
        });

        let log_receivers = data_sources
            .into_iter()
            .map(|data_source| {
                data_source.stream(
                    async_runtime,
                    auth_error_handler.clone(),
                    connection_registry,
                )
            })
            .collect::<anyhow::Result<Vec<_>>>()?;

        Ok(Self {
            log_receivers,
            urls_to_pass_on_to_viewer,
        })
    }

    /// Returns an error if there are any URLs that weren't converted into log receivers.
    fn error_on_unhandled_urls(&self, command: &str) -> anyhow::Result<()> {
        if !self.urls_to_pass_on_to_viewer.is_empty() {
            anyhow::bail!(
                "`{command}` does not support these URLs: {:?}",
                self.urls_to_pass_on_to_viewer
            );
        }
        Ok(())
    }
}

/// Records analytics for the CLI command invocation.
#[cfg(feature = "analytics")]
fn record_cli_command_analytics(args: &Args, build_info: re_build_info::BuildInfo) {
    let Some(analytics) = re_analytics::Analytics::global_or_init() else {
        return;
    };

    // Destructure to ensure we consider all fields when adding new ones.
    let Args {
        command,
        newest_first,
        persist_state,
        profile,
        save,
        screenshot_to,
        serve_web,
        serve_relay,
        serve_grpc,
        connect,
        expect_data_soon,
        test_receive,
        hide_welcome_screen,
        detach_process,

        // Not logged
        assets: _,
        detached_process_child: _,
        threads: _,
        url_or_paths: _,
        version: _,
        web_viewer,
        web_viewer_port: _,
        window_size: _,
        renderer: _,
        video_decoder: _,
        bind: _,
        memory_limit: _,
        server_memory_limit: _,
        cors_allow_origin: _,
        port: _,
        new: _,
        headless: _,
        integration_test: _,
    } = args;

    let mcp_launcher = cfg_select! {
        feature = "native_viewer" => match command {
            Some(Command::Mcp(mcp)) => Some(
                mcp.launcher(std::env::var("RERUN_MCP_LAUNCHER").ok().as_deref()),
            ),
            _ => None,
        },
        _ => None,
    };

    let (command, subcommand) = match command {
        #[cfg(feature = "analytics")]
        Some(Command::Analytics(cmd)) => {
            let subcommand = match cmd {
                AnalyticsCommands::Details => "details",
                AnalyticsCommands::Clear => "clear",
                AnalyticsCommands::Email { .. } => "email",
                AnalyticsCommands::Enable => "enable",
                AnalyticsCommands::Disable => "disable",
                AnalyticsCommands::Config => "config",
            };
            ("analytics", Some(subcommand))
        }

        #[cfg(feature = "auth")]
        Some(Command::Auth(cmd)) => {
            let subcommand = match cmd {
                AuthCommands::Login(_) => "login",
                AuthCommands::Logout(_) => "logout",
                AuthCommands::Token(_) => "token",
                AuthCommands::GenerateToken(_) => "generate-token",
            };
            ("auth", Some(subcommand))
        }

        Some(Command::Manual) => ("man", None),

        #[cfg(feature = "importers")]
        Some(Command::Mcap(cmd)) => {
            let subcommand = match cmd {
                McapCommands::Convert(_) => "convert",
                McapCommands::Info(_) => "info",
                McapCommands::Check(_) => "check",
            };
            ("mcap", Some(subcommand))
        }

        #[cfg(feature = "native_viewer")]
        Some(Command::Mcp(_)) => ("mcp", None),

        Some(Command::Download(_)) => ("download", None),

        Some(Command::DumpPuffin(_)) => ("dump-puffin", None),

        #[cfg(feature = "native_viewer")]
        Some(Command::Reset) => ("reset", None),

        Some(Command::Rrd(cmd)) => {
            let subcommand = match cmd {
                RrdCommands::Compare(_) => "compare",
                RrdCommands::Filter(_) => "filter",
                RrdCommands::Merge(_) => "merge",
                RrdCommands::Migrate(_) => "migrate",
                RrdCommands::Optimize(_) => "optimize",
                RrdCommands::Compact(_) => "compact",
                RrdCommands::Print(_) => "print",
                RrdCommands::Route(_) => "route",
                RrdCommands::Split(_) => "split",
                RrdCommands::Stats(_) => "stats",
                RrdCommands::Verify(_) => "verify",
            };
            ("rrd", Some(subcommand))
        }

        #[cfg(feature = "db_local")]
        Some(Command::Server(_)) => ("server", None),

        Some(Command::Servers(cmd)) => {
            let subcommand = match cmd {
                ServersCommands::List => "list",
                ServersCommands::Add { .. } => "add",
                ServersCommands::Remove { .. } => "remove",
            };
            ("servers", Some(subcommand))
        }

        #[cfg(feature = "native_viewer")]
        Some(Command::ViewerMcp { .. }) => ("viewer-mcp", None),

        None => ("viewer", None),
    };

    analytics.record(re_analytics::event::CliCommandInvoked {
        build_info,
        command,
        subcommand,
        web_viewer: *web_viewer,
        serve_web: *serve_web,
        serve_grpc: *serve_relay || *serve_grpc,
        connect: connect.is_some(),
        save: save.is_some(),
        screenshot_to: screenshot_to.is_some(),
        newest_first: *newest_first,
        persist_state_disabled: !persist_state,
        profile: *profile,
        expect_data_soon: *expect_data_soon,
        hide_welcome_screen: *hide_welcome_screen,
        detach_process: *detach_process,
        test_receive: *test_receive,
        mcp_launcher,
    });
}

#[cfg(test)]
mod cli_data_source_tests {
    use std::assert_matches;

    use std::path::PathBuf;

    use clap::Parser as _;

    use super::*;

    fn parse(args: &[&str]) -> anyhow::Result<(Vec<PathBuf>, Vec<PathBuf>)> {
        let args = Args::try_parse_from(args)?;
        let recordings = local_recordings_for_assets(&args.url_or_paths, &args.assets)?;
        Ok((recordings, args.assets))
    }

    #[cfg(feature = "server")]
    #[test]
    fn connect_and_viewer_server_ports_are_independent() {
        let args = Args::try_parse_from(["rerun", "--connect", "--port", "1234"]).unwrap();
        assert_matches!(args.port, Some(PortArg::Port(1234)));
        assert_eq!(
            connect_relay_uri(None).unwrap().to_string(),
            "rerun+http://127.0.0.1:9876/relay"
        );

        let args = Args::try_parse_from(["rerun", "--connect"]).unwrap();
        assert!(args.port.is_none());
        assert_eq!(
            connect_relay_uri(None).unwrap().to_string(),
            "rerun+http://127.0.0.1:9876/relay"
        );

        let args = Args::try_parse_from(["rerun", "--port", "auto"]).unwrap();
        assert_matches!(args.port, Some(PortArg::Auto));

        let args = Args::try_parse_from(["rerun", "--connect", "4321", "--port", "1234"]).unwrap();
        assert_matches!(args.port, Some(PortArg::Port(1234)));
        assert_eq!(
            connect_relay_uri(Some("4321".to_owned()))
                .unwrap()
                .to_string(),
            "rerun+http://127.0.0.1:4321/relay"
        );

        assert_eq!(
            connect_relay_uri(Some("rerun+http://127.0.0.1:4321/proxy".to_owned()))
                .unwrap()
                .to_string(),
            "rerun+http://127.0.0.1:4321/relay"
        );
    }

    #[test]
    fn assets_apply_to_all_recordings() {
        for args in [
            vec![
                "rerun", "rec0.rrd", "--asset", "a.rrd", "rec1.rrd", "--asset", "b.rrd",
            ],
            vec![
                "rerun",
                "rec0.rrd",
                "--asset",
                "a.rrd",
                "--asset=b.rrd",
                "rec1.rrd",
            ],
        ] {
            let (recordings, assets) = parse(&args).unwrap();
            assert_eq!(
                recordings,
                [PathBuf::from("rec0.rrd"), PathBuf::from("rec1.rrd")]
            );
            assert_eq!(assets, [PathBuf::from("a.rrd"), PathBuf::from("b.rrd")]);
        }
    }

    #[test]
    fn asset_order_does_not_matter() {
        let sources = parse(&["rerun", "--asset", "mesh.rrd", "rec.rrd"]).unwrap();
        assert_eq!(
            sources,
            parse(&["rerun", "rec.rrd", "--asset", "mesh.rrd"]).unwrap()
        );
        assert_eq!(sources.1, [PathBuf::from("mesh.rrd")]);
    }

    #[test]
    fn assets_only_apply_to_local_recordings() {
        let sources = parse(&[
            "rerun",
            "rec.rrd",
            "blueprint.rbl",
            "https://example.com/rec.rrd",
            "--asset",
            "mesh.rrd",
        ])
        .unwrap();
        assert_eq!(sources.0, [PathBuf::from("rec.rrd")]);
        assert_eq!(sources.1, [PathBuf::from("mesh.rrd")]);
    }

    #[test]
    fn assets_require_a_local_recording() {
        let err = parse(&["rerun", "--asset", "mesh.rrd"]).unwrap_err();
        assert_eq!(
            err.to_string(),
            "`--asset` needs at least one local `.rrd` recording on the command line"
        );
        for source in [
            "rerun+http://localhost:9877/dataset",
            "https://example.com/rec.rrd",
            "example.com/rec.rrd",
            "file:///does/not/exist.rrd",
            "blueprint.rbl",
            "mesh.obj",
            "-",
        ] {
            let err = parse(&["rerun", source, "--asset", "mesh.rrd"]).unwrap_err();
            assert_eq!(
                err.to_string(),
                "`--asset` needs at least one local `.rrd` recording on the command line"
            );
        }
    }

    /// An empty value parses for every `rerun rrd` argument that holds a typed value.
    #[test]
    fn rrd_arguments_accept_empty_values() {
        for cli_args in [
            &["rerun", "rrd", "filter", "--drop-entity", ""][..],
            &["rerun", "rrd", "print", "--entity", ""],
            &["rerun", "rrd", "route", "--recording-id", ""],
            &[
                "rerun",
                "rrd",
                "split",
                "-o",
                "",
                "--timeline",
                "log_time",
                "",
            ],
            &["rerun", "rrd", "verify", ""],
        ] {
            if let Err(err) = Args::try_parse_from(cli_args) {
                panic!("{cli_args:?} must parse: {err}");
            }
        }
    }
}

#[cfg(all(test, feature = "native_viewer"))]
mod tests {
    use super::*;

    use clap::Parser as _;

    #[test]
    fn retired_viewer_mcp_is_a_subcommand() {
        for cli_args in [
            &["rerun", "viewer-mcp"][..],
            &[
                "rerun",
                "--detach-process",
                "viewer-mcp",
                "--from-agent-panel",
            ],
        ] {
            let args = Args::try_parse_from(cli_args).expect("retired subcommand");
            assert!(matches!(args.command, Some(Command::ViewerMcp { .. })));
            assert!(!should_relaunch_detached(&args));
        }
    }

    #[test]
    fn viewer_mcp_is_a_path_after_end_of_options() {
        let args =
            Args::try_parse_from(["rerun", "--", "viewer-mcp"]).expect("explicit viewer path");

        assert!(args.command.is_none());
        assert_eq!(args.url_or_paths, ["viewer-mcp"]);
    }

    #[test]
    fn detach_relaunches_a_native_viewer_exactly_once() {
        for cli_args in [
            &["rerun", "--detach-process"][..],
            &["rerun", "--detach-process", "recording.rrd"],
            &["rerun", "--detach-process", "--headless"],
            &[
                "rerun",
                "--detach-process",
                "--screenshot-to",
                "screenshot.png",
            ],
        ] {
            let raw_args = cli_args
                .iter()
                .copied()
                .map(std::ffi::OsString::from)
                .collect::<Vec<_>>();
            let parent = Args::try_parse_from(raw_args.iter()).unwrap();
            assert!(
                should_relaunch_detached(&parent),
                "expected relaunch for {cli_args:?}"
            );

            let child_args = detached_child_args(&raw_args);
            let child = Args::try_parse_from(std::iter::chain(
                std::iter::once(std::ffi::OsStr::new("rerun")),
                child_args,
            ))
            .unwrap();
            assert!(child.detached_process_child);
            assert!(
                !should_relaunch_detached(&child),
                "unexpected second relaunch for {cli_args:?}"
            );
        }
    }

    #[test]
    fn detach_preserves_assets_for_all_recordings() {
        let raw_args = [
            "rerun",
            "rec0.rrd",
            "--asset",
            "a.rrd",
            "--detach-process",
            "--asset=b.rrd",
            "rec1.rrd",
            "--asset",
            "c.rrd",
            "--",
            "rec2.rrd",
        ]
        .map(std::ffi::OsString::from);
        let parent = Args::try_parse_from(&raw_args).unwrap();
        let parent_recordings =
            local_recordings_for_assets(&parent.url_or_paths, &parent.assets).unwrap();
        let child = Args::try_parse_from(std::iter::chain(
            std::iter::once(std::ffi::OsStr::new("rerun")),
            detached_child_args(&raw_args),
        ))
        .unwrap();
        assert_eq!(
            local_recordings_for_assets(&child.url_or_paths, &child.assets).unwrap(),
            parent_recordings
        );
        assert_eq!(parent_recordings.len(), 3);
        assert_eq!(child.assets, parent.assets);
        assert_eq!(child.assets.len(), 3);
    }

    #[test]
    fn detach_child_marker_precedes_end_of_options_separator() {
        let raw_args =
            ["rerun", "--detach-process", "--", "recording.rrd"].map(std::ffi::OsString::from);
        let parent = Args::try_parse_from(raw_args.iter()).unwrap();
        assert!(should_relaunch_detached(&parent));

        let child_args = detached_child_args(&raw_args);

        assert_eq!(
            child_args,
            [
                std::ffi::OsStr::new("--detach-process"),
                std::ffi::OsStr::new("--detached-process-child"),
                std::ffi::OsStr::new("--"),
                std::ffi::OsStr::new("recording.rrd"),
            ]
        );

        let child = Args::try_parse_from(std::iter::chain(
            std::iter::once(std::ffi::OsStr::new("rerun")),
            child_args,
        ))
        .unwrap();
        assert!(child.detached_process_child);
        assert!(!should_relaunch_detached(&child));
        assert_eq!(child.url_or_paths, ["recording.rrd"]);
    }

    #[test]
    fn detach_does_not_relaunch_non_viewer_modes() {
        for cli_args in [
            &["rerun", "--detach-process", "--serve-relay"][..],
            &["rerun", "--detach-process", "--serve-grpc"],
            &["rerun", "--detach-process", "--serve-web"],
            &["rerun", "--detach-process", "--web-viewer"],
            &["rerun", "--detach-process", "--save", "output.rrd"],
            &["rerun", "--detach-process", "--test-receive"],
            &["rerun", "--detach-process", "--version"],
            &["rerun", "--detach-process", "reset"],
        ] {
            let args = Args::try_parse_from(cli_args).unwrap();
            assert!(
                !should_relaunch_detached(&args),
                "unexpected relaunch for {cli_args:?}"
            );
        }
    }
}
