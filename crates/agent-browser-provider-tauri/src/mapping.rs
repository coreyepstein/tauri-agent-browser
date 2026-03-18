//! Maps agent-browser commands to MCP tool call parameters.
//!
//! This module translates the agent-browser command vocabulary into the JSON
//! arguments expected by each MCP tool, and converts MCP `CallToolResult`
//! responses back into the output format agent-browser consumers expect.

use serde_json::Value;
use shared::mcp::CallToolResult;

// ---------------------------------------------------------------------------
// Command vocabulary
// ---------------------------------------------------------------------------

/// The six agent-browser command variants, each corresponding to one MCP tool.
#[derive(Debug, Clone, PartialEq)]
pub enum AgentBrowserCommand {
    /// Return a semantic DOM snapshot of the webview.
    Snapshot { interactive_only: bool },
    /// Click an element by its `@ref` identifier.
    Click { element_ref: String },
    /// Set the value of an input element by `@ref`.
    Fill { element_ref: String, value: String },
    /// Capture the webview as a PNG screenshot.
    Screenshot,
    /// Navigate the webview to the given URL.
    Navigate { url: String },
    /// Close the MCP session.
    Close,
}

// ---------------------------------------------------------------------------
// MCP call params
// ---------------------------------------------------------------------------

/// Tool name + arguments for an MCP `tools/call` request.
#[derive(Debug, Clone)]
pub struct McpCallParams {
    pub tool_name: String,
    pub arguments: Value,
}

/// Map an `AgentBrowserCommand` to the corresponding MCP tool call parameters.
pub fn map_command(cmd: &AgentBrowserCommand) -> McpCallParams {
    match cmd {
        AgentBrowserCommand::Snapshot { interactive_only } => McpCallParams {
            tool_name: "snapshot".into(),
            arguments: serde_json::json!({ "interactive_only": interactive_only }),
        },
        AgentBrowserCommand::Click { element_ref } => McpCallParams {
            tool_name: "click".into(),
            arguments: serde_json::json!({ "ref": element_ref }),
        },
        AgentBrowserCommand::Fill { element_ref, value } => McpCallParams {
            tool_name: "fill".into(),
            arguments: serde_json::json!({ "ref": element_ref, "value": value }),
        },
        AgentBrowserCommand::Screenshot => McpCallParams {
            tool_name: "screenshot".into(),
            arguments: serde_json::json!({}),
        },
        AgentBrowserCommand::Navigate { url } => McpCallParams {
            tool_name: "navigate".into(),
            arguments: serde_json::json!({ "url": url }),
        },
        AgentBrowserCommand::Close => McpCallParams {
            tool_name: "close".into(),
            arguments: serde_json::json!({}),
        },
    }
}

// ---------------------------------------------------------------------------
// Output type
// ---------------------------------------------------------------------------

/// Result of executing an agent-browser command.
#[derive(Debug, Clone)]
pub struct CommandOutput {
    /// Human-readable result text (snapshot tree, confirmation, or error message).
    pub text: String,
    /// Base64-encoded PNG bytes — only set for successful `Screenshot` commands.
    pub image_base64: Option<String>,
    /// True when the command resulted in an error.
    pub is_error: bool,
}

