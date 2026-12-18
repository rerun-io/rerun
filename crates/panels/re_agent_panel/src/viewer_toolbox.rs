//! The viewer's own tools for a model-API agent: the viewer-control operations, run in-process.
//!
//! An agent harness reaches the same operations through `rerun mcp` instead, and its
//! permission requests for them are judged by the same rules.

use std::sync::Arc;

use futures::future::BoxFuture;
use re_agent_tools::{AgentToolbox, ToolDefinition, ToolOutput};
use re_async::UiWaker;
use re_log_channel::{UiCallback, ViewerControlError};
use re_protos::viewer_control::v1alpha1::{
    ViewerControlRequest, ViewerControlResponse, viewer_control_response,
};
use re_viewer_context::CommandKind;
use re_viewer_control_tools::{Operation, ScreenshotDelivery, TOOL_NAME_PREFIX};
use serde_json::{Map, Value};

/// A model-API agent sees images directly. See [`ScreenshotDelivery::Inline`].
const SCREENSHOT_DELIVERY: ScreenshotDelivery = ScreenshotDelivery::Inline;

/// How many calls may wait for the UI thread on native. The agent runs its tool calls one at a
/// time, so more than one waiting means the viewer has stopped serving them.
#[cfg(not(target_arch = "wasm32"))]
const MAX_WAITING_CALLS: usize = 4;

/// Why a viewer-control tool call failed. The message is sent back to the model.
#[derive(Debug, thiserror::Error)]
enum ViewerToolError {
    #[error("The viewer is not answering tool calls right now")]
    Busy,

    #[error("The viewer dropped `{name}` without answering")]
    Dropped { name: String },

    #[error("`{name}` failed: {message}")]
    Failed { name: String, message: String },

    #[error(transparent)]
    InvalidRequest(re_viewer_control_tools::BuildRequestError),

    #[error("`{name}` failed: {source}")]
    InvalidResponse {
        name: String,
        source: re_viewer_control_tools::ResponseJsonError,
    },

    #[error("The viewer is no longer running")]
    Stopped,

    #[error("The viewer did not answer `{name}` in time")]
    TimedOut { name: String },

    #[error("There is no tool named `{name}`")]
    UnknownTool { name: String },
}

/// What the viewer answers to one viewer-control operation.
type ViewerControlResult = Result<ViewerControlResponse, ViewerControlError>;

/// The channel that a [`ViewerToolbox`] queues its calls on, for the UI thread to run.
///
/// Unbounded on the web: there the agent and the UI share one thread, so a call cannot pile up
/// behind a stalled UI.
pub fn calls_channel() -> (
    crossbeam::channel::Sender<QueuedCall>,
    crossbeam::channel::Receiver<QueuedCall>,
) {
    cfg_select! {
        target_arch = "wasm32" => crossbeam::channel::unbounded(),
        _ => crossbeam::channel::bounded(MAX_WAITING_CALLS),
    }
}

/// One viewer-control operation the agent asked for, waiting for the UI thread to run it.
pub struct ViewerControlCall {
    /// What to do.
    pub request: ViewerControlRequest,

    /// Receives the result once the viewer has run the operation.
    pub on_done: UiCallback<ViewerControlResult>,
}

/// A call as it waits in the queue, before the UI thread takes it.
pub struct QueuedCall {
    request: ViewerControlRequest,
    reply_tx: futures::channel::oneshot::Sender<ViewerControlResult>,
}

impl QueuedCall {
    /// The call to run, or `None` if the agent stopped waiting for it.
    ///
    /// A call that timed out was reported to the agent as failed, so running it later (for
    /// example when a hidden tab renders again) would apply a change the agent believes did not
    /// happen.
    pub fn into_call(self) -> Option<ViewerControlCall> {
        let Self { request, reply_tx } = self;
        if reply_tx.is_canceled() {
            re_log::debug!("Dropping a viewer-control call that the agent stopped waiting for");
            return None;
        }
        Some(ViewerControlCall {
            request,
            on_done: UiCallback::new(move |result| {
                reply_tx.send(result).ok();
            }),
        })
    }
}

/// Offers the viewer-control operations as tools, and queues every call for the UI thread.
pub struct ViewerToolbox {
    calls_tx: crossbeam::channel::Sender<QueuedCall>,
    waker: UiWaker,

    /// Built once: every tool, as the service describes it.
    tools: Vec<ToolDefinition>,
}

