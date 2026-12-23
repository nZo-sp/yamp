//! Local MCP adapter. The daemon owns playback and the adapter forwards requests to it.

mod routes;

use std::net::SocketAddr;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorData,
    Implementation, ListResourcesResult, ListToolsResult, PaginatedRequestParams,
    ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult, Resource,
    ResourceContents, ServerCapabilities, ServerConfig,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{ServerHandler, ServiceExt};
use serde_json::{Map, Value, json};
use yampd::api_routes::{Route, Verb};

use crate::auto;

const GUIDE_URI: &str = "yamp://llms.txt";
const INSTRUCTIONS: &str = "Control the local Yamp player with these tools. Search the library \
    before playing or downloading, except that explicit discovery of new music can start online. \
    Use playlists_list and playlists_open for named playlists. For online search, check \
    providers_list. If no provider is available, tell the user and offer local tracks. \
    Before downloading, check for the same recording in the library and download jobs. \
    See yamp://llms.txt for the live guide and the tag and lyrics workflow.";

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
                .timeout(Duration::from_secs(65))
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
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_server_info(Implementation::new("yamp", env!("CARGO_PKG_VERSION")))
        .with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(
            routes::exposed().map(routes::tool).collect(),
        ))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let route = routes::exposed()
            .find(|route| routes::name(route) == request.name)
            .ok_or_else(|| ErrorData::invalid_params("Unknown Yamp tool", None))?;
        let args = request.arguments.unwrap_or_default();
        let result = match routes::validate(route, &args) {
            Ok(()) => self.call(route, &args).await.unwrap_or_else(|error| {
                CallToolResult::error(vec![ContentBlock::text(format!("{error:#}"))])
            }),
            Err(error) => CallToolResult::structured_error(json!({"error": {
                "code": "invalid_params", "message": error.to_string(),
            }})),
        };
        Ok(result.into())
    }

    async fn list_resources(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        Ok(ListResourcesResult::with_all_items(vec![
            Resource::new(GUIDE_URI, "Yamp agent guide").with_mime_type("text/markdown"),
        ]))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        if request.uri != GUIDE_URI {
            return Err(ErrorData::invalid_params("Unknown Yamp resource", None));
        }
        let text = self
            .guide()
            .await
            .map_err(|error| ErrorData::internal_error(format!("{error:#}"), None))?;
        Ok(ReadResourceResult::new(vec![
            ResourceContents::text(text, GUIDE_URI).with_mime_type("text/markdown"),
        ])
        .into())
    }
}

impl Mcp {
    async fn call(&self, route: &Route, args: &Map<String, Value>) -> Result<CallToolResult> {
        let addr = daemon_addr().await?;
        let outcome = if route.verb == Verb::Get {
            "reading from Yamp"
        } else {
            "Yamp did not confirm the command; check state before retrying"
        };
        let response = routes::request(&self.http, addr, route, args)?
            .send()
            .await
            .context(outcome)?;
        let status = response.status();
        let value: Value = response
            .json()
            .await
            .with_context(|| format!("{outcome} (HTTP {status})"))?;
        if !status.is_success() {
            return Ok(CallToolResult::structured_error(value));
        }
        let value = match value {
            Value::Array(items) if route.method == "providers.list" => provider_status(items),
            Value::Array(items) => json!({"items": items}),
            value => value,
        };
        Ok(CallToolResult::structured(value))
    }

    async fn guide(&self) -> Result<String> {
        let addr = daemon_addr().await?;
        Ok(self
            .http
            .get(format!("http://{addr}/llms.txt"))
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?)
    }
}

fn provider_status(providers: Vec<Value>) -> Value {
    let available = providers.iter().any(|entry| entry["available"] == true);
    let mut result = json!({"providers": providers, "online_search_available": available});
    if !available {
        result["message"] =
            json!("Online search is unavailable. You can play music from the local library.");
    }
    result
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
