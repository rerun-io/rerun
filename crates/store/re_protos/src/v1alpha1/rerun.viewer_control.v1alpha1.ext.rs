//! Client-side helpers for the `ViewerControlService` API, defined by `viewer_control.proto`.
//! That file lists every place an operation has to be added.

use crate::viewer_control::v1alpha1::{
    CaptureProfileTraceRequest, CaptureProfileTraceResponse, CloseRequest, CloseResponse,
    DescribeCommandsRequest, DescribeCommandsResponse, GetBlueprintRequest, GetBlueprintResponse,
    GetDatasetAssetsSchemaRequest, GetDatasetAssetsSchemaResponse, GetDatasetSchemaRequest,
    GetDatasetSchemaResponse, GetLocationRequest, GetLocationResponse, GetLogsRequest,
    GetLogsResponse, GetRecordingSchemaRequest, GetRecordingSchemaResponse, GetSelectionRequest,
    GetSelectionResponse, GetSettingsRequest, GetSettingsResponse, GetStateRequest,
    GetStateResponse, GetTableSchemaRequest, GetTableSchemaResponse, GetTransformGraphRequest,
    GetTransformGraphResponse, HighlightRectRequest, HighlightRectResponse, ListCommandsRequest,
    ListCommandsResponse, ListViewTypesRequest, ListViewTypesResponse, OpenRequest, OpenResponse,
    QueryViewLatestAtRequest, QueryViewLatestAtResponse, RunCommandRequest, RunCommandResponse,
    SaveScreenshotRequest, SaveScreenshotResponse, SetBlueprintRequest, SetBlueprintResponse,
    SetLocationRequest, SetLocationResponse, SetSettingsRequest, SetSettingsResponse,
    SetTimeCursorRequest, SetTimeCursorResponse, SubmitFeedbackRequest, SubmitFeedbackResponse,
    ViewerControlRequest, ViewerControlResponse, viewer_control_request, viewer_control_response,
};

/// The peer answered a `ViewerControlService::ViewerControl` call with the wrong `kind`.
///
/// The service contract is that the response `kind` matches the request `kind`, so this only
/// happens against a buggy or mismatched peer.
#[derive(Debug, thiserror::Error)]
#[error("expected a `{expected}` response, got `{actual}`")]
pub struct UnexpectedResponseKind {
    /// The response variant the request asked for.
    pub expected: &'static str,

    /// The response variant that came back, or `"none"` if the `oneof` was unset.
    pub actual: &'static str,
}

/// Identifies one running viewer: unique, and new on every start.
///
/// A client started for one viewer compares the id it was given with
/// [`GetStateResponse::viewer_id`], so that it never drives another viewer that happens to
/// listen on the address it dials.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewerId(String);

impl ViewerId {
    /// A new id, different from that of every other viewer.
    pub fn new_unique() -> Self {
        Self(re_tuid::Tuid::new().to_string())
    }

    /// The id as the viewer reports it.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for ViewerId {
    fn from(id: String) -> Self {
        Self(id)
    }
}

impl From<&str> for ViewerId {
    fn from(id: &str) -> Self {
        Self(id.to_owned())
    }
}

impl std::fmt::Display for ViewerId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// One operation of `ViewerControlService`, pairing a request message with its response message.
///
/// Implemented for each request type, so a caller can go from a typed request into the
/// [`ViewerControlRequest`] envelope and back out of the [`ViewerControlResponse`] envelope
/// without naming the `oneof` variants.
pub trait ViewerControlOp: Sized {
    /// The response message this request is answered with.
    type Response;

    /// Name of this operation, as spelled in the `oneof`.
    const OP_NAME: &'static str;

    /// Wrap this request in the envelope the service accepts.
    fn into_envelope(self) -> ViewerControlRequest;

    /// Unwrap the matching response, or fail if the peer answered with a different `kind`.
    fn from_envelope(
        envelope: ViewerControlResponse,
    ) -> Result<Self::Response, UnexpectedResponseKind>;
}

