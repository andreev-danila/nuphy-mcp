use std::sync::Arc;

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ErrorData};
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::domain::{self, KeymapPatch, ResetKeymapScope};
use crate::mcp::dto::{GetKeymapDto, MutationResultDto};
use crate::mcp::run_tool_blocking;
use crate::mcp::server::NuphyMcpServer;

#[derive(Debug, Default, Deserialize, JsonSchema)]
struct GetKeymapArgs {
    /// Optional layer filter (e.g. "mac.base", "mac.fn3", "windows.base", or "0".."7").
    layer: Option<String>,
    /// When true, return only bindings that differ from factory defaults.
    changed_only: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
struct KeymapChangeInputDto {
    /// Target layer name or index (e.g. "mac.base", "mac.fn3", "windows.fn").
    layer: String,
    /// Target key name or alias (e.g. "CAPS", "F12", "`KNOB_CW`", "`KNOB_CCW`", "KNOB").
    key: String,
    /// Target action keycode (e.g. "MUTE", "LCTRL", "MO(2)", "MACRO(0)").
    action: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct UpdateKeymapArgs {
    /// Batch of key/knob remapping changes to apply atomically.
    changes: Vec<KeymapChangeInputDto>,
    /// Preview diff without creating a backup or writing to hardware.
    dry_run: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ResetKeymapLayerArgs {
    /// Reset scope: "mac", "windows", "all", or a single layer name/index (e.g. "mac.fn3").
    target: String,
    /// Explicit confirmation required when `dry_run` is false.
    confirm: Option<bool>,
    /// Preview factory-default diff without modifying hardware or creating backups.
    dry_run: Option<bool>,
}

#[tool_router(router = keymap_tool_router, vis = "pub(super)")]
impl NuphyMcpServer {
    /// Read active keymap layers, knob bindings, and diffs against factory defaults.
    #[tool(
        name = "get_keymap",
        description = "Read active keymap layers, rotary knob bindings, and diffs versus factory defaults."
    )]
    async fn get_keymap(
        &self,
        Parameters(args): Parameters<GetKeymapArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = Arc::clone(&self.session);
        run_tool_blocking(move || {
            let layer_ref = args.layer.as_deref();
            let changed_only = args.changed_only.unwrap_or(false);
            let view = domain::get_keymap(&session, layer_ref, changed_only)?;
            Ok(GetKeymapDto::from_view(&view, layer_ref))
        })
        .await
    }

    /// Safely remap one or more key/knob bindings with atomic backup and read-back verification.
    #[tool(
        name = "update_keymap",
        description = "Safely remap keymap and knob bindings (dry_run supported; creates atomic backup and verifies read-back)."
    )]
    async fn update_keymap(
        &self,
        Parameters(args): Parameters<UpdateKeymapArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = Arc::clone(&self.session);
        let store = Arc::clone(&self.store);
        run_tool_blocking(move || {
            let patches: Vec<KeymapPatch> = args
                .changes
                .into_iter()
                .map(|c| KeymapPatch {
                    layer: c.layer,
                    key: c.key,
                    action: c.action,
                })
                .collect();
            let dry_run = args.dry_run.unwrap_or(false);
            let res = domain::update_keymap(&session, &store, &patches, dry_run)?;
            Ok(MutationResultDto::from(&res))
        })
        .await
    }

    /// Reset a keymap layer, OS mode, or all layers to factory defaults (requires `confirm=true` unless `dry_run=true`).
    #[tool(
        name = "reset_keymap_layer",
        description = "Reset a layer, OS mode ('mac'/'windows'), or 'all' keymaps to factory defaults (requires confirm=true unless dry_run=true)."
    )]
    async fn reset_keymap_layer(
        &self,
        Parameters(args): Parameters<ResetKeymapLayerArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = Arc::clone(&self.session);
        let store = Arc::clone(&self.store);
        run_tool_blocking(move || {
            let scope = ResetKeymapScope::parse(&args.target)?;
            let confirm = args.confirm.unwrap_or(false);
            let dry_run = args.dry_run.unwrap_or(false);
            let res = domain::reset_keymap_layer(&session, &store, scope, confirm, dry_run)?;
            Ok(MutationResultDto::from(&res))
        })
        .await
    }
}
