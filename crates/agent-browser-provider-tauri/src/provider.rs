//! HTTP+SSE transport provider for the Tauri MCP plugin.
//!
//! Connects to the `tauri-plugin-agent-test` server running inside a Tauri app
//! and exposes each agent-browser command as an async method.
//!
//! ## Transport
//!
//! The plugin server (from US-002) uses the standard MCP HTTP+SSE transport:
//!
//! 1. `GET /sse` → long-lived SSE stream; server immediately sends an `endpoint`
//!    event containing the session URL, e.g. `/message?sessionId=<uuid>`.
//! 2. `POST /message?sessionId=<uuid>` → JSON-RPC 2.0 request body.
//! 3. Server sends the JSON-RPC response back on the SSE stream as a `message`
//!    event.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use futures_util::StreamExt;
use serde_json::Value;
use tokio::sync::{Mutex, mpsc};

use shared::mcp::{CallToolResult, JsonRpcRequest};

use crate::mapping::{AgentBrowserCommand, CommandOutput, map_command};

// ---------------------------------------------------------------------------
// Error type
// ---------------------------------------------------------------------------

/// Errors that can occur when using the provider.
#[derive(Debug)]
pub enum ProviderError {
    /// The Tauri MCP server is not running or is unreachable.
    NotRunning(String),
    /// A protocol-level error (unexpected response, timeout, etc.).
    Protocol(String),
    /// An HTTP transport error.
    Http(reqwest::Error),
}

impl std::fmt::Display for ProviderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProviderError::NotRunning(msg) => {
                write!(f, "Tauri MCP server not running: {msg}")
            }
            ProviderError::Protocol(msg) => write!(f, "Protocol error: {msg}"),
            ProviderError::Http(e) => write!(f, "HTTP error: {e}"),
        }
    }
}

impl std::error::Error for ProviderError {}

impl From<reqwest::Error> for ProviderError {
    fn from(e: reqwest::Error) -> Self {
        if e.is_connect() || e.is_timeout() {
            ProviderError::NotRunning(format!(
                "Cannot reach Tauri MCP server — is the Tauri app running? ({e})"
            ))
        } else {
            ProviderError::Http(e)
        }
    }
}

// ---------------------------------------------------------------------------
// SSE event
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct SseEvent {
    event_type: String,
    data: String,
}

/// Parse one SSE block (lines between two `\n\n`) into an event.
fn parse_sse_block(block: &str) -> Option<SseEvent> {
    let mut event_type = "message".to_string();
    let mut data_lines: Vec<&str> = Vec::new();

    for line in block.lines() {
        if line.starts_with(':') {
            // SSE comment — ignore
        } else if let Some(rest) = line.strip_prefix("event:") {
            event_type = rest.trim().to_string();
        } else if let Some(rest) = line.strip_prefix("data:") {
            data_lines.push(rest.trim());
        }
    }

    if data_lines.is_empty() {
        return None;
    }

    Some(SseEvent {
        event_type,
        data: data_lines.join("\n"),
    })
}

// ---------------------------------------------------------------------------
// Provider
// ---------------------------------------------------------------------------

/// Internal session state, live while the SSE connection is open.
struct Session {
    /// Absolute URL of the session's POST endpoint, e.g.
    /// `http://127.0.0.1:9876/message?sessionId=<uuid>`.
    post_url: String,
    /// Incoming SSE events from the background reader task.
    event_rx: mpsc::UnboundedReceiver<SseEvent>,
}

/// Provider that connects to a running Tauri MCP plugin via HTTP+SSE and
/// translates agent-browser commands into MCP tool calls.
///
/// # Usage
///
/// ```no_run
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// use agent_browser_provider_tauri::TauriProvider;
///
/// let mut provider = TauriProvider::new("127.0.0.1", 9876);
/// provider.connect().await?;
/// let output = provider.execute(agent_browser_provider_tauri::AgentBrowserCommand::Snapshot {
///     interactive_only: true,
/// }).await?;
/// println!("{}", output.text);
/// # Ok(())
/// # }
/// ```
pub struct TauriProvider {
    pub host: String,
    pub port: u16,
    client: reqwest::Client,
    session: Arc<Mutex<Option<Session>>>,
    next_id: Arc<AtomicU64>,
}