impl CommandOutput {
    /// Build a `CommandOutput` from an MCP `CallToolResult`.
    pub fn from_result(result: &CallToolResult, cmd: &AgentBrowserCommand) -> Self {
        let raw_text = result
            .content
            .first()
            .map(|c| c.text.clone())
            .unwrap_or_default();

        if result.is_error {
            return CommandOutput {
                text: raw_text,
                image_base64: None,
                is_error: true,
            };
        }

        match cmd {
            AgentBrowserCommand::Screenshot => CommandOutput {
                text: "<PNG screenshot captured>".into(),
                image_base64: Some(raw_text),
                is_error: false,
            },
            _ => CommandOutput {
                text: raw_text,
                image_base64: None,
                is_error: false,
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use shared::mcp::{CallToolContent, CallToolResult};

    // ── map_command ─────────────────────────────────────────────────────────

    #[test]
    fn test_map_snapshot_default() {
        let p = map_command(&AgentBrowserCommand::Snapshot { interactive_only: false });
        assert_eq!(p.tool_name, "snapshot");
        assert_eq!(p.arguments["interactive_only"], false);
    }

    #[test]
    fn test_map_snapshot_interactive() {
        let p = map_command(&AgentBrowserCommand::Snapshot { interactive_only: true });
        assert_eq!(p.tool_name, "snapshot");
        assert_eq!(p.arguments["interactive_only"], true);
    }

    #[test]
    fn test_map_click() {
        let p = map_command(&AgentBrowserCommand::Click {
            element_ref: "el-42".into(),
        });
        assert_eq!(p.tool_name, "click");
        assert_eq!(p.arguments["ref"], "el-42");
    }

    #[test]
    fn test_map_fill() {
        let p = map_command(&AgentBrowserCommand::Fill {
            element_ref: "el-7".into(),
            value: "hello@example.com".into(),
        });
        assert_eq!(p.tool_name, "fill");
        assert_eq!(p.arguments["ref"], "el-7");
        assert_eq!(p.arguments["value"], "hello@example.com");
    }

    #[test]
    fn test_map_screenshot() {
        let p = map_command(&AgentBrowserCommand::Screenshot);
        assert_eq!(p.tool_name, "screenshot");
        assert!(p.arguments.as_object().map_or(false, |o| o.is_empty()));
    }

    #[test]
    fn test_map_navigate() {
        let p = map_command(&AgentBrowserCommand::Navigate {
            url: "https://example.com".into(),
        });
        assert_eq!(p.tool_name, "navigate");
        assert_eq!(p.arguments["url"], "https://example.com");
    }

    #[test]
    fn test_map_close() {
        let p = map_command(&AgentBrowserCommand::Close);
        assert_eq!(p.tool_name, "close");
        assert!(p.arguments.as_object().map_or(false, |o| o.is_empty()));
    }

    // ── CommandOutput::from_result ───────────────────────────────────────────

    fn make_result(text: &str, is_error: bool) -> CallToolResult {
        CallToolResult {
            content: vec![CallToolContent {
                r#type: "text".into(),
                text: text.into(),
            }],
            is_error,
        }
    }

    #[test]
    fn test_output_snapshot_success() {
        let result = make_result("[button#el-1] Submit", false);
        let out = CommandOutput::from_result(
            &result,
            &AgentBrowserCommand::Snapshot { interactive_only: false },
        );
        assert!(!out.is_error);
        assert_eq!(out.text, "[button#el-1] Submit");
        assert!(out.image_base64.is_none());
    }

    #[test]
    fn test_output_click_success() {
        let result = make_result("Clicked el-1", false);
        let out = CommandOutput::from_result(
            &result,
            &AgentBrowserCommand::Click { element_ref: "el-1".into() },
        );
        assert!(!out.is_error);
        assert_eq!(out.text, "Clicked el-1");
        assert!(out.image_base64.is_none());
    }

    #[test]
    fn test_output_fill_success() {
        let result = make_result("Filled el-3", false);
        let out = CommandOutput::from_result(
            &result,
            &AgentBrowserCommand::Fill {
                element_ref: "el-3".into(),
                value: "test".into(),
            },
        );
        assert!(!out.is_error);
        assert!(out.image_base64.is_none());
    }

    #[test]
    fn test_output_screenshot_returns_base64() {
        let base64_png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        let result = make_result(base64_png, false);
        let out = CommandOutput::from_result(&result, &AgentBrowserCommand::Screenshot);
        assert!(!out.is_error);
        assert_eq!(out.text, "<PNG screenshot captured>");
        assert_eq!(out.image_base64.as_deref(), Some(base64_png));
    }

    #[test]
    fn test_output_navigate_success() {
        let result = make_result("Navigated to https://example.com", false);
        let out = CommandOutput::from_result(
            &result,
            &AgentBrowserCommand::Navigate { url: "https://example.com".into() },
        );
        assert!(!out.is_error);
        assert!(out.image_base64.is_none());
    }

    #[test]
    fn test_output_close_success() {
        let result = make_result("Session closed", false);
        let out = CommandOutput::from_result(&result, &AgentBrowserCommand::Close);
        assert!(!out.is_error);
        assert_eq!(out.text, "Session closed");
    }

    #[test]
    fn test_output_error_propagated() {
        let result = make_result("Ref not found: el-99", true);
        let out = CommandOutput::from_result(
            &result,
            &AgentBrowserCommand::Click { element_ref: "el-99".into() },
        );
        assert!(out.is_error);
        assert_eq!(out.text, "Ref not found: el-99");
        assert!(out.image_base64.is_none());
    }

    #[test]
    fn test_output_screenshot_error_no_base64() {
        let result = make_result("Screenshot failed: no webview", true);
        let out = CommandOutput::from_result(&result, &AgentBrowserCommand::Screenshot);
        assert!(out.is_error);
        assert!(out.image_base64.is_none());
    }
}
