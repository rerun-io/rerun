//! The agent tool surface for `ViewerControlService`, derived from the protobuf descriptors.
//!
//! Independent of how the tools reach the agent, e.g. over MCP (`re_rerun_mcp`).
//!
//! Every operation of the service is a variant of `ViewerControlRequest.kind`, so the tool list,
//! the input schemas, and the descriptions an agent reads can all come from the descriptor set
//! rather than being restated in Rust. Adding an operation to `viewer_control.proto` adds a tool.
//!
//! The descriptor set retains `SourceCodeInfo`, which is where the descriptions come from:
//! the `.proto` comments are the agent-facing documentation.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use prost::Message as _;
use prost_reflect::{
    DeserializeOptions, DynamicMessage, FieldDescriptor, Kind, MessageDescriptor, OneofDescriptor,
};
use serde_json::{Map, Value, json};

use re_agent_tools::{ToolDefinition, ToolEffect};
use re_protos::viewer_control::v1alpha1::{
    BlueprintUpdateMode, ViewerControlRequest, ViewerControlResponse,
};

mod operation;

pub use self::operation::Operation;

/// Prefix on the name of every viewer-control tool an agent sees, as in `viewer_get_state`.
///
/// The same for every agent, however it reaches the viewer, so instructions and transcripts read
/// alike, and so these tools stand apart from any others the agent has.
pub const TOOL_NAME_PREFIX: &str = "viewer_";

/// Fully-qualified name of the request envelope whose `oneof` defines the operations.
///
/// Taken from the generated type rather than spelled out, so moving the proto to another package
/// cannot silently empty the tool list.
fn request_envelope() -> String {
    <ViewerControlRequest as prost::Name>::full_name()
}

/// Name of the `oneof` inside the request envelope.
const OPERATION_ONEOF: &str = "kind";

/// Fully-qualified names of the `oneof`s a caller may leave unset, which the viewer then fills in.
///
/// A `.proto` cannot mark a `oneof` as omittable, so this list does.
const OMITTABLE_ONEOFS: &[&str] = &[
    "rerun.viewer_control.v1alpha1.GetBlueprintRequest.target",
    "rerun.viewer_control.v1alpha1.SetBlueprintRequest.target",
];

/// Where `save_screenshot` writes the image, when it is given one.
const SCREENSHOT_FILE_PATH: &str = "file_path";

/// How `save_screenshot` hands the image to the agent, which decides whether it takes a
/// `file_path`.
///
/// Both work on any agent that can see images. They differ in whether the image reaches the model
/// as an image or as text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenshotDelivery {
    /// The agent must pass a `file_path`, and the viewer writes the image there. For a web viewer,
    /// which cannot write files, `re_rerun_mcp` writes it.
    ///
    /// For coding agents that reach the viewer over MCP (`re_rerun_mcp`). That server returns
    /// every response as JSON text, where a PNG would be a base64 string that fills the context
    /// window. With a path, the agent opens the file only if it needs to, with its own
    /// file-reading tool, which shows the model an image.
    File,

    /// The agent may not pass a `file_path`, and the PNG comes back in the tool result.
    ///
    /// For agents that call a model API directly, and send the PNG as an image block in the tool
    /// result, which the model sees as an image. They have no file-reading tool of their own, and
    /// in the web viewer there is no file system to write to.
    Inline,
}

/// The `id` description of `run_command` when its values are listed, which replaces the
/// `.proto` one that sends the agent to `list_commands` for them.
const RUN_COMMAND_ID_DESCRIPTION: &str = "Command id. \
    `list_commands` says which commands can run right now, and describes them.";

/// `max_size` for a screenshot request that sets none.
///
/// The proto leaves an unset `max_size` at full resolution, which on a large display is several
/// hundred kilobytes of image an agent reads back into its context. SDK callers keep that
/// default; only the agent surface changes it.
const DEFAULT_SCREENSHOT_MAX_SIZE: u64 = 1024;

/// Replaces the proto's description of `max_size` in the screenshot tool's schema.
const SCREENSHOT_MAX_SIZE_DESCRIPTION: &str = "Longest side of the saved image, in pixels. \
    A larger screenshot is scaled down to fit, keeping its aspect ratio. \
    Defaults to 1024. Pass 0 for full resolution.";

/// Replaces the proto's description of `file_path` when the tool requires it.
const SCREENSHOT_FILE_PATH_DESCRIPTION: &str = "Path at which the screenshot will be saved, \
    which picks the image format by its extension. Required. \
    This path is relative to the current working directory of the viewer process, \
    or of the MCP server for a web viewer. \
    Look at the saved image with a file-reading tool.";

/// Replaces the proto's description of the screenshot tool when it requires a `file_path`.
const SCREENSHOT_FILE_DESCRIPTION: &str = "Take a screenshot of the viewer, or of a single view \
    within it, and write it to the required `file_path`.\n\n\
    The screenshot is saved by the viewer process, so the path is resolved on the machine \
    running the viewer, not on the machine making the request. \
    The MCP server saves the screenshots of a web viewer instead.\n\n\
    Fails with `INVALID_ARGUMENT` if `view_id` is not a UUID, `NOT_FOUND` if no such view is \
    currently visible, `FAILED_PRECONDITION` if the view is too small to capture, and \
    `INTERNAL` if the capture itself or the PNG encoding failed. \
    Also fails if the image cannot be written to `file_path`.";

/// How deep to expand nested message fields before emitting an opaque object.
///
/// Guards against a message that transitively contains itself, which would otherwise recurse
/// forever while building the schema.
const MAX_SCHEMA_DEPTH: usize = 8;

/// The `oneof` that names the service's operations.
///
/// The descriptor set is compiled in alongside the generated types, so a missing envelope or
/// `oneof` means the two were built from different `.proto` files.
fn operation_oneof() -> OneofDescriptor {
    let envelope = re_protos::json::descriptor_pool()
        .get_message_by_name(&request_envelope())
        .unwrap_or_else(|| {
            panic!(
                "The built-in descriptor set has no `{}`",
                request_envelope()
            )
        });
    envelope
        .oneofs()
        .find(|oneof| oneof.name() == OPERATION_ONEOF)
        .unwrap_or_else(|| panic!("`{}` has no `{OPERATION_ONEOF}` oneof", request_envelope()))
}

