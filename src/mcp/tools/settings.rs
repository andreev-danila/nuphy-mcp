use std::sync::Arc;

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ErrorData};
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::domain::{self, SettingsPatch};
use crate::mcp::dto::{MutationResultDto, SettingsDto, parse_accessory_mode};
use crate::mcp::run_tool_blocking;
use crate::mcp::server::NuphyMcpServer;

#[derive(Debug, Default, Deserialize, JsonSchema)]
struct UpdateSettingsArgs {
    /// Enable or disable auto sleep.
    auto_sleep: Option<bool>,
    /// Stage 1 sleep timeout in minutes (5..=127).
    level1_minutes: Option<u8>,
    /// Stage 2 sleep timeout in minutes (5..=127).
    level2_minutes: Option<u8>,
    /// Top-right accessory mode ("knob" or "button").
    accessory: Option<String>,
    /// Preview diff without writing or creating backups.
    dry_run: Option<bool>,
}

#[tool_router(router = settings_tool_router, vis = "pub(super)")]
impl NuphyMcpServer {
    /// Read current sleep timers, preserved reserved byte, and accessory mode.
    #[tool(
        name = "get_settings",
        description = "Read sleep timers (auto_sleep, level1_minutes, level2_minutes, reserved_byte) and accessory mode."
    )]
    async fn get_settings(&self) -> Result<CallToolResult, ErrorData> {
        let session = Arc::clone(&self.session);
        run_tool_blocking(move || {
            let snap = domain::get_settings(&session)?;
            Ok(SettingsDto::from(&snap))
        })
        .await
    }

    /// Safely update sleep timers and/or accessory mode while preserving reserved byte 3.
    #[tool(
        name = "update_settings",
        description = "Update sleep timers (5..=127 minutes) and/or accessory mode ('knob'|'button') while preserving reserved byte."
    )]
    async fn update_settings(
        &self,
        Parameters(args): Parameters<UpdateSettingsArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = Arc::clone(&self.session);
        let store = Arc::clone(&self.store);
        run_tool_blocking(move || {
            let accessory = args
                .accessory
                .as_deref()
                .map(parse_accessory_mode)
                .transpose()?;
            let patch = SettingsPatch {
                auto_sleep: args.auto_sleep,
                level1_minutes: args.level1_minutes,
                level2_minutes: args.level2_minutes,
                accessory,
            };
            let dry_run = args.dry_run.unwrap_or(false);
            let res = domain::update_settings(&session, &store, &patch, dry_run)?;
            Ok(MutationResultDto::from(&res))
        })
        .await
    }
}
