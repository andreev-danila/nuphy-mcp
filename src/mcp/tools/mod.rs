mod backup;
mod device;
mod keymap;
mod lighting;
mod macros;
mod settings;

use rmcp::handler::server::router::tool::ToolRouter;

use crate::mcp::server::NuphyMcpServer;

pub(super) fn build_tool_router() -> ToolRouter<NuphyMcpServer> {
    NuphyMcpServer::device_tool_router()
        + NuphyMcpServer::keymap_tool_router()
        + NuphyMcpServer::lighting_tool_router()
        + NuphyMcpServer::settings_tool_router()
        + NuphyMcpServer::macros_tool_router()
        + NuphyMcpServer::backup_tool_router()
}