impl ViewerToolbox {
    /// Calls go to `calls_tx`. `waker` is woken for each, so the viewer runs it promptly.
    pub fn new(calls_tx: crossbeam::channel::Sender<QueuedCall>, waker: UiWaker) -> Arc<Self> {
        Arc::new(Self {
            calls_tx,
            waker,
            tools: re_viewer_control_tools::tools(
                SCREENSHOT_DELIVERY,
                Some(&CommandKind::all().map(CommandKind::id).collect::<Vec<_>>()),
            ),
        })
    }

    /// Queues a call of the operation `operation`, and returns where its result will arrive.
    fn send(
        &self,
        operation: &str,
        arguments: Map<String, Value>,
    ) -> Result<futures::channel::oneshot::Receiver<ViewerControlResult>, ViewerToolError> {
        let request =
            re_viewer_control_tools::build_request(operation, Some(arguments), SCREENSHOT_DELIVERY)
                .map_err(ViewerToolError::InvalidRequest)?;

        let (reply_tx, reply_rx) = futures::channel::oneshot::channel();
        let call = QueuedCall { request, reply_tx };
        self.calls_tx.try_send(call).map_err(|err| match err {
            crossbeam::channel::TrySendError::Full(_) => ViewerToolError::Busy,
            crossbeam::channel::TrySendError::Disconnected(_) => ViewerToolError::Stopped,
        })?;
        self.waker.wake();
        Ok(reply_rx)
    }
}

impl AgentToolbox for ViewerToolbox {
    fn definitions(&self) -> Vec<ToolDefinition> {
        self.tools
            .iter()
            .map(|tool| ToolDefinition {
                name: format!("{TOOL_NAME_PREFIX}{}", tool.name),
                description: tool.description.clone(),
                input_schema: tool.input_schema.clone(),
                effect: tool.effect,
                open_world: tool.open_world,
            })
            .collect()
    }

    fn requires_approval(&self, name: &str, arguments: &Map<String, Value>) -> bool {
        // An agent harness's `rerun mcp` serves the catalog tools too, and asks the panel about
        // them.
        if let Some(tool) = re_catalog_tools::CatalogTool::from_name(name) {
            return tool.requires_approval();
        }
        let operation = name
            .strip_prefix(TOOL_NAME_PREFIX)
            .and_then(Operation::from_name);
        if operation == Some(Operation::RunCommand) {
            // A command needs approval only if the user cannot easily undo it. An unknown command
            // fails in the viewer anyway, but asking costs nothing.
            return arguments
                .get("id")
                .and_then(Value::as_str)
                .and_then(CommandKind::from_id)
                .is_none_or(|command| !command.is_easily_undone());
        }
        operation.is_none_or(|operation| {
            re_viewer_control_tools::call_effect(operation, arguments).requires_approval()
        })
    }

    fn mcp_server_name(&self) -> Option<&str> {
        Some(crate::MCP_SERVER_NAME)
    }

    fn call(
        &self,
        name: &str,
        arguments: Map<String, Value>,
    ) -> BoxFuture<'static, Result<Vec<ToolOutput>, Box<dyn std::error::Error + Send + Sync>>> {
        let Some(operation) = name.strip_prefix(TOOL_NAME_PREFIX).map(str::to_owned) else {
            let err = ViewerToolError::UnknownTool {
                name: name.to_owned(),
            };
            return Box::pin(std::future::ready(Err(err.into())));
        };
        let name = name.to_owned();
        let answer = self.send(&operation, arguments);
        Box::pin(async move {
            // The viewer answers from the UI thread, which may stop running (a minimized window,
            // a hidden tab), so the agent gets an error it can recover from instead of waiting.
            let deadline = std::pin::pin!(re_async::sleep(re_log_channel::VIEWER_CONTROL_TIMEOUT));
            let answer = match futures::future::select(answer?, deadline).await {
                futures::future::Either::Left((answer, _)) => answer,
                futures::future::Either::Right(((), _)) => {
                    return Err(ViewerToolError::TimedOut { name }.into());
                }
            };
            let response = answer
                .map_err(
                    |futures::channel::oneshot::Canceled| ViewerToolError::Dropped {
                        name: name.clone(),
                    },
                )?
                .map_err(|err| ViewerToolError::Failed {
                    name: name.clone(),
                    message: err.message,
                })?;
            if let Some(viewer_control_response::Kind::SaveScreenshot(screenshot)) = &response.kind
                && let Some(png) = &screenshot.png
            {
                return Ok(vec![ToolOutput::Image {
                    bytes: png.as_slice().into(),
                    mime_type: re_media_type::MediaType::PNG,
                }]);
            }
            let json = re_viewer_control_tools::response_json(&operation, &response)
                .map_err(|source| ViewerToolError::InvalidResponse { name, source })?;
            Ok(vec![ToolOutput::Text(json.to_string())])
        })
    }
}