/// Leading `.proto` comments, keyed by the descriptor path they document.
///
/// `prost_reflect` exposes each descriptor's `SourceCodeInfo` path but not the comment itself, so
/// we index the locations once and look them up by path.
static COMMENTS: LazyLock<HashMap<(String, Vec<i32>), String>> = LazyLock::new(|| {
    let mut comments = HashMap::default();
    for file in re_protos::json::descriptor_pool().files() {
        let file_name = file.name().to_owned();
        let Some(info) = file.file_descriptor_proto().source_code_info.as_ref() else {
            continue;
        };
        for location in &info.location {
            let Some(leading) = location.leading_comments.as_ref() else {
                continue;
            };
            let text = clean_comment(leading);
            if !text.is_empty() {
                comments.insert((file_name.clone(), location.path.clone()), text);
            }
        }
    }
    comments
});

/// Turn a raw leading comment into prose: `protoc` keeps the `//` stripped but the leading space
/// and the line breaks intact.
fn clean_comment(raw: &str) -> String {
    raw.lines()
        .map(|line| line.strip_prefix(' ').unwrap_or(line))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

/// The documentation attached to a field in its `.proto` file.
fn field_comment(field: &FieldDescriptor) -> Option<&'static str> {
    let file = field.parent_file().name().to_owned();
    COMMENTS
        .get(&(file, field.path().to_vec()))
        .map(String::as_str)
}

/// The documentation attached to a message in its `.proto` file.
fn message_comment(message: &MessageDescriptor) -> Option<&'static str> {
    let file = message.parent_file().name().to_owned();
    COMMENTS
        .get(&(file, message.path().to_vec()))
        .map(String::as_str)
}

/// Whether a caller must set this field.
///
/// Proto3 message fields always track presence, so presence alone says nothing. The `optional`
/// keyword does: it is the only way a `.proto` author marks a field as omittable, and a field in
/// a `oneof` or a repeated field is omittable by construction.
fn is_required(field: &FieldDescriptor) -> bool {
    !field.field_descriptor_proto().proto3_optional()
        && !field.is_list()
        && !field.is_map()
        && field.containing_oneof().is_none()
}

/// Whether this field is one arm of a `oneof` the author actually wrote.
///
/// Proto3 `optional` is implemented as a synthetic one-arm `oneof`, which carries none of the
/// mutual exclusion a written `oneof` does.
fn in_real_oneof(field: &FieldDescriptor) -> bool {
    field
        .containing_oneof()
        .is_some_and(|oneof| !oneof.is_synthetic())
}

/// The `oneof`s an author wrote in this message, skipping the synthetic proto3 `optional` ones.
fn real_oneofs(message: &MessageDescriptor) -> impl Iterator<Item = OneofDescriptor> + '_ {
    message.oneofs().filter(|oneof| !oneof.is_synthetic())
}

/// The keywords that the Anthropic and `OpenAI` APIs reject at the top level of a tool's input
/// schema, failing every request that offers the tool. They are fine nested inside a property.
///
/// Agents such as `OpenCode` pass MCP tool schemas through to the model API unchanged.
const TOP_LEVEL_SCHEMA_COMBINATORS: [&str; 3] = ["allOf", "anyOf", "oneOf"];

/// Whether a caller may leave this `oneof` unset.
fn is_omittable(oneof: &OneofDescriptor) -> bool {
    OMITTABLE_ONEOFS.contains(&oneof.full_name())
}

/// One JSON Schema branch per arm of a `oneof`.
///
/// `oneOf` demands that exactly one branch match, so listing each arm as its own `required` is
/// enough: no arm set matches nothing, and two arms set match two branches. An omittable `oneof`
/// gets one more branch that matches when no arm is set.
fn oneof_branches(oneof: &OneofDescriptor) -> Value {
    let mut branches: Vec<Value> = oneof
        .fields()
        .map(|field| json!({ "required": [field.name()] }))
        .collect();
    if is_omittable(oneof) {
        branches.push(json!({ "not": { "anyOf": branches.clone() } }));
    }
    json!(branches)
}

/// JSON Schema for one field's value, ignoring whether it repeats.
fn scalar_schema(field: &FieldDescriptor, visiting: &mut HashSet<String>, depth: usize) -> Value {
    match field.kind() {
        Kind::Double | Kind::Float => json!({ "type": "number" }),
        // Unsigned on the wire, so say so: the deserializer rejects a negative anyway, and a
        // schema that allows one just invites a failed call.
        Kind::Uint32 | Kind::Fixed32 => {
            json!({ "type": "integer", "minimum": 0 })
        }
        Kind::Int32 | Kind::Sint32 | Kind::Sfixed32 => json!({ "type": "integer" }),
        // ProtoJSON accepts numeric inputs as well as the decimal strings returned in responses.
        Kind::Uint64 | Kind::Fixed64 => json!({
            "type": ["string", "integer"], "pattern": "^[0-9]+$", "minimum": 0
        }),
        Kind::Int64 | Kind::Sint64 | Kind::Sfixed64 => json!({
            "type": ["string", "integer"], "pattern": "^-?[0-9]+$"
        }),
        Kind::Bool if in_real_oneof(field) => json!({ "type": "boolean", "enum": [true] }),
        Kind::Bool => json!({ "type": "boolean" }),
        Kind::String => json!({ "type": "string" }),
        // Canonical protobuf JSON carries `bytes` as base64.
        Kind::Bytes => json!({ "type": "string", "contentEncoding": "base64" }),
        Kind::Enum(descriptor) => {
            let values: Vec<String> = descriptor
                .values()
                .map(|value| value.name().to_owned())
                .collect();
            json!({ "type": "string", "enum": values })
        }
        Kind::Message(descriptor) => message_schema(&descriptor, visiting, depth),
    }
}