impl TauriProvider {
    /// Create a new provider targeting `host:port`.
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self {
            host: host.into(),
            port,
            client: reqwest::Client::new(),
            session: Arc::new(Mutex::new(None)),
            next_id: Arc::new(AtomicU64::new(1)),
        }
    }

    fn base_url(&self) -> String {
        format!("http://{}:{}", self.host, self.port)
    }

    // ── Connection ──────────────────────────────────────────────────────────

    /// Open the SSE connection and initialize the MCP session.
    ///
    /// Must be called before any command. Returns an error with a clear message
    /// if the Tauri MCP server is not reachable.
    pub async fn connect(&mut self) -> Result<(), ProviderError> {
        let sse_url = format!("{}/sse", self.base_url());
        log::debug!("Connecting to Tauri MCP server at {sse_url}");

        let response = self
            .client
            .get(&sse_url)
            .send()
            .await
            .map_err(|e| {
                if e.is_connect() {
                    ProviderError::NotRunning(format!(
                        "Cannot connect to Tauri MCP server at {}:{}. \
                         Make sure the Tauri app is running with the \
                         tauri-plugin-agent-test plugin loaded.",
                        self.host, self.port
                    ))
                } else {
                    ProviderError::from(e)
                }
            })?;

        // Channel for SSE events
        let (tx, mut rx) = mpsc::unbounded_channel::<SseEvent>();

        // Background task: stream SSE bytes → parsed events
        let mut byte_stream = response.bytes_stream();
        tokio::spawn(async move {
            let mut buf = String::new();
            while let Some(chunk) = byte_stream.next().await {
                match chunk {
                    Ok(bytes) => {
                        if let Ok(text) = std::str::from_utf8(&bytes) {
                            buf.push_str(text);
                            // Extract complete events (terminated by \n\n)
                            while let Some(pos) = buf.find("\n\n") {
                                let block = buf[..pos].to_string();
                                buf = buf[pos + 2..].to_string();
                                if let Some(event) = parse_sse_block(&block) {
                                    log::trace!("SSE event: {} {:?}", event.event_type, event.data);
                                    let _ = tx.send(event);
                                }
                            }
                        }
                    }
                    Err(e) => {
                        log::warn!("SSE stream error: {e}");
                        break;
                    }
                }
            }
            log::debug!("SSE reader task exited");
        });

        // Wait for the `endpoint` event (server-assigned session path)
        let endpoint_path = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            async {
                loop {
                    match rx.recv().await {
                        Some(ev) if ev.event_type == "endpoint" => return Ok(ev.data),
                        Some(_) => continue,
                        None => {
                            return Err(ProviderError::Protocol(
                                "SSE stream closed before endpoint event".into(),
                            ))
                        }
                    }
                }
            },
        )
        .await
        .map_err(|_| {
            ProviderError::NotRunning(format!(
                "Timeout waiting for endpoint event from {}:{}",
                self.host, self.port
            ))
        })??;

        let post_url = format!("{}{}", self.base_url(), endpoint_path);
        log::debug!("Session endpoint: {post_url}");

        // Store session
        *self.session.lock().await = Some(Session { post_url, event_rx: rx });

        // Send MCP initialize request
        self.send_rpc(
            "initialize",
            Some(serde_json::json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {
                    "name": "agent-browser-provider-tauri",
                    "version": env!("CARGO_PKG_VERSION")
                }
            })),
        )
        .await?;

        log::debug!("MCP session initialized");
        Ok(())
    }

    // ── RPC transport ────────────────────────────────────────────────────────

    /// Send a JSON-RPC 2.0 request and await the matching response from the
    /// SSE stream. Requests are matched by their `id` field.
    async fn send_rpc(
        &self,
        method: &str,
        params: Option<Value>,
    ) -> Result<Value, ProviderError> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(serde_json::json!(id)),
            method: method.into(),
            params,
        };

        let mut session = self.session.lock().await;
        let sess = session
            .as_mut()
            .ok_or_else(|| ProviderError::Protocol("Not connected — call connect() first".into()))?;

        // POST the request
        self.client
            .post(&sess.post_url)
            .json(&request)
            .send()
            .await?;

        // Wait for the matching response on the SSE stream
        let response_value = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            async {
                let expected_id = serde_json::json!(id);
                loop {
                    match sess.event_rx.recv().await {
                        Some(ev) if ev.event_type == "message" => {
                            if let Ok(v) = serde_json::from_str::<Value>(&ev.data) {
                                if v.get("id") == Some(&expected_id) {
                                    return Ok(v);
                                }
                                // Different id — keep waiting (e.g. server notification)
                            }
                        }
                        Some(_) => continue,
                        None => {
                            return Err(ProviderError::Protocol(
                                "SSE stream closed while waiting for response".into(),
                            ))
                        }
                    }
                }
            },
        )
        .await
        .map_err(|_| {
            ProviderError::Protocol(format!("Timeout waiting for response to '{method}'"))
        })??;

        Ok(response_value)
    }

    // ── Tool call ─────────────────────────────────────────────────────────

    /// Call an MCP tool and return the parsed `CallToolResult`.
    async fn call_tool(
        &self,
        name: &str,
        arguments: Value,
    ) -> Result<CallToolResult, ProviderError> {
        let response = self
            .send_rpc(
                "tools/call",
                Some(serde_json::json!({ "name": name, "arguments": arguments })),
            )
            .await?;

        if let Some(error) = response.get("error") {
            return Err(ProviderError::Protocol(format!(
                "MCP error: {}",
                error.get("message").and_then(|m| m.as_str()).unwrap_or("unknown")
            )));
        }

        let result = response
            .get("result")
            .ok_or_else(|| ProviderError::Protocol("No result in tools/call response".into()))?;

        serde_json::from_value::<CallToolResult>(result.clone()).map_err(|e| {
            ProviderError::Protocol(format!("Failed to parse CallToolResult: {e}"))
        })
    }

    // ── Public command API ────────────────────────────────────────────────

    /// Execute an `AgentBrowserCommand` and return a `CommandOutput`.
    pub async fn execute(
        &self,
        cmd: AgentBrowserCommand,
    ) -> Result<CommandOutput, ProviderError> {
        let params = map_command(&cmd);
        let result = self.call_tool(&params.tool_name, params.arguments).await?;
        Ok(CommandOutput::from_result(&result, &cmd))
    }

    /// Snapshot the webview DOM.
    pub async fn snapshot(&self, interactive_only: bool) -> Result<CommandOutput, ProviderError> {
        self.execute(AgentBrowserCommand::Snapshot { interactive_only }).await
    }

    /// Click an element by `@ref`.
    pub async fn click(&self, element_ref: impl Into<String>) -> Result<CommandOutput, ProviderError> {
        self.execute(AgentBrowserCommand::Click { element_ref: element_ref.into() }).await
    }

    /// Fill an input element by `@ref`.
    pub async fn fill(
        &self,
        element_ref: impl Into<String>,
        value: impl Into<String>,
    ) -> Result<CommandOutput, ProviderError> {
        self.execute(AgentBrowserCommand::Fill {
            element_ref: element_ref.into(),
            value: value.into(),
        })
        .await
    }

    /// Capture the webview as a PNG screenshot.
    pub async fn screenshot(&self) -> Result<CommandOutput, ProviderError> {
        self.execute(AgentBrowserCommand::Screenshot).await
    }

    /// Navigate the webview to a URL.
    pub async fn navigate(&self, url: impl Into<String>) -> Result<CommandOutput, ProviderError> {
        self.execute(AgentBrowserCommand::Navigate { url: url.into() }).await
    }

    /// Close the MCP session.
    pub async fn close(&self) -> Result<CommandOutput, ProviderError> {
        self.execute(AgentBrowserCommand::Close).await
    }
}
