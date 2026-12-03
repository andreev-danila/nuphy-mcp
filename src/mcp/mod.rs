//! `rmcp` `stdio` MCP server, 9 read-only `nuphy://` resources, and 15 typed tools.

mod dto;
mod resources;
mod server;
mod tools;

pub use server::{NuphyMcpServer, serve_stdio};

use rmcp::model::{CallToolResult, ErrorData};
use serde::Serialize;

use crate::error::Error;

pub(crate) const fn error_code_str(err: &Error) -> &'static str {
    match err {
        Error::DeviceNotFound => "device_not_found",
        Error::Hid(_) => "hid_error",
        Error::Timeout { .. } => "timeout",
        Error::Protocol(_) => "protocol_error",
        Error::Validation(_) => "validation_error",
        Error::Backup(_) => "backup_error",
        Error::Firmware { .. } => "firmware_unsupported",
    }
}

pub(crate) fn tool_error_result(err: &Error) -> CallToolResult {
    CallToolResult::structured_error(serde_json::json!({
        "error": error_code_str(err),
        "message": err.to_string(),
    }))
}

pub(crate) async fn run_tool_blocking<F, T>(f: F) -> Result<CallToolResult, ErrorData>
where
    F: FnOnce() -> crate::error::Result<T> + Send + 'static,
    T: Serialize + Send + 'static,
{
    let outcome = tokio::task::spawn_blocking(f)
        .await
        .map_err(|err| ErrorData::internal_error(format!("worker task failed: {err}"), None))?;
    match outcome {
        Ok(dto) => {
            let value = serde_json::to_value(&dto).map_err(|err| {
                ErrorData::internal_error(format!("serialize tool response: {err}"), None)
            })?;
            Ok(CallToolResult::structured(value))
        }
        Err(err) => Ok(tool_error_result(&err)),
    }
}
