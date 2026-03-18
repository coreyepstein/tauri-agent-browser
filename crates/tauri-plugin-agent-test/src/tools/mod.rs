//! Tool dispatch — async, with WebviewBridge + RefRegistry.

pub mod click;
pub mod close;
pub mod fill;
pub mod navigate;
pub mod screenshot;
pub mod snapshot;

use std::sync::Arc;
use tokio::sync::Mutex;

use shared::mcp::CallToolResult;
use shared::tools::CallToolParams;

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
        "fill"       => fill::handle(params.arguments.as_ref(), Arc::clone(&bridge), Arc::clone(&refs)).await,
        "screenshot" => screenshot::handle(params.arguments.as_ref(), Arc::clone(&bridge)).await,
        "navigate"   => navigate::handle(params.arguments.as_ref(), Arc::clone(&bridge), Arc::clone(&refs)).await,
        "close"      => close::handle(),
        other        => CallToolResult::error(format!("Unknown tool: {other}")),
    }
}