/// Implements [`ViewerControlOp`] and the envelope conversions for each operation.
///
/// Adding an operation to `viewer_control.proto` means adding one line here, and nothing else in
/// this crate.
macro_rules! viewer_control_ops {
    ($($name:literal => $variant:ident($request:ident, $response:ident)),* $(,)?) => {
        impl ViewerControlRequest {
            /// Name of the set `kind`, or `"none"` if it is unset.
            pub fn kind_name(&self) -> &'static str {
                match &self.kind {
                    None => "none",
                    $(Some(viewer_control_request::Kind::$variant(_)) => $name,)*
                }
            }
        }

        impl ViewerControlResponse {
            /// Name of the set `kind`, or `"none"` if it is unset.
            pub fn kind_name(&self) -> &'static str {
                match &self.kind {
                    None => "none",
                    $(Some(viewer_control_response::Kind::$variant(_)) => $name,)*
                }
            }
        }

        $(
            impl ViewerControlOp for $request {
                type Response = $response;

                const OP_NAME: &'static str = $name;

                fn into_envelope(self) -> ViewerControlRequest {
                    ViewerControlRequest {
                        kind: Some(viewer_control_request::Kind::$variant(self)),
                    }
                }

                fn from_envelope(
                    envelope: ViewerControlResponse,
                ) -> Result<Self::Response, UnexpectedResponseKind> {
                    let actual = envelope.kind_name();
                    match envelope.kind {
                        Some(viewer_control_response::Kind::$variant(response)) => Ok(response),
                        _ => Err(UnexpectedResponseKind { expected: $name, actual }),
                    }
                }
            }

            impl From<$request> for ViewerControlRequest {
                fn from(request: $request) -> Self {
                    ViewerControlOp::into_envelope(request)
                }
            }

            impl From<$response> for ViewerControlResponse {
                fn from(response: $response) -> Self {
                    Self {
                        kind: Some(viewer_control_response::Kind::$variant(response)),
                    }
                }
            }
        )*
    };
}

viewer_control_ops! {
    "capture_profile_trace" => CaptureProfileTrace(CaptureProfileTraceRequest, CaptureProfileTraceResponse),
    "close" => Close(CloseRequest, CloseResponse),
    "describe_commands" => DescribeCommands(DescribeCommandsRequest, DescribeCommandsResponse),
    "get_blueprint" => GetBlueprint(GetBlueprintRequest, GetBlueprintResponse),
    "get_dataset_assets_schema" => GetDatasetAssetsSchema(GetDatasetAssetsSchemaRequest, GetDatasetAssetsSchemaResponse),
    "get_dataset_schema" => GetDatasetSchema(GetDatasetSchemaRequest, GetDatasetSchemaResponse),
    "get_location" => GetLocation(GetLocationRequest, GetLocationResponse),
    "get_transform_graph" => GetTransformGraph(GetTransformGraphRequest, GetTransformGraphResponse),
    "get_recording_schema" => GetRecordingSchema(GetRecordingSchemaRequest, GetRecordingSchemaResponse),
    "get_table_schema" => GetTableSchema(GetTableSchemaRequest, GetTableSchemaResponse),
    "get_logs" => GetLogs(GetLogsRequest, GetLogsResponse),
    "get_selection" => GetSelection(GetSelectionRequest, GetSelectionResponse),
    "get_settings" => GetSettings(GetSettingsRequest, GetSettingsResponse),
    "get_state" => GetState(GetStateRequest, GetStateResponse),
    "highlight_rect" => HighlightRect(HighlightRectRequest, HighlightRectResponse),
    "list_commands" => ListCommands(ListCommandsRequest, ListCommandsResponse),
    "list_view_types" => ListViewTypes(ListViewTypesRequest, ListViewTypesResponse),
    "open" => Open(OpenRequest, OpenResponse),
    "query_view_latest_at" => QueryViewLatestAt(QueryViewLatestAtRequest, QueryViewLatestAtResponse),
    "run_command" => RunCommand(RunCommandRequest, RunCommandResponse),
    "save_screenshot" => SaveScreenshot(SaveScreenshotRequest, SaveScreenshotResponse),
    "set_blueprint" => SetBlueprint(SetBlueprintRequest, SetBlueprintResponse),
    "set_location" => SetLocation(SetLocationRequest, SetLocationResponse),
    "set_settings" => SetSettings(SetSettingsRequest, SetSettingsResponse),
    "set_time_cursor" => SetTimeCursor(SetTimeCursorRequest, SetTimeCursorResponse),
    "submit_feedback" => SubmitFeedback(SubmitFeedbackRequest, SubmitFeedbackResponse),
}

#[cfg(test)]
mod tests {
    use std::assert_matches;

    use super::*;

    #[test]
    fn round_trips_through_the_envelope() {
        let request = OpenRequest {
            url: "rerun://example".to_owned(),
            navigate: None,
        };
        assert_matches!(
            request.into_envelope().kind,
            Some(viewer_control_request::Kind::Open(_))
        );

        let envelope = ViewerControlResponse::from(OpenResponse::default());
        assert!(OpenRequest::from_envelope(envelope).is_ok());
    }

    #[test]
    fn rejects_a_mismatched_response_kind() {
        let envelope = ViewerControlResponse::from(OpenResponse::default());
        let err = GetLogsRequest::from_envelope(envelope)
            .expect_err("a get_logs request must not accept an open response");

        assert_eq!(err.expected, "get_logs");
        assert_eq!(err.actual, "open");
    }

    #[test]
    fn reports_an_unset_response_kind() {
        let err = OpenRequest::from_envelope(ViewerControlResponse { kind: None })
            .expect_err("an unset response kind must not be accepted");

        assert_eq!(err.actual, "none");
    }
}
