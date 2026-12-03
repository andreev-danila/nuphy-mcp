use std::sync::Arc;

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ErrorData};
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::domain;
use crate::mcp::dto::{BackupMetadataDto, BackupsListDto, MutationResultDto};
use crate::mcp::run_tool_blocking;
use crate::mcp::server::NuphyMcpServer;

#[derive(Debug, Deserialize, JsonSchema)]
struct RestoreBackupArgs {
    /// Exact backup ID from `list_backups` or a prior mutation result.
    backup_id: String,
    /// Preview restore diff without writing to hardware.
    dry_run: Option<bool>,
}

#[tool_router(router = backup_tool_router, vis = "pub(super)")]
impl NuphyMcpServer {
    /// List recorded atomic backups, newest first.
    #[tool(
        name = "list_backups",
        description = "List all pre-mutation atomic backups in the backup directory, newest first."
    )]
    async fn list_backups(&self) -> Result<CallToolResult, ErrorData> {
        let store = Arc::clone(&self.store);
        run_tool_blocking(move || {
            let entries = domain::list_backups(&store)?;
            Ok(BackupsListDto {
                backup_dir: store.base_dir().display().to_string(),
                backups: entries.iter().map(BackupMetadataDto::from).collect(),
            })
        })
        .await
    }

    /// Restore a previously saved backup after validating SHA-256, firmware version, and OS mode.
    #[tool(
        name = "restore_backup",
        description = "Restore a saved backup by backup_id (verifies SHA-256, matching firmware_version, and matching os_mode)."
    )]
    async fn restore_backup(
        &self,
        Parameters(args): Parameters<RestoreBackupArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = Arc::clone(&self.session);
        let store = Arc::clone(&self.store);
        run_tool_blocking(move || {
            let dry_run = args.dry_run.unwrap_or(false);
            let res = domain::restore_backup(&session, &store, &args.backup_id, dry_run)?;
            Ok(MutationResultDto::from(&res))
        })
        .await
    }
}
