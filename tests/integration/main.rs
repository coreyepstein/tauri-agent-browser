//! Integration tests for the tauri-plugin-agent-test MCP server.
//!
//! These tests spawn the HTTP+SSE server in-process using a MockBridge (no
//! Tauri runtime or display server required), then drive it via real HTTP
//! calls to verify the full JSON-RPC wire protocol.
//!
//! Run with:
//!   cargo test -p integration-tests
//!
//! For end-to-end testing against a real Tauri app, see the README.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;

use futures_util::StreamExt;
use serde_json::{json, Value};
use tauri_plugin_agent_test::__testing::{start_test_server, WebviewBridge, WebviewError};

// ---------------------------------------------------------------------------
// Port allocation — each test gets its own port to run in parallel
// ---------------------------------------------------------------------------

static PORT_COUNTER: AtomicU16 = AtomicU16::new(19870);

fn next_port() -> u16 {
    PORT_COUNTER.fetch_add(1, Ordering::SeqCst)
}

// ---------------------------------------------------------------------------
// Fake assets
// ---------------------------------------------------------------------------

/// Minimal 1×1 white PNG encoded in base64 (standard test fixture).
const FAKE_PNG_B64: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

/// Simple DOM with a button, an input, and a heading.
fn mock_dom_json() -> String {
    json!([
        {
            "path": "body", "tag": "body", "text": null, "role": null,
            "aria_label": null, "placeholder": null, "type_attr": null,
            "x": 0, "y": 0, "w": 800, "h": 600,
            "interactive": false, "parent_path": null
        },
        {
            "path": "body>h1", "tag": "h1", "text": "Test App", "role": null,
            "aria_label": null, "placeholder": null, "type_attr": null,
            "x": 20, "y": 20, "w": 400, "h": 40,
            "interactive": false, "parent_path": "body"
        },
        {
            "path": "body>button", "tag": "button", "text": "Click me", "role": null,
            "aria_label": null, "placeholder": null, "type_attr": null,
            "x": 20, "y": 80, "w": 120, "h": 36,
            "interactive": true, "parent_path": "body"
        },
        {
            "path": "body>input", "tag": "input", "text": null, "role": null,
            "aria_label": "Name", "placeholder": "Enter name", "type_attr": "text",
            "x": 20, "y": 130, "w": 200, "h": 36,
            "interactive": true, "parent_path": "body"
        }
    ])
    .to_string()
}

// ---------------------------------------------------------------------------
// MockBridge
// ---------------------------------------------------------------------------

struct MockBridge;

impl WebviewBridge for MockBridge {
    fn eval_with_result(
        &self,
        js: &str,
    ) -> Pin<Box<dyn Future<Output = Result<String, WebviewError>> + Send + '_>> {
        // Dispatch by recognising the JS injected by each tool:
        //   snapshot walker contains "MAX_NODES"
        //   click dispatcher contains "resolveByPath"
        //   fill dispatcher contains "dispatchEvent" + "input"
        let response = if js.contains("MAX_NODES") {
            mock_dom_json()
        } else if js.contains("resolveByPath") {
            // click — return success JSON
            r#"{"ok":true,"tag":"button","path":"body>button"}"#.to_string()
        } else {
            // fill or other — return generic success
            r#"{"ok":true}"#.to_string()
        };
        Box::pin(async move { Ok(response) })
    }

    fn screenshot(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<String, WebviewError>> + Send + '_>> {
        Box::pin(async { Ok(FAKE_PNG_B64.to_string()) })
    }
}

// ---------------------------------------------------------------------------
// MCP test session — wraps SSE + POST lifecycle
// ---------------------------------------------------------------------------

struct McpSession {
    port: u16,
    session_id: String,
    client: reqwest::Client,
    /// Receives parsed JSON-RPC response `Value`s from the SSE stream.
    event_rx: tokio::sync::mpsc::UnboundedReceiver<Value>,
    /// Keep alive: dropping this shuts down the server.
    _shutdown: tokio::sync::oneshot::Sender<()>,
}