#[cfg(test)]
mod tests {
    use re_ui::UICommand;
    use re_viewer_context::RecordingCommandKind;

    use super::*;

    #[test]
    fn only_commands_the_user_cannot_easily_undo_need_approval() {
        let (calls_tx, _calls_rx) = crossbeam::channel::bounded(MAX_WAITING_CALLS);
        let toolbox = ViewerToolbox::new(calls_tx, UiWaker::noop());
        let needs_approval = |id: String| {
            let arguments = Map::from_iter([("id".to_owned(), Value::from(id))]);
            toolbox.requires_approval(
                &format!("{TOOL_NAME_PREFIX}{}", Operation::RunCommand.name()),
                &arguments,
            )
        };

        assert!(!needs_approval(
            CommandKind::Ui(UICommand::ToggleBlueprintPanel).id()
        ));
        assert!(needs_approval(
            CommandKind::Recording(RecordingCommandKind::Close).id()
        ));
        assert!(needs_approval(
            CommandKind::Ui(UICommand::ImportFileIntoCurrentRecording).id()
        ));
        assert!(needs_approval("ui.no_such_command".to_owned()));

        assert!(
            !toolbox.requires_approval(&format!("{TOOL_NAME_PREFIX}set_location"), &Map::new())
        );
    }

    #[test]
    fn read_only_catalog_tools_need_no_approval() {
        let (calls_tx, _calls_rx) = crossbeam::channel::bounded(MAX_WAITING_CALLS);
        let toolbox = ViewerToolbox::new(calls_tx, UiWaker::noop());
        assert!(!toolbox.requires_approval("catalog_list_entries", &Map::new()));
        assert!(toolbox.requires_approval("catalog_connect", &Map::new()));
        assert!(toolbox.requires_approval("some_other_tool", &Map::new()));
    }

    #[test]
    fn calls_the_agent_stopped_waiting_for_do_not_run() {
        let (calls_tx, calls_rx) = calls_channel();
        let toolbox = ViewerToolbox::new(calls_tx, UiWaker::noop());

        let _waiting = toolbox.send("get_state", Map::new());
        let timed_out = toolbox.send("get_state", Map::new());
        drop(timed_out);

        let calls = calls_rx
            .try_iter()
            .filter_map(QueuedCall::into_call)
            .count();
        assert_eq!(calls, 1);
    }

    #[test]
    fn run_command_tool() {
        let (calls_tx, _calls_rx) = calls_channel();
        let toolbox = ViewerToolbox::new(calls_tx, UiWaker::noop());

        let ToolDefinition {
            name: _,
            description,
            mut input_schema,
            effect: _,
            open_world: _,
        } = toolbox
            .definitions()
            .into_iter()
            .find(|tool| tool.name == format!("{TOOL_NAME_PREFIX}{}", Operation::RunCommand.name()))
            .expect("the run_command tool");

        // The same snapshot for debug and release builds.
        cfg_select! {
            debug_assertions => {
                let ids = input_schema["properties"]["id"]["enum"]
                    .as_array_mut()
                    .expect("the listed command ids");
                ids.retain(|id| {
                    id.as_str()
                        .and_then(CommandKind::from_id)
                        .is_some_and(|kind| !kind.is_debug_only())
                });
            }
            _ => {}
        }

        let schema = serde_json::to_string_pretty(&input_schema).expect("a JSON object");
        insta::assert_snapshot!(format!("{description}\n\n{schema}"));
    }

    #[test]
    fn screenshots_cannot_be_written_to_disk() {
        let (calls_tx, calls_rx) = calls_channel();
        let toolbox = ViewerToolbox::new(calls_tx, UiWaker::noop());

        let schema = toolbox
            .definitions()
            .into_iter()
            .find(|tool| tool.name == "viewer_save_screenshot")
            .expect("the screenshot tool")
            .input_schema;
        assert!(schema["properties"].get("file_path").is_none());

        let arguments = Map::from_iter([(
            "file_path".to_owned(),
            Value::String("/tmp/a.png".to_owned()),
        )]);
        assert!(toolbox.send("save_screenshot", arguments).is_err());
        assert!(
            calls_rx.try_recv().is_err(),
            "nothing must reach the viewer"
        );
    }
}
