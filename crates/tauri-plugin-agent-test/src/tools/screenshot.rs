//! `screenshot` tool — captures webview content as a base64-encoded PNG.
//!
//! Flow:
//!   1. Call `WebviewBridge::screenshot()`.
//!   2. Strip surrounding quotes if Tauri double-encoded the string payload.
//!   3. Validate the result is non-empty.
//!   4. Return the base64 PNG string as a `CallToolResult`.

use std::sync::Arc;

use serde_json::Value;

use shared::mcp::CallToolResult;

use crate::webview::{WebviewBridge, WebviewError};

// ---------------------------------------------------------------------------
// Handler
// ---------------------------------------------------------------------------

pub async fn handle(
    _args: Option<&Value>,
    bridge: Arc<dyn WebviewBridge>,
) -> CallToolResult {
    match bridge.screenshot().await {
        Ok(raw) => {
            // Tauri event payloads sometimes JSON-encode the string a second time,
            // producing outer quotes.  Strip them if present.
            let trimmed = raw.trim();
            let b64 = if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
                trimmed.trim_matches('"')
            } else {
                trimmed
            };
            if b64.is_empty() {
                return CallToolResult::error("Screenshot returned empty data");
            }
            CallToolResult::text(b64)
        }
        Err(WebviewError::NoWebview) => {
            CallToolResult::error("No webview available — is the Tauri app running?")
        }
        Err(e) => CallToolResult::error(format!("Screenshot failed: {e}")),
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::webview::{WebviewBridge, WebviewError};
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;

    // -----------------------------------------------------------------------
    // Mock bridges
    // -----------------------------------------------------------------------

    /// A minimal valid 1×1 white PNG encoded in base64 (for test assertions).
    const FAKE_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

    struct OkBridge {
        b64: String,
    }

    impl WebviewBridge for OkBridge {
        fn eval_with_result(
            &self,
            _js: &str,
        ) -> Pin<Box<dyn Future<Output = Result<String, WebviewError>> + Send + '_>> {
            Box::pin(async { Ok("{}".into()) })
        }

        fn screenshot(
            &self,
        ) -> Pin<Box<dyn Future<Output = Result<String, WebviewError>> + Send + '_>> {
            let b = self.b64.clone();
            Box::pin(async move { Ok(b) })
        }
    }

    struct NoWebviewBridge;

    impl WebviewBridge for NoWebviewBridge {
        fn eval_with_result(
            &self,
            _js: &str,
        ) -> Pin<Box<dyn Future<Output = Result<String, WebviewError>> + Send + '_>> {
            Box::pin(async { Err(WebviewError::NoWebview) })
        }

        fn screenshot(
            &self,
        ) -> Pin<Box<dyn Future<Output = Result<String, WebviewError>> + Send + '_>> {
            Box::pin(async { Err(WebviewError::NoWebview) })
        }
    }

    struct ErrorBridge;

    impl WebviewBridge for ErrorBridge {
        fn eval_with_result(
            &self,
            _js: &str,
        ) -> Pin<Box<dyn Future<Output = Result<String, WebviewError>> + Send + '_>> {
            Box::pin(async { Ok("{}".into()) })
        }

        fn screenshot(
            &self,
        ) -> Pin<Box<dyn Future<Output = Result<String, WebviewError>> + Send + '_>> {
            Box::pin(async { Err(WebviewError::EvalFailed("Canvas error".into())) })
        }
    }

    // -----------------------------------------------------------------------
    // Tests
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn test_screenshot_success() {
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge {
            b64: FAKE_PNG_B64.into(),
        });
        let result = handle(None, bridge).await;
        assert!(!result.is_error, "should succeed: {}", result.content[0].text);
        assert!(!result.content[0].text.is_empty());
    }

    #[tokio::test]
    async fn test_screenshot_returns_base64_content() {
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge {
            b64: FAKE_PNG_B64.into(),
        });
        let result = handle(None, bridge).await;
        assert!(!result.is_error);
        assert_eq!(result.content[0].text, FAKE_PNG_B64);
    }

    #[tokio::test]
    async fn test_screenshot_strips_outer_quotes() {
        // Simulate Tauri double-encoding the string payload.
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge {
            b64: format!(r#""{}""#, FAKE_PNG_B64),
        });
        let result = handle(None, bridge).await;
        assert!(!result.is_error, "should succeed even with outer quotes");
        assert!(
            !result.content[0].text.starts_with('"'),
            "outer quotes should be stripped"
        );
    }

    #[tokio::test]
    async fn test_screenshot_no_webview() {
        let bridge: Arc<dyn WebviewBridge> = Arc::new(NoWebviewBridge);
        let result = handle(None, bridge).await;
        assert!(result.is_error, "no webview should error");
        assert!(result.content[0].text.contains("No webview available"));
    }

    #[tokio::test]
    async fn test_screenshot_bridge_error() {
        let bridge: Arc<dyn WebviewBridge> = Arc::new(ErrorBridge);
        let result = handle(None, bridge).await;
        assert!(result.is_error, "bridge error should produce error result");
        assert!(result.content[0].text.contains("Screenshot failed"));
    }

    #[tokio::test]
    async fn test_screenshot_empty_data_error() {
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge { b64: "".into() });
        let result = handle(None, bridge).await;
        assert!(result.is_error, "empty screenshot data should error");
        assert!(result.content[0].text.contains("empty"));
    }

    #[tokio::test]
    async fn test_screenshot_args_ignored() {
        // screenshot takes no meaningful args — extra args should be silently ignored.
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge {
            b64: FAKE_PNG_B64.into(),
        });
        let args = serde_json::json!({ "unexpected": "param" });
        let result = handle(Some(&args), bridge).await;
        assert!(!result.is_error, "extra args should not cause error");
    }
}
