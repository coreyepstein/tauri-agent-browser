//! Tool dispatch stubs — each tool returns a placeholder response.

use serde_json::Value;
use shared::mcp::CallToolResult;
use shared::tools::{ClickInput, FillInput, NavigateInput, CallToolParams};

/// Dispatch a tools/call to the appropriate stub handler.
pub fn dispatch(params: &CallToolParams) -> CallToolResult {
    match params.name.as_str() {
        "snapshot" => handle_snapshot(),
        "click"    => handle_click(params.arguments.as_ref()),
        "fill"     => handle_fill(params.arguments.as_ref()),
        "screenshot" => handle_screenshot(),
        "navigate" => handle_navigate(params.arguments.as_ref()),
        "close"    => handle_close(),
        other => CallToolResult::error(format!("Unknown tool: {other}")),
    }
}

fn handle_snapshot() -> CallToolResult {
    CallToolResult::text(r#"{"type":"snapshot","nodes":[]}"#)
}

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
