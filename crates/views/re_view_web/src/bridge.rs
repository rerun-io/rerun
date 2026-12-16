use re_log_channel::{ViewerControlError, ViewerControlErrorCode};
use re_protos::viewer_control::v1alpha1::{ViewerControlRequest, ViewerControlResponse};
use serde_json::{Value, json};

pub const CLIENT_JS: &str = include_str!("bridge_client.js");

/// Identifies one pending viewer control call of a page.
///
/// The page assigns it, and the reply to the call must carry it back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CallId(u32);

/// Decode a viewer control request and its page-assigned ID.
///
/// Ignore messages without a valid ID and request field. For an invalid request payload,
/// return the ID with an error so the page can reject the corresponding call.
pub fn request(
    message: &str,
) -> Option<(CallId, Result<ViewerControlRequest, ViewerControlError>)> {
    let fields: Value = serde_json::from_str(message).ok()?;
    let id = CallId(fields.get("id")?.as_u64()?.try_into().ok()?);
    let args = fields.get("request")?;
    let result = re_protos::json::from_json_value(args)
        .map_err(|err| ViewerControlError::invalid_argument(err.to_string()));
    Some((id, result))
}

/// Encode a result or error for the pending call identified by `id`.
pub fn reply(id: CallId, result: Result<ViewerControlResponse, ViewerControlError>) -> String {
    let CallId(id) = id;
    let result = result.and_then(|response| {
        re_protos::json::to_json_value(&response)
            .map_err(|err| ViewerControlError::internal(err.to_string()))
    });
    let reply = match result {
        Ok(result) => json!({"id": id, "result": result}),
        Err(err) => {
            let code = match err.code {
                ViewerControlErrorCode::InvalidArgument => "INVALID_ARGUMENT",
                ViewerControlErrorCode::NotFound => "NOT_FOUND",
                ViewerControlErrorCode::FailedPrecondition => "FAILED_PRECONDITION",
                ViewerControlErrorCode::Internal => "INTERNAL",
            };
            json!({"id": id, "error": {"code": code, "message": err.message}})
        }
    };
    reply.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_viewer_control_requests() {
        let (id, request) = request(r#"{"id":7,"request":{"getState":{}}}"#).unwrap();
        assert_eq!(id, CallId(7));
        assert!(matches!(
            request.unwrap().kind,
            Some(re_protos::viewer_control::v1alpha1::viewer_control_request::Kind::GetState(_))
        ));
    }
}
