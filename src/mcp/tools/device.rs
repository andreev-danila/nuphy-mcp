use std::sync::Arc;

use rmcp::model::{CallToolResult, ErrorData};
use rmcp::{tool, tool_router};

use crate::domain;
use crate::mcp::dto::{DeviceInfoDto, DeviceStateDto, LightingDto, SettingsDto};
use crate::mcp::run_tool_blocking;
use crate::mcp::server::NuphyMcpServer;

#[tool_router(router = device_tool_router, vis = "pub(super)")]
impl NuphyMcpServer {
    /// Read combined device info, capabilities, settings, lighting, keymap diff count, and macro count.
    #[tool(
        name = "get_device_state",
        description = "Read full live NuPhy Air75 V3 state: firmware info, capabilities, settings, lighting, modified key count, and active macro count."
    )]
    async fn get_device_state(&self) -> Result<CallToolResult, ErrorData> {
        let session = Arc::clone(&self.session);
        run_tool_blocking(move || {
            let snap = domain::get_device_state(&session)?;
            Ok(DeviceStateDto {
                device: DeviceInfoDto::from(&snap.info),
                settings: SettingsDto::from(&snap.settings),
                lighting: LightingDto::from(&snap.lighting),
                modified_key_count: snap.modified_key_count,
                active_macro_count: snap.active_macro_count,
            })
        })
        .await
    }
}
