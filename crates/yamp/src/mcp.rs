//! Local MCP adapter. The daemon owns playback and the adapter forwards requests to it.

use std::net::SocketAddr;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorData,
    Implementation, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig,
    Tool, ToolAnnotations,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{ServerHandler, ServiceExt};
use serde_json::{Value, json};

use crate::auto;

pub fn run() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let server = Mcp {
            http: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .timeout(Duration::from_secs(30))
                .build()?,
        };
        server
            .serve(rmcp::transport::stdio())
            .await?
            .waiting()
            .await?;
        Ok(())
    })
}

struct Mcp {
    http: reqwest::Client,
}

impl ServerHandler for Mcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("yamp", env!("CARGO_PKG_VERSION")))
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let schema = json!({"type": "object", "properties": {}, "additionalProperties": false});
        let status = Tool::new(
            "status",
            "Read the current Yamp playback state.",
            schema.as_object().unwrap().clone(),
        )
        .with_annotations(ToolAnnotations::new().read_only(true).open_world(false));
        Ok(ListToolsResult::with_all_items(vec![status]))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        if request.name != "status" {
            return Err(ErrorData::invalid_params("Unknown Yamp tool", None));
        }
        if request.arguments.is_some_and(|args| !args.is_empty()) {
            return Err(ErrorData::invalid_params("Status takes no arguments", None));
        }
        let result = match self.status().await {
            Ok(status) => CallToolResult::structured(status),
            Err(error) => CallToolResult::error(vec![ContentBlock::text(format!("{error:#}"))]),
        };
        Ok(result.into())
    }
}

impl Mcp {
    async fn status(&self) -> Result<Value> {
        let addr = daemon_addr().await?;
        Ok(self
            .http
            .get(format!("http://{addr}/status"))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    }
}

async fn daemon_addr() -> Result<SocketAddr> {
    tokio::task::spawn_blocking(|| {
        let addr = yampd::client_addr()?;
        ensure!(
            addr.ip().is_loopback(),
            "MCP requires a loopback Yamp address, got {addr}"
        );
        let exe = std::env::current_exe().context("locating the yamp executable")?;
        auto::ensure_daemon(addr, &exe, &yampd::daemon_log_path()?)?;
        Ok(addr)
    })
    .await
    .context("checking the Yamp daemon")?
}