/// JSON Schema for a message, expanding its fields.
fn message_schema(
    message: &MessageDescriptor,
    visiting: &mut HashSet<String>,
    depth: usize,
) -> Value {
    let name = message.full_name().to_owned();
    if depth >= MAX_SCHEMA_DEPTH || !visiting.insert(name.clone()) {
        // Self-referential or too deep to be worth spelling out.
        return json!({ "type": "object" });
    }

    let mut properties = Map::new();
    let mut required = Vec::new();
    for field in message.fields() {
        let mut schema = scalar_schema(&field, visiting, depth + 1);
        if field.is_list() {
            schema = json!({ "type": "array", "items": schema });
        }
        if let Some(comment) = field_comment(&field)
            && let Some(object) = schema.as_object_mut()
        {
            object.insert("description".to_owned(), json!(comment));
        }
        if is_required(&field) {
            required.push(field.name().to_owned());
        }
        properties.insert(field.name().to_owned(), schema);
    }

    visiting.remove(&name);

    let mut schema = json!({
        "type": "object",
        "properties": properties,
    });
    if !required.is_empty()
        && let Some(object) = schema.as_object_mut()
    {
        object.insert("required".to_owned(), json!(required));
    }
    // A `oneof` is an enum: exactly one arm. `oneOf` says so to a client that validates, and the
    // sentence says so to one that only reads.
    let oneofs: Vec<OneofDescriptor> = real_oneofs(message).collect();
    let mut branches: Vec<Value> = oneofs.iter().map(oneof_branches).collect();
    if let Some(object) = schema.as_object_mut() {
        match branches.len() {
            0 => {}
            // One `oneof` fits in the object itself; several would collide on the `oneOf` key.
            1 => {
                object.insert("oneOf".to_owned(), branches.swap_remove(0));
            }
            _ => {
                let all_of: Vec<Value> = branches
                    .into_iter()
                    .map(|branch| json!({ "oneOf": branch }))
                    .collect();
                object.insert("allOf".to_owned(), json!(all_of));
            }
        }
    }
    let exclusive: Vec<String> = oneofs
        .iter()
        .map(|oneof| {
            let arms: Vec<String> = oneof
                .fields()
                .map(|field| field.name().to_owned())
                .collect();
            if is_omittable(oneof) {
                format!("At most one of `{}` may be set.", arms.join("`, `"))
            } else {
                format!("Exactly one of `{}` must be set.", arms.join("`, `"))
            }
        })
        .collect();

    let description = match (message_comment(message), exclusive.is_empty()) {
        (None, true) => None,
        (None, false) => Some(exclusive.join(" ")),
        (Some(comment), true) => Some(comment.to_owned()),
        (Some(comment), false) => Some(format!("{comment}\n\n{}", exclusive.join(" "))),
    };
    if let Some(description) = description
        && let Some(object) = schema.as_object_mut()
    {
        object.insert("description".to_owned(), json!(description));
    }
    schema
}

/// The tools this service offers, one per operation, in `.proto` order.
///
/// `command_ids` are every command the viewer can run, available right now or not, in any order.
/// With them, `run_command` lists them as the values of its `id`, so an agent that has loaded the
/// tool knows what it can run without calling `list_commands` first.
pub fn tools(
    screenshot: ScreenshotDelivery,
    command_ids: Option<&[String]>,
) -> Vec<ToolDefinition> {
    operation_oneof()
        .fields()
        .filter_map(|field| {
            let operation = Operation::from_name(field.name());
            re_log::debug_assert!(
                operation.is_some(),
                "`{}` is missing from `Operation`",
                field.name()
            );
            Some((operation?, field))
        })
        .map(|(operation, field)| {
            let Kind::Message(request) = field.kind() else {
                // Every operation is a message; a scalar here would be a `.proto` mistake.
                re_log::debug_assert!(
                    false,
                    "operation `{}` is not a message, so it cannot carry a request",
                    field.name()
                );
                return ToolDefinition {
                    name: field.name().to_owned(),
                    description: "Unsupported operation".to_owned(),
                    input_schema: Map::new(),
                    effect: ToolEffect::Destructive,
                    open_world: true,
                };
            };

            let description = field_comment(&field).map_or_else(
                || format!("The `{}` viewer-control operation.", field.name()),
                ToOwned::to_owned,
            );

            let mut visiting = HashSet::default();
            let schema = message_schema(&request, &mut visiting, 0);
            let mut schema = schema.as_object().cloned().unwrap_or_default();
            if operation == Operation::SetBlueprint
                && let Some(mode) = schema
                    .get_mut("properties")
                    .and_then(|properties| properties.get_mut("mode"))
                    .and_then(Value::as_object_mut)
            {
                mode.insert("enum".to_owned(), json!(["full", "partial"]));
                mode.insert("default".to_owned(), json!("full"));
            }
            if operation == Operation::RunCommand
                && let Some(command_ids) = command_ids
                && let Some(id) = schema
                    .get_mut("properties")
                    .and_then(|properties| properties.get_mut("id"))
                    .and_then(Value::as_object_mut)
            {
                let mut command_ids = command_ids.to_vec();
                command_ids.sort();
                id.insert("enum".to_owned(), json!(command_ids));
                id.insert("description".to_owned(), json!(RUN_COMMAND_ID_DESCRIPTION));
            }
            if operation == Operation::SaveScreenshot {
                screenshot_schema(&mut schema, screenshot);
            }
            // The description still names the exclusive arms, and `build_request` enforces them.
            for keyword in TOP_LEVEL_SCHEMA_COMBINATORS {
                schema.remove(keyword);
            }

            let description = if operation == Operation::SaveScreenshot
                && screenshot == ScreenshotDelivery::File
            {
                SCREENSHOT_FILE_DESCRIPTION.to_owned()
            } else {
                description
            };

            ToolDefinition {
                name: field.name().to_owned(),
                description,
                input_schema: schema,
                effect: operation.effect(screenshot),
                open_world: operation.may_be_open_world(),
            }
        })
        .collect()
}