impl McpSession {
    /// Start the MCP server, open an SSE connection, and return a ready session.
    async fn connect(port: u16) -> Self {
        let bridge: Arc<dyn WebviewBridge> = Arc::new(MockBridge);
        let shutdown = start_test_server(port, bridge).await;

        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap();

        // Open SSE connection.
        let sse_url = format!("http://127.0.0.1:{port}/sse");
        let sse_resp = client
            .get(&sse_url)
            .header("Accept", "text/event-stream")
            .send()
            .await
            .expect("SSE connect");
        assert_eq!(
            sse_resp.status(),
            reqwest::StatusCode::OK,
            "SSE endpoint should return 200"
        );

        // Spawn a reader task that forwards parsed SSE `message` event data to
        // a channel.  The first `endpoint` event carries the session URL.
        let (endpoint_tx, endpoint_rx) = tokio::sync::oneshot::channel::<String>();
        let (event_tx, event_rx) =
            tokio::sync::mpsc::unbounded_channel::<Value>();

        let mut endpoint_tx = Some(endpoint_tx);
        let mut stream = sse_resp.bytes_stream();
        tokio::spawn(async move {
            let mut buf = String::new();
            let mut current_event = String::new();
            let mut current_data = String::new();

            while let Some(chunk) = stream.next().await {
                let bytes = match chunk {
                    Ok(b) => b,
                    Err(_) => break,
                };
                buf.push_str(std::str::from_utf8(&bytes).unwrap_or(""));

                // Process complete SSE frames (terminated by blank line).
                while let Some(frame_end) = buf.find("\n\n") {
                    let frame = buf[..frame_end + 2].to_string();
                    buf = buf[frame_end + 2..].to_string();

                    // Parse `event:` and `data:` lines.
                    for line in frame.lines() {
                        if let Some(ev) = line.strip_prefix("event: ") {
                            current_event = ev.trim().to_string();
                        } else if let Some(d) = line.strip_prefix("data: ") {
                            current_data = d.trim().to_string();
                        }
                    }

                    if current_event == "endpoint" {
                        if let Some(tx) = endpoint_tx.take() {
                            let _ = tx.send(current_data.clone());
                        }
                    } else if current_event == "message" && !current_data.is_empty() {
                        if let Ok(v) = serde_json::from_str::<Value>(&current_data) {
                            let _ = event_tx.send(v);
                        }
                    }

                    current_event.clear();
                    current_data.clear();
                }
            }
        });

        // Wait for the endpoint event to get our session ID.
        let endpoint_path = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            endpoint_rx,
        )
        .await
        .expect("timed out waiting for endpoint event")
        .expect("endpoint channel closed");

        // The endpoint event data is `/message?sessionId=<uuid>`.
        let session_id = endpoint_path
            .split("sessionId=")
            .nth(1)
            .unwrap_or("")
            .to_string();
        assert!(!session_id.is_empty(), "session ID must not be empty");

