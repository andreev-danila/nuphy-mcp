use std::sync::Arc;

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::model::{
    ErrorData, Implementation, ListResourcesResult, PaginatedRequestParams,
    ReadResourceRequestParams, ReadResourceResponse, ServerCapabilities, ServerConfig,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{ServerHandler, ServiceExt, tool_handler};

use crate::domain::BackupStore;
use crate::error::Error;
use crate::hid::HidSession;
use crate::mcp::resources;
use crate::mcp::tools;

/// `rmcp` MCP server exposing `NuPhy` `Air75` V3 configuration tools and `nuphy://` resources.
#[derive(Clone)]
pub struct NuphyMcpServer {
    pub(super) session: Arc<HidSession>,
    pub(super) store: Arc<BackupStore>,
    tool_router: ToolRouter<Self>,
}

impl NuphyMcpServer {
    /// Construct a new [`NuphyMcpServer`] backed by a shared [`HidSession`] and [`BackupStore`].
    pub fn new(session: Arc<HidSession>, store: Arc<BackupStore>) -> Self {
        Self {
            session,
            store,
            tool_router: tools::build_tool_router(),
        }
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for NuphyMcpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_server_info(Implementation::new(
            env!("CARGO_PKG_NAME"),
            env!("CARGO_PKG_VERSION"),
        ))
        .with_instructions(
            "Configure a connected NuPhy Air75 V3 keyboard over USB HID with read-modify-write safety, atomic backups, dry-run diff previews, and read-back verification."
                .to_owned(),
        )
    }

    fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListResourcesResult, ErrorData>> + Send + '_ {
        std::future::ready(Ok(ListResourcesResult::with_all_items(
            resources::list_resources(),
        )))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        resources::read_resource(&self.session, &self.store, &request.uri)
            .await
            .map(Into::into)
    }
}

/// Serve the MCP server over `stdin`/`stdout` JSON-RPC 2.0 until client EOF or shutdown.
pub async fn serve_stdio(
    session: Arc<HidSession>,
    store: Arc<BackupStore>,
) -> crate::error::Result<()> {
    let server = NuphyMcpServer::new(session, store);
    let running = server
        .serve(rmcp::transport::stdio())
        .await
        .map_err(|err| Error::Protocol(format!("MCP stdio initialization failed: {err}")))?;
    let _quit_reason = running
        .waiting()
        .await
        .map_err(|err| Error::Protocol(format!("MCP stdio server loop failed: {err}")))?;
    Ok(())
}