/// What one call of `operation` with `arguments` can change.
///
/// Can differ from the tool's [`ToolDefinition::effect`]: `save_screenshot` given a `file_path`
/// writes a file, whichever [`ScreenshotDelivery`] the tool was described with.
pub fn call_effect(operation: Operation, arguments: &Map<String, Value>) -> ToolEffect {
    let screenshot = if has_screenshot_file_path(arguments) {
        ScreenshotDelivery::File
    } else {
        ScreenshotDelivery::Inline
    };
    operation.effect(screenshot)
}

/// Adjusts the screenshot tool's schema: the `max_size` default this crate applies, and the
/// `file_path` that `screenshot` requires or removes.
fn screenshot_schema(schema: &mut Map<String, Value>, screenshot: ScreenshotDelivery) {
    if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        if let Some(max_size) = properties
            .get_mut("max_size")
            .and_then(Value::as_object_mut)
        {
            max_size.insert(
                "description".to_owned(),
                json!(SCREENSHOT_MAX_SIZE_DESCRIPTION),
            );
        }
        match screenshot {
            ScreenshotDelivery::Inline => {
                properties.remove(SCREENSHOT_FILE_PATH);
            }
            ScreenshotDelivery::File => {
                if let Some(file_path) = properties
                    .get_mut(SCREENSHOT_FILE_PATH)
                    .and_then(Value::as_object_mut)
                {
                    file_path.insert(
                        "description".to_owned(),
                        json!(SCREENSHOT_FILE_PATH_DESCRIPTION),
                    );
                }
            }
        }
    }
    if screenshot == ScreenshotDelivery::File {
        // Where the schema generator puts `required`: just before the description.
        let index = schema
            .keys()
            .position(|key| key == "description")
            .unwrap_or(schema.len());
        schema.shift_insert(index, "required".to_owned(), json!([SCREENSHOT_FILE_PATH]));
    }
}

/// Why [`build_request`] could not turn an agent's arguments into a request.
#[derive(Debug, thiserror::Error)]
pub enum BuildRequestError {
    /// No operation has this name.
    #[error("unknown operation `{name}`")]
    UnknownOperation {
        /// The requested operation.
        name: String,
    },

    /// The operation's oneof arm is not a message.
    #[error("operation `{name}` has no request message")]
    NoRequestMessage {
        /// The requested operation.
        name: String,
    },

    /// The arguments break a rule the schema advertises.
    #[error("invalid arguments for `{name}`: {source}")]
    InvalidArguments {
        /// The requested operation.
        name: String,

        /// What is wrong with the arguments.
        source: ArgumentsError,
    },

    /// The arguments do not deserialize into the request message.
    #[error("invalid arguments for `{name}`: {source}")]
    Deserialize {
        /// The requested operation.
        name: String,

        /// Why deserialization failed.
        source: serde_json::Error,
    },

    /// The descriptor pool lacks the request envelope.
    #[error("missing descriptor for `{message_name}`")]
    MissingDescriptor {
        /// Full name of the missing message.
        message_name: String,
    },

    /// The dynamic envelope does not decode into the generated type.
    #[error("failed to build the request envelope for `{name}`: {source}")]
    Envelope {
        /// The requested operation.
        name: String,

        /// Why decoding failed.
        source: prost::DecodeError,
    },
}

/// What is wrong with the arguments of an operation.
#[derive(Debug, thiserror::Error)]
pub enum ArgumentsError {
    /// File delivery needs a path to write the screenshot to.
    #[error("missing required field `{SCREENSHOT_FILE_PATH}`")]
    MissingScreenshotFilePath,

    /// Inline delivery returns the image, so it takes no path.
    #[error("`{SCREENSHOT_FILE_PATH}` is not taken here, the image comes back in the result")]
    UnexpectedScreenshotFilePath,

    /// The blueprint update mode is not one of the short names.
    #[error("mode must be `full` or `partial`")]
    InvalidBlueprintMode,

    /// A `oneof` has the wrong number of arms set.
    #[error(
        "`{oneof}` takes {} of `{}`, but {}",
        if *.omittable { "at most one" } else { "exactly one" },
        .arms.join("`, `"),
        if .set.is_empty() { "none were set".to_owned() } else { format!("`{}` were set", .set.join("`, `")) }
    )]
    OneofArms {
        /// Path of the `oneof`.
        oneof: String,

        /// Whether the `oneof` may be left unset.
        omittable: bool,

        /// All arms of the `oneof`.
        arms: Vec<String>,

        /// The arms that were set.
        set: Vec<String>,
    },

    /// A required field is absent or null.
    #[error("missing required field `{field}`")]
    MissingRequiredField {
        /// Path of the field.
        field: String,
    },
}

/// Why [`response_json`] could not render a response.
#[derive(Debug, thiserror::Error)]
pub enum ResponseJsonError {
    /// The response belongs to another operation.
    #[error("expected a `{expected}` response, got `{actual}`")]
    UnexpectedKind {
        /// The operation that was called.
        expected: String,

        /// The operation the response belongs to.
        actual: String,
    },

    /// The response could not be converted to JSON.
    #[error("{source}")]
    Json {
        /// Why conversion failed.
        source: re_protos::json::JsonError,
    },
}

/// Whether `name` is one of the generated operations.
pub fn is_operation(name: &str) -> bool {
    Operation::from_name(name).is_some()
}