        McpSession {
            port,
            session_id,
            client,
            event_rx,
            _shutdown: shutdown,
        }
    }

    /// POST a JSON-RPC request and wait for the matching response on the SSE stream.
    async fn call(&mut self, id: u64, method: &str, params: Value) -> Value {
        let body = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });

        let url = format!(
            "http://127.0.0.1:{}/message?sessionId={}",
            self.port, self.session_id
        );
        let status = self
            .client
            .post(&url)
            .json(&body)
            .send()
            .await
            .expect("POST /message")
            .status();
        assert!(
            status.is_success(),
            "POST /message should succeed, got {status}"
        );

        // Wait for the response on the SSE stream.
        tokio::time::timeout(std::time::Duration::from_secs(3), self.event_rx.recv())
            .await
            .expect("timed out waiting for SSE response")
            .expect("SSE event channel closed")
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// MCP server starts and responds to the initialize handshake.
#[tokio::test]
async fn test_initialize_handshake() {
    let port = next_port();
    let mut session = McpSession::connect(port).await;

    let resp = session
        .call(
            1,
            "initialize",
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "integration-test", "version": "0.0.0" }
            }),
        )
        .await;

    assert_eq!(resp["id"], json!(1));
    assert!(resp.get("error").is_none(), "should not have error: {resp}");
    assert_eq!(resp["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(resp["result"]["serverInfo"]["name"], "tauri-agent-test");
}

/// tools/list returns exactly 6 tools with required fields.
#[tokio::test]
async fn test_tools_list() {
    let port = next_port();
    let mut session = McpSession::connect(port).await;

    let resp = session.call(1, "tools/list", json!({})).await;

    assert!(resp.get("error").is_none(), "should not have error: {resp}");
    let tools = resp["result"]["tools"]
        .as_array()
        .expect("tools should be an array");
    assert_eq!(tools.len(), 6, "should advertise 6 tools");

    let names: Vec<&str> = tools
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for expected in &["snapshot", "click", "fill", "screenshot", "navigate", "close"] {
        assert!(names.contains(expected), "missing tool: {expected}");
    }

    // Each tool must have name, description, and inputSchema.
    for tool in tools {
        assert!(tool["name"].is_string(), "tool missing name");
        assert!(tool["description"].is_string(), "tool missing description");
        assert!(!tool["inputSchema"].is_null(), "tool missing inputSchema");
    }
}

/// snapshot returns a non-empty ref tree with interactive elements.
#[tokio::test]
async fn test_snapshot_returns_ref_tree() {
    let port = next_port();
    let mut session = McpSession::connect(port).await;

    let resp = session
        .call(
            1,
            "tools/call",
            json!({ "name": "snapshot", "arguments": {} }),
        )
        .await;

    assert!(resp.get("error").is_none(), "should not have RPC error: {resp}");
    let content = &resp["result"]["content"];
    assert!(content.is_array(), "content should be array");
    let text = content[0]["text"].as_str().expect("content[0].text should be string");

    // The text is a JSON array of AccessibilityNode objects.
    let nodes: Value = serde_json::from_str(text).expect("snapshot output should be valid JSON");
    assert!(nodes.is_array(), "snapshot output should be a JSON array");

    let nodes_arr = nodes.as_array().unwrap();
    assert!(!nodes_arr.is_empty(), "snapshot should return at least one node");

    // There must be at least one node with a non-empty ref (i.e., an interactive element).
    fn has_interactive_ref(nodes: &Vec<Value>) -> bool {
        for n in nodes {
            // ElementRef is a serde newtype — serializes as a plain string "e1"
            if n["interactive"].as_bool().unwrap_or(false)
                && n["ref"].as_str().map(|s| !s.is_empty()).unwrap_or(false)
            {
                return true;
            }
            if let Some(children) = n["children"].as_array() {
                if has_interactive_ref(children) {
                    return true;
                }
            }
        }
        false
    }

    assert!(
        has_interactive_ref(nodes_arr),
        "snapshot must contain at least one interactive element with a ref"
    );
}

/// click tool succeeds when given a valid ref from a preceding snapshot.
#[tokio::test]
async fn test_click_after_snapshot() {
    let port = next_port();
    let mut session = McpSession::connect(port).await;

    // First call snapshot to populate the ref registry.
    let snap = session
        .call(
            1,
            "tools/call",
            json!({ "name": "snapshot", "arguments": {} }),
        )
        .await;

    let text = snap["result"]["content"][0]["text"]
        .as_str()
        .expect("snapshot text");
    let nodes: Value = serde_json::from_str(text).unwrap();

    // Find the first interactive element ref.
    fn find_first_ref(nodes: &Vec<Value>) -> Option<String> {
        for n in nodes {
            if n["interactive"].as_bool().unwrap_or(false) {
                // ElementRef is a serde newtype — serializes as a plain string
                if let Some(r) = n["ref"].as_str() {
                    if !r.is_empty() {
                        return Some(r.to_string());
                    }
                }
            }
            if let Some(children) = n["children"].as_array() {
                if let Some(r) = find_first_ref(children) {
                    return Some(r);
                }
            }
        }
        None
    }

    let ref_id = find_first_ref(nodes.as_array().unwrap())
        .expect("at least one interactive ref must be present after snapshot");

    // Now click that ref.
    let click_resp = session
        .call(
            2,
            "tools/call",
            json!({ "name": "click", "arguments": { "ref": ref_id } }),
        )
        .await;

    assert!(click_resp.get("error").is_none(), "click should not have RPC error: {click_resp}");
    assert_eq!(
        click_resp["result"]["isError"],
        json!(false),
        "click tool should succeed: {}",
        click_resp["result"]["content"][0]["text"]
    );

    // The response text should mention the ref.
    let click_text = click_resp["result"]["content"][0]["text"]
        .as_str()
        .expect("click text");
    assert!(
        click_text.contains(&ref_id),
        "click response should mention the ref: {click_text}"
    );
}

/// screenshot returns valid base64-encoded PNG data.
#[tokio::test]
async fn test_screenshot_returns_png_data() {
    let port = next_port();
    let mut session = McpSession::connect(port).await;

    let resp = session
        .call(
            1,
            "tools/call",
            json!({ "name": "screenshot", "arguments": {} }),
        )
        .await;

    assert!(resp.get("error").is_none(), "screenshot should not have RPC error: {resp}");
    assert_eq!(
        resp["result"]["isError"],
        json!(false),
        "screenshot tool should succeed"
    );

    let png_b64 = resp["result"]["content"][0]["text"]
        .as_str()
        .expect("screenshot text");
    assert!(!png_b64.is_empty(), "screenshot data must not be empty");
    assert_eq!(png_b64, FAKE_PNG_B64, "screenshot should return the mock PNG");
}

/// Stale ref returns a tool-level error (not an RPC error).
#[tokio::test]
async fn test_click_stale_ref_returns_tool_error() {
    let port = next_port();
    let mut session = McpSession::connect(port).await;

    let resp = session
        .call(
            1,
            "tools/call",
            json!({ "name": "click", "arguments": { "ref": "e999" } }),
        )
        .await;

    // The RPC call itself should succeed (no JSON-RPC error).
    assert!(resp.get("error").is_none(), "should not have JSON-RPC error: {resp}");
    // But the tool result should indicate an error.
    assert_eq!(
        resp["result"]["isError"],
        json!(true),
        "stale ref should produce a tool-level error"
    );
    let text = resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("");
    assert!(
        text.contains("Stale") || text.contains("stale") || text.contains("unknown"),
        "error message should mention stale/unknown ref: {text}"
    );
}
