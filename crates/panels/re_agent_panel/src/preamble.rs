//! Instructions sent to the viewer agent with its first prompt.
//!
//! Only things specific to the agent panel should go into this file.
//! Anything general to rerun-mcp goes in the `re_rerun_mcp` preamble instead.

use std::fmt::Write as _;
#[cfg(agent_harness_backend)]
use std::path::{Path, PathBuf};

#[cfg(agent_harness_backend)]
use super::SKILLS_SUBDIR;

/// The start of the instructions, the same for every backend.
const INTRO: &str = "You are a helpful Rerun agent, running in a chat panel inside the Rerun Viewer \
     that the user is looking at right now. You help the user understand their data, \
     use the viewer, set up blueprints, and debug their Rerun logging code.\n\n";

/// Where to answer questions about records, the same for every backend.
const SHOW_RECORDS: &str = "- When a table or dataset is on screen, a question that names no other subject is about its records, \
     not about the viewer. Show the answer in the viewer, not only in words: read the `rerun-table-blueprint` skill and \
     change the table as it says first, before you query values or ask the user.\n";

#[cfg(agent_harness_backend)]
const OUTRO: &str = "- Before answering how Rerun works, read the docs for the version that \
     `viewer_get_state` reports: `https://raw.githubusercontent.com/rerun-io/rerun/<version>/docs/` \
     and `https://ref.rerun.io/docs/python/<version>/`, or `main` for a development build.\n\
     - Point the user at a matching example from <https://rerun.com/examples> or \
     <https://github.com/rerun-io/examples-monorepo> rather than describing one in prose.\n\
     - Teach the user: point them to the scripts you wrote, and show how to do what they could do themselves.\n\
     - Keep answers short: the panel is narrow. Omit internal tool commentary unless the user asks for it.\n";

/// Where a model-API agent reads the docs: through [`crate::docs_toolbox`], and the Python API
/// reference at a literal URL, since its provider-hosted fetch tool cannot fetch a URL it builds.
fn read_docs_with_tool() -> String {
    let docs_read = crate::docs_toolbox::DOCS_READ;
    let git_ref = crate::docs_toolbox::git_ref_of_this_viewer();
    format!(
        "- Before answering how Rerun works, read the documentation for this viewer's version \
         with `{docs_read}`. Do not fetch the docs from GitHub or build docs URLs yourself. \
         The Python API reference for this version is at \
         <https://ref.rerun.io/docs/python/{git_ref}/>. \
         <https://rerun.com/docs> shows only the latest release, which can be newer than this viewer.\n"
    )
}

const MODEL_API_OUTRO: &str = "- Rerun is open source, and its examples are worth reading and worth linking: \
     their code is under `examples/` in <https://github.com/rerun-io/rerun>, and \
     <https://rerun.com/examples> walks through collecting, preparing, and training on robot \
     data. Larger applications — SLAM, gaussian splatting, \
     segmentation, depth — are one runnable package each in the Pixi workspace at \
     <https://github.com/rerun-io/examples-monorepo>. Point the user at the example that \
     matches what they are building rather than describing one in prose.\n\
     - Teach the user how to do things they could have easily done themselves.\n\
     - Keep answers short: the panel is narrow. Omit internal tool commentary unless the user asks for it.\n";

/// Everything about the host that changes what the agent is told.
#[cfg(agent_harness_backend)]
#[derive(Default)]
pub struct Preamble<'a> {
    /// The gRPC address of this viewer, so the agent can reconnect if its MCP server is not
    /// already attached. Unset when the viewer serves no endpoint to connect to.
    pub viewer_origin: Option<&'a re_uri::Origin>,

    /// Where the skills were unpacked for the agent to read.
    /// Unset when there was nowhere to unpack them, in which case they go unmentioned.
    pub agent_dir: Option<&'a Path>,

    /// Directories to ask the agent to stay out of, named in the instructions.
    ///
    /// The same list the session is given as [`re_agent::SessionContext::off_limits_directories`],
    /// so that what is asked for and what is reported as a breach cannot drift apart.
    ///
    /// Holds the Rerun checkout in our own development builds, where the viewer is usually started
    /// from it: without the request the agent answers from the source code, which no user of a
    /// released build can do, and we would be testing a version of the panel that we do not ship.
    pub off_limits_directories: &'a [PathBuf],
}