/// Build the request envelope for `name` from the JSON arguments an agent sent.
///
/// The arguments are parsed against the operation's own descriptor, so the `.proto` is what
/// validates them, and the result is re-encoded into the generated type the gRPC client wants.
pub fn build_request(
    name: &str,
    arguments: Option<Map<String, Value>>,
    screenshot: ScreenshotDelivery,
) -> Result<ViewerControlRequest, BuildRequestError> {
    let unknown_operation = || BuildRequestError::UnknownOperation {
        name: name.to_owned(),
    };
    let operation = Operation::from_name(name).ok_or_else(unknown_operation)?;
    let field = operation_oneof()
        .fields()
        .find(|field| field.name() == name)
        .ok_or_else(unknown_operation)?;
    let invalid_arguments = |source| BuildRequestError::InvalidArguments {
        name: name.to_owned(),
        source,
    };
    let Kind::Message(request_descriptor) = field.kind() else {
        return Err(BuildRequestError::NoRequestMessage {
            name: name.to_owned(),
        });
    };

    let mut arguments = arguments.unwrap_or_default();
    if operation == Operation::SaveScreenshot {
        match (screenshot, has_screenshot_file_path(&arguments)) {
            (ScreenshotDelivery::File, false) => {
                return Err(invalid_arguments(ArgumentsError::MissingScreenshotFilePath));
            }
            (ScreenshotDelivery::Inline, true) => {
                return Err(invalid_arguments(
                    ArgumentsError::UnexpectedScreenshotFilePath,
                ));
            }
            (ScreenshotDelivery::File, true) | (ScreenshotDelivery::Inline, false) => {}
        }
        default_screenshot_max_size(&mut arguments);
    }
    if operation == Operation::SetBlueprint
        && let Some(value) = arguments.get_mut("mode")
    {
        // Agents use short mode names; the protobuf decoder requires the wire enum names.
        let mode = match value.as_str() {
            Some("full") => Some(BlueprintUpdateMode::Full),
            Some("partial") => Some(BlueprintUpdateMode::Partial),
            _ if value.is_null() => None,
            _ => {
                return Err(invalid_arguments(ArgumentsError::InvalidBlueprintMode));
            }
        };
        if let Some(mode) = mode {
            *value = json!(mode.as_str_name());
        }
    }
    let arguments = Value::Object(arguments);

    // Protobuf has no required fields, so the `required` and `oneOf` the schema advertises would
    // otherwise go unchecked: an omitted `time` would become 0 and move the cursor to the start
    // of the recording rather than failing.
    validate(&request_descriptor, &arguments, "", 0).map_err(invalid_arguments)?;

    // A field we do not recognize is a typo, or a call written against an older surface. Dropping
    // it silently would turn `{"target": "all"}` into an empty request, which closes the current
    // recording rather than every one of them.
    let options = DeserializeOptions::new().deny_unknown_fields(true);
    let request =
        DynamicMessage::deserialize_with_options(request_descriptor, &arguments, &options)
            .map_err(|source| BuildRequestError::Deserialize {
                name: name.to_owned(),
                source,
            })?;

    let envelope_descriptor = re_protos::json::descriptor_pool()
        .get_message_by_name(&request_envelope())
        .ok_or_else(|| BuildRequestError::MissingDescriptor {
            message_name: request_envelope(),
        })?;
    let mut envelope = DynamicMessage::new(envelope_descriptor);
    envelope.set_field(&field, prost_reflect::Value::Message(request));

    ViewerControlRequest::decode(envelope.encode_to_vec().as_slice()).map_err(|source| {
        BuildRequestError::Envelope {
            name: name.to_owned(),
            source,
        }
    })
}

/// Whether `save_screenshot` `arguments` name a file to write the image to.
///
/// Protobuf JSON accepts both the field name and its camel-case JSON name, so both are checked.
fn has_screenshot_file_path(arguments: &Map<String, Value>) -> bool {
    [SCREENSHOT_FILE_PATH, "filePath"]
        .into_iter()
        .any(|key| arguments.get(key).is_some_and(|value| !value.is_null()))
}

/// Apply [`DEFAULT_SCREENSHOT_MAX_SIZE`] when `max_size` is unset, and turn an explicit 0 into
/// the proto's "unset", which means full resolution.
///
/// Protobuf JSON accepts both the field name and its camel-case JSON name, so both are checked.
fn default_screenshot_max_size(arguments: &mut Map<String, Value>) {
    let key = ["max_size", "maxSize"]
        .into_iter()
        .find(|key| arguments.get(*key).is_some_and(|value| !value.is_null()));
    match key {
        None => {
            arguments.insert("max_size".to_owned(), json!(DEFAULT_SCREENSHOT_MAX_SIZE));
        }
        Some(key) if arguments.get(key).and_then(Value::as_u64) == Some(0) => {
            arguments.remove(key);
        }
        Some(_) => {}
    }
}

/// Check the arguments against what the generated schema promises: every `required` field is
/// present, and every `oneof` has exactly one arm set.
///
/// An explicit `null` counts as absent: canonical protobuf JSON reads it as "clear this field",
/// which is the very omission the check is here to catch.
///
/// Recurses into set message fields, so a present-but-empty submessage is rejected too. Type
/// errors are left to the deserializer, which reports them better.
///
/// `field_prefix` is put before each field name in the errors: empty for the top-level message,
/// and the names of the enclosing fields, each followed by a `.`, for a nested one.
fn validate(
    message: &MessageDescriptor,
    value: &Value,
    field_prefix: &str,
    depth: usize,
) -> Result<(), ArgumentsError> {
    if depth >= MAX_SCHEMA_DEPTH {
        return Ok(());
    }
    let Value::Object(fields) = value else {
        return Ok(());
    };

    let present = |field: &FieldDescriptor| fields.get(field.name()).filter(|v| !v.is_null());

    for oneof in real_oneofs(message) {
        let set: Vec<String> = oneof
            .fields()
            .filter(|field| present(field).is_some())
            .map(|field| field.name().to_owned())
            .collect();
        let arms: Vec<String> = oneof
            .fields()
            .map(|field| field.name().to_owned())
            .collect();
        if set.is_empty() && is_omittable(&oneof) {
            continue;
        }
        if set.len() != 1 {
            return Err(ArgumentsError::OneofArms {
                oneof: format!("{field_prefix}{}", oneof.name()),
                omittable: is_omittable(&oneof),
                arms,
                set,
            });
        }
    }

    for field in message.fields() {
        let child = present(&field);
        if is_required(&field) && child.is_none() {
            return Err(ArgumentsError::MissingRequiredField {
                field: format!("{field_prefix}{}", field.name()),
            });
        }
        if let (Kind::Message(nested), Some(child)) = (field.kind(), child)
            && !field.is_list()
            && !field.is_map()
        {
            validate(
                &nested,
                child,
                &format!("{field_prefix}{}.", field.name()),
                depth + 1,
            )?;
        }
    }
    Ok(())
}

