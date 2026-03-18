//! `close` tool — signals the end of the MCP session.
//!
//! This tool does not directly tear down the MCP server; that is handled by
//! `ShutdownHandle` in `lib.rs` which fires when the Tauri app closes.
//! Instead it sends a confirmation message to the AI agent so the client knows
//! the session was cleanly acknowledged, and logs the closure for observability.

use shared::mcp::CallToolResult;

// ---------------------------------------------------------------------------
// Handler
// ---------------------------------------------------------------------------

pub fn handle() -> CallToolResult {
    log::info!("agent-test: close tool called — MCP session terminating");
    CallToolResult::text("Session closed")
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_close_returns_success() {
        let result = handle();
        assert!(!result.is_error, "close should not produce an error");
    }

    #[test]
    fn test_close_message_contains_closed() {
        let result = handle();
        assert!(
            result.content[0].text.to_lowercase().contains("closed"),
            "result should mention 'closed': {}",
            result.content[0].text
        );
    }

    #[test]
    fn test_close_has_text_content() {
        let result = handle();
        assert!(!result.content.is_empty(), "close should have content");
        assert_eq!(result.content[0].r#type, "text", "content type should be text");
    }

    #[test]
    fn test_close_is_idempotent() {
        let r1 = handle();
        let r2 = handle();
        assert_eq!(r1.content[0].text, r2.content[0].text, "close should be idempotent");
        assert_eq!(r1.is_error, r2.is_error);
    }

    #[test]
    fn test_close_not_an_error_result() {
        let result = handle();
        assert_eq!(result.is_error, false);
    }
}
