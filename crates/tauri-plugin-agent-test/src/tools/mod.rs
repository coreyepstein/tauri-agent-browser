//! Tool dispatch — async, with WebviewBridge + RefRegistry.

pub mod click;
pub mod fill;
pub mod snapshot;

use std::sync::Arc;
use tokio::sync::Mutex;

use shared::mcp::CallToolResult;
use shared::tools::{CallToolParams, NavigateInput};

use crate::refs::RefRegistry;
use crate::webview::WebviewBridge;

// ---------------------------------------------------------------------------
// Public dispatch entry-point (async)
// ---------------------------------------------------------------------------

/// Dispatch a tools/call to the appropriate handler.
pub async fn dispatch(
    params: &CallToolParams,
    bridge: Arc<dyn WebviewBridge>,
    refs: Arc<Mutex<RefRegistry>>,
) -> CallToolResult {
    match params.name.as_str() {
        "snapshot"   => snapshot::handle(params.arguments.as_ref(), Arc::clone(&bridge), Arc::clone(&refs)).await,
        "click"      => click::handle(params.arguments.as_ref(), Arc::clone(&bridge), Arc::clone(&refs)).await,
        "fill"       => fill::handle(params.arguments.as_ref(), bridge, refs).await,
        "screenshot" => handle_screenshot(),
        "navigate"   => handle_navigate(params.arguments.as_ref()),
        "close"      => handle_close(),
        other        => CallToolResult::error(format!("Unknown tool: {other}")),
    }
}

// ---------------------------------------------------------------------------
// Stub handlers (to be replaced in US-005)
// ---------------------------------------------------------------------------

fn handle_screenshot() -> CallToolResult {
    CallToolResult::text("screenshot stub: no webview connected")
}

fn handle_navigate(args: Option<&serde_json::Value>) -> CallToolResult {
    match args.and_then(|v| serde_json::from_value::<NavigateInput>(v.clone()).ok()) {
        Some(input) => CallToolResult::text(format!("Navigated to {}", input.url)),
        None => CallToolResult::error("navigate requires `url` argument"),
    }
}

fn handle_close() -> CallToolResult {
    CallToolResult::text("Session closed")
}
