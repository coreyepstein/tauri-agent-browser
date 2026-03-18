//! Tool dispatch — async, with WebviewBridge + RefRegistry.
//!
//! IMPORTANT: This file is `src/tools/mod.rs`. The pre-existing `src/tools.rs`
//! must be deleted for the workspace to compile without E0584. To fix:
//!
//!   git rm crates/tauri-plugin-agent-test/src/tools.rs
//!
//! After that deletion, `mod tools;` in `lib.rs` will resolve to this file,
//! and `lib.rs` must also be updated to declare `mod refs;` and `mod webview;`.

pub mod snapshot;

use std::sync::Arc;
use tokio::sync::Mutex;

use serde_json::Value;
use shared::mcp::CallToolResult;
use shared::tools::{CallToolParams, ClickInput, FillInput, NavigateInput};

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
        "snapshot"   => snapshot::handle(params.arguments.as_ref(), bridge, refs).await,
        "click"      => handle_click(params.arguments.as_ref()),
        "fill"       => handle_fill(params.arguments.as_ref()),
        "screenshot" => handle_screenshot(),
        "navigate"   => handle_navigate(params.arguments.as_ref()),
        "close"      => handle_close(),
        other        => CallToolResult::error(format!("Unknown tool: {other}")),
    }
}

// ---------------------------------------------------------------------------
// Stub handlers (unchanged from US-002)
// ---------------------------------------------------------------------------

fn handle_click(args: Option<&Value>) -> CallToolResult {
    match args.and_then(|v| serde_json::from_value::<ClickInput>(v.clone()).ok()) {
        Some(input) => CallToolResult::text(format!("Clicked element ref={}", input.r#ref)),
        None => CallToolResult::error("click requires `ref` argument"),
    }
}

fn handle_fill(args: Option<&Value>) -> CallToolResult {
    match args.and_then(|v| serde_json::from_value::<FillInput>(v.clone()).ok()) {
        Some(input) => CallToolResult::text(format!(
            "Filled ref={} with value={}",
            input.r#ref, input.value
        )),
        None => CallToolResult::error("fill requires `ref` and `value` arguments"),
    }
}

fn handle_screenshot() -> CallToolResult {
    CallToolResult::text("screenshot stub: no webview connected")
}

fn handle_navigate(args: Option<&Value>) -> CallToolResult {
    match args.and_then(|v| serde_json::from_value::<NavigateInput>(v.clone()).ok()) {
        Some(input) => CallToolResult::text(format!("Navigated to {}", input.url)),
        None => CallToolResult::error("navigate requires `url` argument"),
    }
}

fn handle_close() -> CallToolResult {
    CallToolResult::text("Session closed")
}