/// Render a response envelope as the JSON an agent sees, unwrapping the operation's variant.
///
/// The envelope adds one level of nesting that only repeats the tool's own name, so we drop it.
pub fn response_json(
    operation: &str,
    response: &ViewerControlResponse,
) -> Result<Value, ResponseJsonError> {
    // The service promises the response variant matches the request. Unwrapping whatever arrived
    // would let a mismatched peer pass another operation's payload off as this one's result.
    let actual = response.kind_name();
    if actual != operation {
        return Err(ResponseJsonError::UnexpectedKind {
            expected: operation.to_owned(),
            actual: actual.to_owned(),
        });
    }

    let envelope = re_protos::json::to_json_value(response)
        .map_err(|source| ResponseJsonError::Json { source })?;

    let Value::Object(mut fields) = envelope else {
        return Ok(envelope);
    };
    match fields.len() {
        // An operation whose response carries nothing at all.
        0 => Ok(json!({})),
        1 => Ok(fields
            .values_mut()
            .next()
            .map(Value::take)
            .unwrap_or_else(|| json!({}))),
        _ => Ok(Value::Object(fields)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screenshot_written_to_a_file_needs_approval() {
        let tool_effect = |screenshot| {
            tools(screenshot, None)
                .into_iter()
                .find(|tool| tool.name == Operation::SaveScreenshot.name())
                .map(|tool| tool.effect)
        };
        assert_eq!(
            tool_effect(ScreenshotDelivery::Inline),
            Some(ToolEffect::ReadOnly)
        );
        assert_eq!(
            tool_effect(ScreenshotDelivery::File),
            Some(ToolEffect::Destructive)
        );

        assert_eq!(
            call_effect(Operation::SaveScreenshot, &Map::new()),
            ToolEffect::ReadOnly
        );
        for key in [SCREENSHOT_FILE_PATH, "filePath"] {
            let to_file = Map::from_iter([(key.to_owned(), Value::from("/tmp/screenshot.png"))]);
            assert_eq!(
                call_effect(Operation::SaveScreenshot, &to_file),
                ToolEffect::Destructive,
                "{key}"
            );
        }
    }

    #[test]
    fn run_command_lists_known_command_ids() {
        let run_command_id = |command_ids: Option<&[String]>| {
            tools(ScreenshotDelivery::File, command_ids)
                .into_iter()
                .find(|tool| tool.name == Operation::RunCommand.name())
                .map(|tool| tool.input_schema["properties"]["id"].clone())
        };

        let ids = [
            "ui.quit".to_owned(),
            "recording.toggle_play_pause".to_owned(),
        ];
        let listed = run_command_id(Some(&ids)).unwrap();
        assert_eq!(
            listed["enum"],
            json!(["recording.toggle_play_pause", "ui.quit"]),
            "sorted, whatever order the caller lists them in"
        );

        let unknown = run_command_id(None).unwrap();
        assert_eq!(unknown.get("enum"), None);
    }

    #[test]
    fn changing_settings_needs_approval_but_reading_them_does_not() {
        assert_eq!(
            call_effect(Operation::GetSettings, &Map::new()),
            ToolEffect::ReadOnly
        );
        assert_eq!(
            call_effect(Operation::SetSettings, &Map::new()),
            ToolEffect::Destructive
        );
    }

    /// Checks the public mode names, the omitted default, and rejection of invalid modes.
    #[test]
    fn blueprint_update_modes_use_full_and_partial() {
        use re_protos::viewer_control::v1alpha1::viewer_control_request;

        // Advertise the short names rather than the protobuf enum names.
        let tool = tools(ScreenshotDelivery::File, None)
            .into_iter()
            .find(|tool| tool.name == Operation::SetBlueprint.name())
            .unwrap();
        assert_eq!(
            tool.input_schema["properties"]["mode"]["enum"],
            json!(["full", "partial"])
        );
        assert_eq!(tool.input_schema["properties"]["mode"]["default"], "full");

        // Translate explicit modes, leaving an omitted mode for the viewer to default.
        for (input, expected) in [
            (None, None),
            (Some("full"), Some(BlueprintUpdateMode::Full as i32)),
            (Some("partial"), Some(BlueprintUpdateMode::Partial as i32)),
        ] {
            let mut args = json!({"recording": {}, "json": "{}"})
                .as_object()
                .unwrap()
                .clone();
            if let Some(input) = input {
                args.insert("mode".to_owned(), json!(input));
            }
            let request = build_request(
                Operation::SetBlueprint.name(),
                Some(args),
                ScreenshotDelivery::File,
            )
            .unwrap();
            let Some(viewer_control_request::Kind::SetBlueprint(request)) = request.kind else {
                panic!("wrong request kind");
            };
            assert_eq!(request.mode, expected);
        }
        // Reject unsupported names and types instead of silently choosing full replacement.
        for invalid in [json!("patch"), json!("FULL"), json!(2), json!(true)] {
            let args = json!({"recording": {}, "json": "{}", "mode": invalid});
            assert!(
                build_request(
                    Operation::SetBlueprint.name(),
                    args.as_object().cloned(),
                    ScreenshotDelivery::File,
                )
                .is_err()
            );
        }
    }

    #[test]
    fn offers_one_tool_per_visible_operation() {
        let names: Vec<String> = tools(ScreenshotDelivery::File, None)
            .into_iter()
            .map(|tool| tool.name)
            .collect();

        assert!(names.contains(&"set_time_cursor".to_owned()));
        assert!(names.contains(&"get_state".to_owned()));
        assert!(
            !names.contains(&"egui_inspect".to_owned()),
            "the egui transport must not be offered as a tool"
        );
    }

    #[test]
    fn carries_the_proto_comments_into_the_descriptions() {
        let tools = tools(ScreenshotDelivery::File, None);
        let open_url = tools
            .iter()
            .find(|tool| tool.name == "open")
            .expect("open is an operation");

        let description = &open_url.description;
        assert!(description.contains("rerun://"), "{description}");

        let url = &open_url.input_schema["properties"]["url"];
        assert_eq!(url["type"], "string");
        assert!(
            url["description"]
                .as_str()
                .is_some_and(|d| d.contains("URL"))
        );
    }

    #[test]
    fn marks_only_the_fields_the_proto_leaves_unoptional_as_required() {
        let tools = tools(ScreenshotDelivery::File, None);
        let required = |name: &str| -> Vec<String> {
            let tool = tools
                .iter()
                .find(|tool| tool.name == name)
                .unwrap_or_else(|| panic!("{name} is an operation"));
            tool.input_schema
                .get("required")
                .and_then(Value::as_array)
                .map(|required| {
                    required
                        .iter()
                        .filter_map(Value::as_str)
                        .map(ToOwned::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        };

        assert_eq!(required("open"), ["url"]);
        assert!(
            required("set_time_cursor").is_empty(),
            "every `set_time_cursor` field is `optional`"
        );
    }

    #[test]
    fn spells_enum_fields_as_their_names() {
        let response = re_protos::json::descriptor_pool()
            .get_message_by_name(
                <re_protos::viewer_control::v1alpha1::SetTimeCursorResponse as prost::Name>::full_name().as_str(),
            )
            .expect("a generated type has a descriptor");

        let schema = message_schema(&response, &mut HashSet::default(), 0);

        let time_type = &schema["properties"]["time_type"];
        assert_eq!(time_type["type"], "string");
        assert!(
            time_type["enum"]
                .as_array()
                .is_some_and(|values| values.iter().any(|v| v == "TIME_TYPE_SEQUENCE")),
            "{time_type}"
        );
    }

    #[test]
    fn carries_store_ids_as_documented_strings() {
        let tools = tools(ScreenshotDelivery::File, None);
        let close = tools
            .iter()
            .find(|tool| tool.name == "close")
            .expect("close is an operation");

        let items =
            &close.input_schema["properties"]["store_ids"]["properties"]["store_ids"]["items"];
        assert_eq!(items["type"], "string");

        let description = close.input_schema["properties"]["store_ids"]["properties"]["store_ids"]
            ["description"]
            .as_str()
            .expect("the format an agent has to produce");
        assert!(description.contains("{kind}:"), "{description}");
    }

    #[test]
    fn builds_a_request_envelope_from_json_arguments() {
        let arguments = serde_json::json!({ "url": "rerun://example" })
            .as_object()
            .cloned()
            .expect("an object");

        let request = build_request("open", Some(arguments), ScreenshotDelivery::File)
            .expect("valid arguments");

        match request.kind {
            Some(re_protos::viewer_control::v1alpha1::viewer_control_request::Kind::Open(open)) => {
                assert_eq!(open.url, "rerun://example");
            }
            other => panic!("expected an open request, got {other:?}"),
        }
    }

    /// Build a request from a JSON literal, for the validation tests.
    fn build(name: &str, arguments: &Value) -> Result<ViewerControlRequest, BuildRequestError> {
        build_request(
            name,
            arguments.as_object().cloned(),
            ScreenshotDelivery::File,
        )
    }

    #[test]
    fn rejects_a_missing_required_field() {
        let err = build("open", &json!({})).expect_err("`url` is required");
        assert!(
            matches!(
                &err,
                BuildRequestError::InvalidArguments {
                    source: ArgumentsError::MissingRequiredField { field },
                    ..
                } if field == "url"
            ),
            "{err}"
        );

        let err = build("open", &json!({ "url": null }))
            .expect_err("an explicit null clears the field, so it is as wrong as an absent one");
        assert!(
            matches!(
                &err,
                BuildRequestError::InvalidArguments {
                    source: ArgumentsError::MissingRequiredField { field },
                    ..
                } if field == "url"
            ),
            "{err}"
        );

        let err = build("set_time_cursor", &json!({ "time": {} }))
            .expect_err("`time` is optional, but a given `time` needs its own required fields");
        assert!(
            matches!(
                &err,
                BuildRequestError::InvalidArguments {
                    source: ArgumentsError::MissingRequiredField { field },
                    ..
                } if field == "time.time"
            ),
            "{err}"
        );
    }

    #[test]
    fn screenshot_delivery_controls_file_paths() -> Result<(), Box<dyn std::error::Error>> {
        use re_protos::viewer_control::v1alpha1::viewer_control_request;

        for delivery in [ScreenshotDelivery::Inline, ScreenshotDelivery::File] {
            let tool = tools(delivery, None)
                .into_iter()
                .find(|tool| tool.name == Operation::SaveScreenshot.name())
                .ok_or("missing screenshot tool")?;
            let writes_file = delivery == ScreenshotDelivery::File;
            assert_eq!(
                tool.input_schema["properties"]
                    .get(SCREENSHOT_FILE_PATH)
                    .is_some(),
                writes_file
            );
            assert_eq!(
                tool.input_schema.get("required"),
                writes_file.then(|| json!([SCREENSHOT_FILE_PATH])).as_ref()
            );

            for arguments in [
                None,
                Some(Map::new()),
                json!({"file_path": null}).as_object().cloned(),
            ] {
                let request = build_request(Operation::SaveScreenshot.name(), arguments, delivery);
                if writes_file {
                    assert!(request.is_err(), "file delivery requires a path");
                } else {
                    let Some(viewer_control_request::Kind::SaveScreenshot(request)) = request?.kind
                    else {
                        return Err("expected a screenshot request".into());
                    };
                    assert_eq!(request.file_path, None);
                    assert_eq!(request.max_size, Some(1024));
                }
            }

            for key in ["file_path", "filePath"] {
                let arguments = Map::from_iter([(key.to_owned(), json!("a.png"))]);
                let request =
                    build_request(Operation::SaveScreenshot.name(), Some(arguments), delivery);
                if writes_file {
                    let Some(viewer_control_request::Kind::SaveScreenshot(request)) = request?.kind
                    else {
                        return Err("expected a screenshot request".into());
                    };
                    assert_eq!(request.file_path.as_deref(), Some("a.png"));
                } else {
                    assert!(request.is_err(), "inline delivery must reject {key}");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn defaults_the_screenshot_size_and_reads_zero_as_full_resolution() {
        let max_size = |arguments: Value| {
            match build("save_screenshot", &arguments) {
            Ok(ViewerControlRequest {
                kind:
                    Some(
                        re_protos::viewer_control::v1alpha1::viewer_control_request::Kind::SaveScreenshot(
                            screenshot,
                        ),
                    ),
            }) => screenshot.max_size,
            other => panic!("expected a save_screenshot request, got {other:?}"),
        }
        };

        assert_eq!(max_size(json!({ "file_path": "a.png" })), Some(1024));
        assert_eq!(
            max_size(json!({ "file_path": "a.png", "max_size": null })),
            Some(1024)
        );
        assert_eq!(
            max_size(json!({ "file_path": "a.png", "max_size": 0 })),
            None
        );
        assert_eq!(
            max_size(json!({ "file_path": "a.png", "maxSize": 0 })),
            None
        );
        assert_eq!(
            max_size(json!({ "file_path": "a.png", "max_size": 400 })),
            Some(400)
        );
    }

    #[test]
    fn rejects_an_unknown_field() {
        // The shape of a call written against the older, hand-written surface.
        let err = build("close", &json!({ "target": "all" }))
            .expect_err("silently dropping this would close the current recording instead");
        assert!(err.to_string().contains("target"), "{err}");
    }

    #[test]
    fn accepts_a_complete_request() {
        let request = build(
            "set_time_cursor",
            &json!({ "timeline": { "name": "log_time" }, "time": { "time": 7 } }),
        )
        .expect("a complete request");

        match request.kind {
            Some(
                re_protos::viewer_control::v1alpha1::viewer_control_request::Kind::SetTimeCursor(
                    set_time,
                ),
            ) => {
                assert_eq!(set_time.time.map(|t| t.time), Some(7));
                assert_eq!(set_time.play_state, None, "`play_state` is omittable");
            }
            other => panic!("expected a set_time_cursor request, got {other:?}"),
        }
    }

    #[test]
    fn log_sequence_can_be_passed_back_without_losing_precision() {
        use re_protos::viewer_control::v1alpha1::{
            GetLogsResponse, ViewerLogEntry, viewer_control_request,
        };

        let sequence = (1 << 53) + 1;
        let response = GetLogsResponse {
            entries: vec![ViewerLogEntry {
                sequence,
                ..Default::default()
            }],
        };
        let json = response_json("get_logs", &response.into()).expect("get_logs response");
        let cursor = &json["entries"][0]["sequence"];
        assert_eq!(cursor, "9007199254740993");

        let request =
            build("get_logs", &json!({ "after_sequence": cursor })).expect("get_logs request");
        let Some(viewer_control_request::Kind::GetLogs(request)) = request.kind else {
            panic!("expected a get_logs request");
        };
        assert_eq!(request.after_sequence, Some(sequence));
    }

    #[test]
    fn rejects_a_response_for_a_different_operation() {
        let response = ViewerControlResponse::from(
            re_protos::viewer_control::v1alpha1::OpenResponse::default(),
        );

        let err = response_json("get_state", &response)
            .expect_err("another operation's payload must not pass as this one's result");
        assert!(
            matches!(&err, ResponseJsonError::UnexpectedKind { actual, .. } if actual == "open"),
            "{err}"
        );

        response_json("open", &response).expect("the matching operation");
    }

    #[test]
    fn constrains_oneof_selectors_to_true() {
        let tools = tools(ScreenshotDelivery::File, None);
        let close = tools
            .iter()
            .find(|tool| tool.name == "close")
            .expect("close is an operation");

        let all = &close.input_schema["properties"]["all"];
        assert_eq!(all["enum"], json!([true]), "a selector is not a flag");

        let description = close.input_schema["description"]
            .as_str()
            .expect("a description listing the exclusive arms");
        assert!(description.contains("Exactly one of"), "{description}");
    }

    /// A top-level `oneOf`, `anyOf`, or `allOf` makes the model API reject every request.
    #[test]
    fn no_top_level_schema_combinators() {
        for tool in tools(ScreenshotDelivery::File, None) {
            for keyword in TOP_LEVEL_SCHEMA_COMBINATORS {
                assert!(
                    !tool.input_schema.contains_key(keyword),
                    "`{}` has a top-level `{keyword}`",
                    tool.name
                );
            }
        }
    }

    /// The blueprint tools use what is on screen when they name no target, but still refuse two.
    #[test]
    fn an_omittable_oneof_takes_no_arm_but_not_several() {
        build("get_blueprint", &json!({})).expect("the target is omittable");
        build("set_blueprint", &json!({ "json": "{}" })).expect("the target is omittable");

        let err = build(
            "set_blueprint",
            &json!({ "json": "{}", "recording": {}, "table": {} }),
        )
        .expect_err("two targets contradict each other");
        assert!(err.to_string().contains("at most one"), "{err}");
    }

    #[test]
    fn rejects_a_request_that_sets_no_oneof_arm_or_several() {
        let err = build("close", &json!({})).expect_err("an unset target names no recording");
        assert!(err.to_string().contains("none were set"), "{err}");

        let err = build("close", &json!({ "current": true, "all": true }))
            .expect_err("two selectors contradict each other");
        assert!(
            err.to_string().contains("`current`, `all` were set"),
            "{err}"
        );
    }

    #[test]
    fn rejects_arguments_of_the_wrong_type() {
        let arguments = serde_json::json!({ "url": 7 })
            .as_object()
            .cloned()
            .expect("an object");

        build_request("open", Some(arguments), ScreenshotDelivery::File)
            .expect_err("a number is not a URL");
    }
}