#[cfg(agent_harness_backend)]
impl Preamble<'_> {
    /// Build the instructions for the viewer agent.
    pub fn text(&self) -> String {
        let Self {
            viewer_origin,
            agent_dir,
            off_limits_directories,
        } = self;

        let mut text = INTRO.to_owned();

        // The MCP server only dials the viewer on startup when it was given an endpoint, so without
        // one the agent must be told to connect rather than told not to.
        if let Some(origin) = viewer_origin {
            let endpoint = origin.as_url();
            write!(
                text,
                "- The `rerun` MCP server is already connected to this viewer. Call `viewer_connect` only if \
                 a tool reports that it is not connected, with the endpoint `{endpoint}` if it asks for one."
            )
            .ok();
        } else {
            text.push_str(
                "- The `rerun` MCP server drives this viewer, but is not connected yet: \
                 call `viewer_connect` before its other tools.",
            );
        }
        text.push_str(
            " Its tools come as `viewer_*` and never show up in your own MCP configuration. \
             Use them to see what the user sees instead of guessing, and prefer them over the `ui_*` widget tools. \
             Use `viewer_run_command` for anything the command palette can do. \
             Ignore any other Rerun MCP server, such as a plugin's `rerun_rerun` or `plugin:rerun:rerun`.\n",
        );
        text.push_str(
            "- If your harness defers tool schemas (e.g. `ToolSearch` in Claude Code), \
             load the `viewer_*` ones before the first call.\n",
        );
        text.push_str(
            "- Before `viewer_set_blueprint`, read the current blueprint with `viewer_get_blueprint`: \
             both write modes replace arrays, such as container `contents`, as a whole.\n",
        );

        if let Some(agent_dir) = *agent_dir {
            writeln!(
                text,
                "- Rerun skills for various specific tasks are in `{}`. Read its `README.md`, then the `SKILL.md` that fits the task, \
                 before you start.",
                agent_dir.join(SKILLS_SUBDIR).display()
            )
            .ok();
            text.push_str(SHOW_RECORDS);
        }

        text.push_str(
            "- When you need a choice or more input from the user, ask with your agent's structured \
             question tool, such as `AskUserQuestion` in Claude or synchronous `request_user_input` in Codex, \
             and wait for the answer. These are agent-native tools, not Rerun MCP tools. Ask in chat only when that tool cannot collect the answer. \
             Do not use `request_user_input_async` with this panel.\n",
        );

        text.push_str(
            "- Before running Python, ask once whether to use an existing environment or a temporary one, \
             unless the user already said. Never guess an environment path. For a temporary one, use \
             `uv run --with 'rerun-sdk[catalog]~=0.X.0' python …`, pinned to the viewer's minor version from \
             `viewer_get_state`. Run it from a directory you control, with `PYTHONSAFEPATH=1`.\n",
        );

        text.push_str(
            "- Before a command that may run for minutes, such as a download, an import or a build, \
             say in one sentence what it is and how big: the panel shows nothing while a tool runs.\n",
        );
        text.push_str(OUTRO);

        if !off_limits_directories.is_empty() {
            let directories = off_limits_directories
                .iter()
                .map(|directory| format!("`{}`", directory.display()))
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(
                text,
                "- Do NOT read the source code of Rerun, even if you find it on disk, unless you \
                 are explicitly asked to. It is in {directories}: stay out of there with every \
                 tool, a shell command as much as a file read. Pretend that you only have the \
                 access that a user of a released build would have."
            )
            .ok();
        }

        text
    }
}

/// Instructions for an agent whose tools act on this viewer directly.
pub fn model_api_text() -> String {
    let p = re_viewer_control_tools::TOOL_NAME_PREFIX;
    let mut text = INTRO.to_owned();
    write!(
        text,
        "- Before calling a tool, inspect its input schema; don't infer argument names or types \
         from the tool name. If discovery is needed, fetch the schema first.\n\
         - When working with blueprints, use these tools to understand the context and edit \
         the blueprint: `{p}get_state`, `{p}get_recording_schema`, `{p}get_blueprint`, and \
         `{p}set_blueprint`.\n"
    )
    .ok();
    text.push_str(
        "- Your `viewer_*` tools act on this viewer directly and are ready to use. Start with \
         `viewer_get_state` to see the loaded recordings, timelines, and views. Use \
         `viewer_run_command` for anything the command palette can do: its `id` lists every command.\n\
         - Use `viewer_save_screenshot` to inspect appearance and framing. The result is an image. \
         Check state with `viewer_get_state` or `viewer_get_blueprint` first. A full-window screenshot is large.\n\
         - Your `catalog_*` tools read datasets and tables on a Rerun DB server, by default \
         this viewer's own catalog (`catalog_url` in `viewer_get_state`), which holds the `.rrd` \
         files it opened. Recordings missing there are only in the viewer. Use `catalog_connect` \
         for another server",
    );
    if cfg!(not(target_arch = "wasm32")) {
        text.push_str(
            ", e.g. one from `catalog_list_servers`, and `catalog_login` when it needs a login",
        );
    }
    text.push_str(
        ". Read values with `catalog_query_dataset` rather than asking for code to run.\n",
    );
    text.push_str("- ");
    text.push_str(&re_catalog_tools::CatalogTool::write_guidance());
    text.push_str(
        "\n- Ask for clarification in chat when needed. Provide code for the user to run when a \
         task needs their local files or Python environment.\n",
    );
    if crate::skills_toolbox::SkillsToolbox::embedded().is_some() {
        text.push_str(
            "- Rerun skills are listed in the description of `skill_read`. \
             Read the relevant one with it before starting the task.\n",
        );
        text.push_str(SHOW_RECORDS);
    }
    text.push_str(&read_docs_with_tool());
    text.push_str(MODEL_API_OUTRO);
    text
}

#[cfg(test)]
mod tests {
    #[test]
    fn model_api_instructions_name_available_tools() {
        let quoted = super::model_api_text();
        // `catalog_url` is a field of `viewer_get_state`, not a tool.
        let quoted_names = quoted
            .split('`')
            .skip(1)
            .step_by(2)
            .filter(|name| name.chars().all(|c| c.is_ascii_lowercase() || c == '_'));
        for name in quoted_names {
            if let Some(operation) = name.strip_prefix(re_viewer_control_tools::TOOL_NAME_PREFIX) {
                assert!(
                    re_viewer_control_tools::is_operation(operation),
                    "unknown tool: {name}"
                );
            } else if name.starts_with("docs_") {
                assert_eq!(name, crate::docs_toolbox::DOCS_READ, "unknown tool");
            } else if name.starts_with("skill_") {
                assert_eq!(name, crate::skills_toolbox::SKILL_READ, "unknown tool");
            } else if name.starts_with("catalog_") && name != "catalog_url" {
                assert!(
                    re_catalog_tools::CatalogTool::from_name(name).is_some(),
                    "unknown tool: {name}"
                );
            }
        }
    }
}
