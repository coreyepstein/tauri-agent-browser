//! HTTP+SSE MCP server.
//!
//! Transport:
//!   GET  /sse                → SSE stream; immediately sends `endpoint` event with
//!                              data `/message?sessionId=<uuid>`
//!   POST /message?sessionId= → JSON-RPC dispatch; response sent back on SSE stream
//!
//! MIGRATION NOTE (US-003): This file replaces server.rs.
//!   cp src/server.rs.pending src/server.rs

use axum::{
    Router,
    extract::{Query, State},
    http::StatusCode,
    response::{
        IntoResponse,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::Value;
use shared::mcp::{
    all_tool_defs, InitializeResult, JsonRpcError, JsonRpcRequest,
    JsonRpcResponse, ListToolsResult, ServerCapabilities, ServerInfo,
};
use shared::tools::CallToolParams;
use std::{collections::HashMap, net::SocketAddr, sync::Arc};
use tokio::sync::{
    mpsc::{self, UnboundedSender},
    Mutex,
    oneshot,
};
use tokio_stream::wrappers::UnboundedReceiverStream;

use crate::refs::RefRegistry;
use crate::webview::WebviewBridge;

// ---------------------------------------------------------------------------
// Shared state
// ---------------------------------------------------------------------------

/// Sender type stored per-session: sends SSE events to the client.
type Sessions = Arc<Mutex<HashMap<String, UnboundedSender<Result<Event, std::convert::Infallible>>>>>;

#[derive(Clone)]
struct AppState {
    sessions: Sessions,
    bridge: Arc<dyn WebviewBridge>,
    refs: Arc<Mutex<RefRegistry>>,
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// Run the MCP HTTP+SSE server. Resolves when `shutdown_rx` fires.
pub async fn run(
    port: u16,
    shutdown_rx: oneshot::Receiver<()>,
    bridge: Arc<dyn WebviewBridge>,
) {
    let state = AppState {
        sessions: Arc::new(Mutex::new(HashMap::new())),
        bridge,
        refs: Arc::new(Mutex::new(RefRegistry::new())),
    };

    let app = Router::new()
        .route("/sse", get(sse_handler))
        .route("/message", post(message_handler))
        .with_state(state);

    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().expect("valid addr");
    log::info!("MCP server started on 127.0.0.1:{port}");

    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("bind MCP server port");

    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = shutdown_rx.await;
        })
        .await
        .expect("MCP server error");

    log::info!("MCP server stopped");
}

// ---------------------------------------------------------------------------
// SSE handler — GET /sse
// ---------------------------------------------------------------------------

async fn sse_handler(State(state): State<AppState>) -> impl IntoResponse {
    let session_id = uuid::Uuid::new_v4().to_string();
    let (tx, rx) = mpsc::unbounded_channel::<Result<Event, std::convert::Infallible>>();

    state.sessions.lock().await.insert(session_id.clone(), tx.clone());

    // Send the initial `endpoint` event so the client knows where to POST
    let endpoint_url = format!("/message?sessionId={session_id}");
    let _ = tx.send(Ok(
        Event::default()
            .event("endpoint")
            .data(endpoint_url),
    ));

    let stream = UnboundedReceiverStream::new(rx);
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
}

// ---------------------------------------------------------------------------
// message handler — POST /message?sessionId=<uuid>
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct SessionQuery {
    #[serde(rename = "sessionId")]
    session_id: String,
}

async fn message_handler(
    State(state): State<AppState>,
    Query(q): Query<SessionQuery>,
    axum::extract::Json(body): axum::extract::Json<Value>,
) -> impl IntoResponse {
    // Parse JSON-RPC request
    let req: JsonRpcRequest = match serde_json::from_value(body) {
        Ok(r) => r,
        Err(e) => {
            return (StatusCode::BAD_REQUEST, e.to_string()).into_response();
        }
    };

    // Notifications (no id) — no response needed
    if req.id.is_none() {
        return StatusCode::ACCEPTED.into_response();
    }

    let response_json = dispatch_rpc(req, &state).await;
    let response_str = serde_json::to_string(&response_json).unwrap_or_default();

    // Send response on the SSE stream
    if let Some(tx) = state.sessions.lock().await.get(&q.session_id) {
        let _ = tx.send(Ok(Event::default().event("message").data(response_str)));
    }

    StatusCode::OK.into_response()
}

// ---------------------------------------------------------------------------
// RPC dispatch
// ---------------------------------------------------------------------------

async fn dispatch_rpc(req: JsonRpcRequest, state: &AppState) -> Value {
    let id = req.id.clone();
    match req.method.as_str() {
        "initialize" => {
            let result = InitializeResult {
                protocol_version: "2024-11-05".into(),
                capabilities: ServerCapabilities {
                    tools: HashMap::new(),
                },
                server_info: ServerInfo {
                    name: "tauri-agent-test".into(),
                    version: env!("CARGO_PKG_VERSION").into(),
                },
            };
            let val = serde_json::to_value(result).unwrap_or_default();
            serde_json::to_value(JsonRpcResponse::ok(id, val)).unwrap_or_default()
        }
        "tools/list" => {
            let result = ListToolsResult {
                tools: all_tool_defs(),
            };
            let val = serde_json::to_value(result).unwrap_or_default();
            serde_json::to_value(JsonRpcResponse::ok(id, val)).unwrap_or_default()
        }
        "tools/call" => {
            let params_val = req.params.unwrap_or(Value::Null);
            match serde_json::from_value::<CallToolParams>(params_val) {
                Ok(params) => {
                    let result = crate::tools::dispatch(
                        &params,
                        state.bridge.clone(),
                        state.refs.clone(),
                    )
                    .await;
                    let val = serde_json::to_value(result).unwrap_or_default();
                    serde_json::to_value(JsonRpcResponse::ok(id, val)).unwrap_or_default()
                }
                Err(e) => serde_json::to_value(JsonRpcError::invalid_params(
                    id,
                    format!("Invalid tools/call params: {e}"),
                ))
                .unwrap_or_default(),
            }
        }
        other => {
            serde_json::to_value(JsonRpcError::method_not_found(id, other))
                .unwrap_or_default()
        }
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use shared::mcp::{all_tool_defs, JsonRpcRequest, ListToolsResult};
    use shared::tools::CallToolParams;
    use std::collections::HashMap;
    use std::pin::Pin;
    use std::future::Future;
    use crate::webview::{WebviewBridge, WebviewError};

    struct MockBridge;

    impl WebviewBridge for MockBridge {
        fn eval_with_result(
            &self,
            _js: &str,
        ) -> Pin<Box<dyn Future<Output = Result<String, WebviewError>> + Send + '_>> {
            Box::pin(async { Err(WebviewError::NoWebview) })
        }
    }

    fn make_state() -> AppState {
        AppState {
            sessions: Arc::new(Mutex::new(HashMap::new())),
            bridge: Arc::new(MockBridge),
            refs: Arc::new(Mutex::new(RefRegistry::new())),
        }
    }

    #[test]
    fn test_parse_initialize_request() {
        let raw = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{}}}"#;
        let req: JsonRpcRequest = serde_json::from_str(raw).unwrap();
        assert_eq!(req.method, "initialize");
        assert_eq!(req.id, Some(serde_json::json!(1)));
    }

    #[test]
    fn test_tools_list_has_six_tools() {
        let tools = all_tool_defs();
        assert_eq!(tools.len(), 6);
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
        assert!(names.contains(&"snapshot"));
        assert!(names.contains(&"click"));
        assert!(names.contains(&"fill"));
        assert!(names.contains(&"screenshot"));
        assert!(names.contains(&"navigate"));
        assert!(names.contains(&"close"));
    }

    #[test]
    fn test_tools_list_serialization() {
        let tools = all_tool_defs();
        let result = ListToolsResult { tools };
        let json = serde_json::to_value(&result).unwrap();
        let tools_arr = json["tools"].as_array().unwrap();
        assert_eq!(tools_arr.len(), 6);
        for tool in tools_arr {
            assert!(tool.get("name").is_some());
            assert!(tool.get("description").is_some());
            assert!(tool.get("inputSchema").is_some());
        }
    }

    #[test]
    fn test_parse_tools_call_request() {
        let raw = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"click","arguments":{"ref":"el-123"}}}"#;
        let req: JsonRpcRequest = serde_json::from_str(raw).unwrap();
        assert_eq!(req.method, "tools/call");
        let params: CallToolParams =
            serde_json::from_value(req.params.unwrap()).unwrap();
        assert_eq!(params.name, "click");
        let args = params.arguments.unwrap();
        assert_eq!(args["ref"], "el-123");
    }

    #[test]
    fn test_json_rpc_error_unknown_method() {
        let err = JsonRpcError::method_not_found(Some(serde_json::json!(3)), "foo/bar");
        let json = serde_json::to_value(&err).unwrap();
        assert_eq!(json["error"]["code"], -32601);
        assert!(json["error"]["message"]
            .as_str()
            .unwrap()
            .contains("foo/bar"));
        assert_eq!(json["id"], 3);
    }

    #[test]
    fn test_initialize_result_serialization() {
        let result = InitializeResult {
            protocol_version: "2024-11-05".into(),
            capabilities: ServerCapabilities {
                tools: HashMap::new(),
            },
            server_info: ServerInfo {
                name: "tauri-agent-test".into(),
                version: "0.1.0".into(),
            },
        };
        let json = serde_json::to_value(&result).unwrap();
        assert_eq!(json["protocolVersion"], "2024-11-05");
        assert_eq!(json["serverInfo"]["name"], "tauri-agent-test");
    }

    #[tokio::test]
    async fn test_dispatch_rpc_initialize() {
        let state = make_state();
        let req = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(serde_json::json!(1)),
            method: "initialize".into(),
            params: Some(serde_json::json!({"protocolVersion": "2024-11-05", "capabilities": {}})),
        };
        let resp = dispatch_rpc(req, &state).await;
        assert_eq!(resp["result"]["protocolVersion"], "2024-11-05");
        assert!(resp["result"]["capabilities"].get("tools").is_some()
            || resp["result"].get("capabilities").is_some());
    }

    #[tokio::test]
    async fn test_dispatch_rpc_tools_list() {
        let state = make_state();
        let req = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(serde_json::json!(2)),
            method: "tools/list".into(),
            params: None,
        };
        let resp = dispatch_rpc(req, &state).await;
        let tools = resp["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 6);
    }

    #[tokio::test]
    async fn test_dispatch_rpc_unknown_method() {
        let state = make_state();
        let req = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(serde_json::json!(99)),
            method: "unknown/method".into(),
            params: None,
        };
        let resp = dispatch_rpc(req, &state).await;
        assert_eq!(resp["error"]["code"], -32601);
    }
}
