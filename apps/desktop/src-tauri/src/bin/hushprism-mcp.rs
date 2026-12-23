#[allow(dead_code)]
#[path = "../mcp/catalog.rs"]
mod catalog;
#[allow(dead_code)]
#[path = "../mcp/config.rs"]
mod config;
#[path = "../data_dir.rs"]
mod data_dir;
#[path = "../mcp/wire.rs"]
mod wire;
use rmcp::{
    model::*, service::RequestContext, ErrorData as McpError, RoleServer, ServerHandler, ServiceExt,
};
use std::{path::PathBuf, time::Duration};
use wire::*;
struct Bridge {
    socket: PathBuf,
    instance: String,
}
impl Bridge {
    fn forward(&self, client: &Implementation, op: WireOp) -> Result<WireResponse, String> {
        let mut stream =
            std::os::unix::net::UnixStream::connect(&self.socket).map_err(|e| -> String {
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                ) {
                    "Hushprism isn't running on this Mac. Open Hushprism, then try again.".into()
                } else {
                    "Cannot connect to Hushprism.".into()
                }
            })?;
        stream
            .set_read_timeout(Some(Duration::from_secs(35)))
            .map_err(|_| "Cannot set connection timeout")?;
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .map_err(|_| "Cannot set connection timeout")?;
        let request = WireRequest {
            v: WIRE_VERSION,
            id: uuid::Uuid::new_v4().to_string(),
            token: std::env::var("HUSHPRISM_CLIENT_TOKEN").ok(),
            client: ClientInfoWire {
                name: client.name.clone(),
                version: if client.version.trim().is_empty()
                    && !client.version.chars().any(char::is_control)
                {
                    "unknown".into()
                } else {
                    client.version.clone()
                },
                instance: self.instance.clone(),
            },
            op,
        };
        write_frame(&mut stream, &request, REQUEST_CAP)
            .map_err(|_| "Cannot send request to Hushprism")?;
        let response: WireResponse =
            read_frame(&mut stream, RESPONSE_CAP).map_err(|_| "Cannot read Hushprism response")?;
        if response.v != WIRE_VERSION || response.id != request.id {
            return Err("Invalid Hushprism response".into());
        }
        Ok(response)
    }
}
impl ServerHandler for Bridge {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_instructions(catalog::INSTRUCTIONS)
            .with_server_info(Implementation::new("hushprism", env!("CARGO_PKG_VERSION")))
    }
    async fn initialize(
        &self,
        request: InitializeRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<InitializeResult, McpError> {
        context.peer.set_peer_info(request.clone());
        let _ = self.forward(&request.client_info, WireOp::Hello);
        self.negotiate_initialize(&request)
    }
    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult {
            tools: catalog::tools()
                .into_iter()
                .map(|v| serde_json::from_value(v).expect("static tool schema"))
                .collect(),
            ..Default::default()
        })
    }
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        // Legacy sessions use their handshake identity. Newer MCP versions
        // carry client information in each request without an initialize call.
        let client = context
            .peer
            .peer_info()
            .map(|info| info.client_info.clone())
            .or_else(|| context.client_info())
            .ok_or_else(|| McpError::invalid_params("Missing MCP client information.", None))?;
        let result = self.forward(
            &client,
            WireOp::Call {
                tool: request.name.into_owned(),
                arguments: serde_json::Value::Object(request.arguments.unwrap_or_default()),
            },
        );
        Ok(CallToolResponse::Complete(match result {
            Ok(WireResponse {
                outcome: WireOutcome::Ok { content, .. },
                ..
            }) => CallToolResult::success(vec![ContentBlock::text(
                serde_json::to_string_pretty(&content).unwrap(),
            )]),
            Ok(response) => {
                CallToolResult::error(vec![ContentBlock::text(match response.outcome {
                    WireOutcome::Pending { message, .. }
                    | WireOutcome::Denied { message, .. }
                    | WireOutcome::Error { message, .. } => message,
                    _ => "Unexpected Hushprism response".into(),
                })])
            }
            Err(message) => CallToolResult::error(vec![ContentBlock::text(message)]),
        }))
    }
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let app_data = data_dir::app_data_dir().ok_or("Application data directory unavailable")?;
    let mut socket = config::socket_path(&app_data)?;
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if !args.is_empty() {
        if cfg!(debug_assertions) && args.len() == 2 && args[0] == "--socket" {
            socket = PathBuf::from(&args[1]);
        } else {
            return Err("Unsupported arguments".into());
        }
    }
    let bridge = Bridge {
        socket,
        instance: uuid::Uuid::new_v4().to_string(),
    };
    bridge
        .serve(rmcp::transport::stdio())
        .await?
        .waiting()
        .await?;
    Ok(())
}
