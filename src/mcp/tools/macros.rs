use std::sync::Arc;

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ErrorData};
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::domain;
use crate::error::Error;
use crate::mcp::dto::{
    DeleteMacroResultDto, MacroStepDto, MacrosDto, MutationResultDto, parse_optional_os_mode,
};
use crate::mcp::run_tool_blocking;
use crate::mcp::server::NuphyMcpServer;
use crate::protocol::macros::MacroStep;

#[derive(Debug, Default, Deserialize, JsonSchema)]
struct ListMacrosArgs {
    /// Optional OS profile mode ("mac" or "windows"); defaults to active mode.
    os_mode: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct UpsertMacroArgs {
    /// Target macro slot index (0..=31).
    macro_id: u8,
    /// Ordered macro steps (`key_down`, `key_up`, `tap`, `delay_ms`, `text`).
    steps: Vec<MacroStepDto>,
    /// Optional repeat mode ("once" supported; other values fail closed).
    repeat_mode: Option<String>,
    /// Preview diff without writing or creating backups.
    dry_run: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct DeleteMacroArgs {
    /// Target macro slot index (0..=31).
    macro_id: u8,
    /// Preview deletion and dangling keymap references without modifying hardware.
    dry_run: Option<bool>,
}

fn validate_repeat_mode(mode: Option<&str>) -> crate::error::Result<()> {
    let Some(raw) = mode else {
        return Ok(());
    };
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("once") || trimmed == "1" {
        Ok(())
    } else {
        Err(Error::Validation(format!(
            "unsupported macro repeat_mode '{trimmed}' (only 'once' is supported by S4 macro protocol)"
        )))
    }
}

#[tool_router(router = macros_tool_router, vis = "pub(super)")]
impl NuphyMcpServer {
    /// List active macro slots and remaining 496-action pool capacity.
    #[tool(
        name = "list_macros",
        description = "List active onboard macros and remaining 496-action pool capacity."
    )]
    async fn list_macros(
        &self,
        Parameters(args): Parameters<ListMacrosArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = Arc::clone(&self.session);
        run_tool_blocking(move || {
            let mode = parse_optional_os_mode(args.os_mode.as_deref())?;
            let view = domain::list_macros(&session, mode)?;
            Ok(MacrosDto::from(&view))
        })
        .await
    }

    /// Create or replace an onboard macro in slot 0..=31.
    #[tool(
        name = "upsert_macro",
        description = "Create or replace an onboard macro slot (0..=31) using key_down/key_up/tap/delay_ms/text steps."
    )]
    async fn upsert_macro(
        &self,
        Parameters(args): Parameters<UpsertMacroArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = Arc::clone(&self.session);
        let store = Arc::clone(&self.store);
        run_tool_blocking(move || {
            validate_repeat_mode(args.repeat_mode.as_deref())?;
            let steps: Vec<MacroStep> = args.steps.into_iter().map(MacroStep::from).collect();
            let dry_run = args.dry_run.unwrap_or(false);
            let res = domain::upsert_macro(&session, &store, args.macro_id, &steps, dry_run)?;
            Ok(MutationResultDto::from(&res))
        })
        .await
    }

    /// Delete an onboard macro slot and report any keymap slots still referencing MACRO(id).
    #[tool(
        name = "delete_macro",
        description = "Delete an onboard macro slot (0..=31), compact the pool, and report any keymap keys still bound to it."
    )]
    async fn delete_macro(
        &self,
        Parameters(args): Parameters<DeleteMacroArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = Arc::clone(&self.session);
        let store = Arc::clone(&self.store);
        run_tool_blocking(move || {
            let dry_run = args.dry_run.unwrap_or(false);
            let res = domain::delete_macro(&session, &store, args.macro_id, dry_run)?;
            Ok(DeleteMacroResultDto::from(&res))
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_repeat_mode_accepts_once_and_rejects_others() {
        assert!(validate_repeat_mode(None).is_ok());
        assert!(validate_repeat_mode(Some("once")).is_ok());
        assert!(validate_repeat_mode(Some(" ONCE ")).is_ok());
        assert!(validate_repeat_mode(Some("1")).is_ok());

        for bad in ["loop", "repeat", "2", "0", ""] {
            assert!(
                matches!(validate_repeat_mode(Some(bad)), Err(Error::Validation(_))),
                "expected validation error for repeat_mode={bad:?}"
            );
        }
    }
}
