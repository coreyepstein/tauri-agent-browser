//! `navigate` tool — loads a URL in the webview and waits for the page to load.
//!
//! Flow:
//!   1. Parse `NavigateInput` to get the URL string.
//!   2. Validate the URL (must be http:// or https://).
//!   3. Call `WebviewBridge::navigate_to(url)`.
//!   4. On success, invalidate the `RefRegistry` (old refs are stale after nav).
//!   5. Return a confirmation or error.

use std::sync::Arc;

use serde_json::Value;
use tokio::sync::Mutex;

use shared::mcp::CallToolResult;
use shared::tools::NavigateInput;

use crate::refs::RefRegistry;
use crate::webview::{WebviewBridge, WebviewError};

// ---------------------------------------------------------------------------
// URL validation
// ---------------------------------------------------------------------------

/// Validate that `url` is a non-empty http/https URL.
///
/// Returns `Err(message)` if the URL is rejected, `Ok(())` otherwise.
pub(crate) fn validate_url(url: &str) -> Result<(), String> {
    if url.is_empty() {
        return Err("URL must not be empty".into());
    }
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err(format!(
            "URL must begin with http:// or https://; got: {url}"
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Handler
// ---------------------------------------------------------------------------

pub async fn handle(
    args: Option<&Value>,
    bridge: Arc<dyn WebviewBridge>,
    refs: Arc<Mutex<RefRegistry>>,
) -> CallToolResult {
    // Parse input.
    let input: NavigateInput = match args.and_then(|v| serde_json::from_value(v.clone()).ok()) {
        Some(i) => i,
        None => return CallToolResult::error("navigate requires a `url` argument"),
    };

    // Validate URL before touching the webview.
    if let Err(msg) = validate_url(&input.url) {
        return CallToolResult::error(msg);
    }

    // Execute navigation.
    match bridge.navigate_to(&input.url).await {
        Ok(()) => {
            // Invalidate the ref registry — all old element refs are stale
            // because the new page has a different DOM.
            refs.lock().await.invalidate();
            CallToolResult::text(format!("Navigated to {}", input.url))
        }
        Err(WebviewError::NoWebview) => {
            CallToolResult::error("No webview available — is the Tauri app running?")
        }
        Err(e) => CallToolResult::error(format!("Navigate failed: {e}")),
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::refs::RefRegistry;
    use crate::webview::{WebviewBridge, WebviewError};
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;
    use tokio::sync::Mutex;

    // -----------------------------------------------------------------------
    // Mock bridges
    // -----------------------------------------------------------------------

    struct OkBridge;

    impl WebviewBridge for OkBridge {
        fn eval_with_result(
            &self,
            _js: &str,
        ) -> Pin<Box<dyn Future<Output = Result<String, WebviewError>> + Send + '_>> {
            Box::pin(async { Ok("{}".into()) })
        }

        fn navigate_to(
            &self,
            _url: &str,
        ) -> Pin<Box<dyn Future<Output = Result<(), WebviewError>> + Send + '_>> {
            Box::pin(async { Ok(()) })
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

        fn navigate_to(
            &self,
            _url: &str,
        ) -> Pin<Box<dyn Future<Output = Result<(), WebviewError>> + Send + '_>> {
            Box::pin(async { Err(WebviewError::NoWebview) })
        }
    }

    // -----------------------------------------------------------------------
    // URL validation unit tests
    // -----------------------------------------------------------------------

    #[test]
    fn test_validate_url_empty_string() {
        assert!(validate_url("").is_err(), "empty URL should fail");
    }

    #[test]
    fn test_validate_url_no_scheme() {
        assert!(validate_url("example.com").is_err());
        assert!(validate_url("example.com/path").is_err());
    }

    #[test]
    fn test_validate_url_non_http_scheme() {
        assert!(validate_url("ftp://example.com").is_err());
        assert!(validate_url("file:///path/to/file").is_err());
        assert!(validate_url("ws://localhost:9876").is_err());
    }

    #[test]
    fn test_validate_url_valid_http() {
        assert!(validate_url("http://example.com").is_ok());
        assert!(validate_url("http://localhost:1420").is_ok());
        assert!(validate_url("http://localhost:1420/path?query=1#hash").is_ok());
    }

    #[test]
    fn test_validate_url_valid_https() {
        assert!(validate_url("https://app.example.com/dashboard").is_ok());
        assert!(validate_url("https://example.com/path?q=1").is_ok());
    }

    #[test]
    fn test_validate_url_error_message_includes_schemes() {
        let err = validate_url("example.com").unwrap_err();
        assert!(err.contains("http://"), "error should mention http://");
        assert!(err.contains("https://"), "error should mention https://");
    }

    // -----------------------------------------------------------------------
    // Handler integration tests
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn test_navigate_missing_url_arg() {
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge);
        let refs = Arc::new(Mutex::new(RefRegistry::new()));
        let args = serde_json::json!({});
        let result = handle(Some(&args), bridge, refs).await;
        assert!(result.is_error, "missing url should error");
        assert!(result.content[0].text.contains("navigate requires"));
    }

    #[tokio::test]
    async fn test_navigate_no_args() {
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge);
        let refs = Arc::new(Mutex::new(RefRegistry::new()));
        let result = handle(None, bridge, refs).await;
        assert!(result.is_error, "no args should error");
    }

    #[tokio::test]
    async fn test_navigate_invalid_url_no_scheme() {
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge);
        let refs = Arc::new(Mutex::new(RefRegistry::new()));
        let args = serde_json::json!({ "url": "example.com" });
        let result = handle(Some(&args), bridge, refs).await;
        assert!(result.is_error, "invalid URL should error before reaching bridge");
        assert!(result.content[0].text.contains("http://"));
    }

    #[tokio::test]
    async fn test_navigate_invalid_url_empty() {
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge);
        let refs = Arc::new(Mutex::new(RefRegistry::new()));
        let args = serde_json::json!({ "url": "" });
        let result = handle(Some(&args), bridge, refs).await;
        assert!(result.is_error, "empty URL should error");
    }

    #[tokio::test]
    async fn test_navigate_success() {
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge);
        let refs = Arc::new(Mutex::new(RefRegistry::new()));
        let args = serde_json::json!({ "url": "https://example.com" });
        let result = handle(Some(&args), bridge, refs).await;
        assert!(!result.is_error, "valid navigate should succeed: {}", result.content[0].text);
        assert!(result.content[0].text.contains("Navigated to"));
        assert!(result.content[0].text.contains("https://example.com"));
    }

    #[tokio::test]
    async fn test_navigate_invalidates_refs_on_success() {
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge);
        let refs = Arc::new(Mutex::new(RefRegistry::new()));

        // Pre-populate registry with some refs.
        {
            let mut r = refs.lock().await;
            r.assign("body>nav>a");
            r.assign("body>main>button");
            r.assign("body>form>input");
        }

        let args = serde_json::json!({ "url": "https://example.com/page2" });
        let result = handle(Some(&args), bridge, refs.clone()).await;
        assert!(!result.is_error);

        // All refs should be invalidated after navigation.
        let r = refs.lock().await;
        assert_eq!(r.lookup("e1"), None, "e1 should be invalidated");
        assert_eq!(r.lookup("e2"), None, "e2 should be invalidated");
        assert_eq!(r.lookup("e3"), None, "e3 should be invalidated");
    }

    #[tokio::test]
    async fn test_navigate_does_not_invalidate_refs_on_failure() {
        let bridge: Arc<dyn WebviewBridge> = Arc::new(NoWebviewBridge);
        let refs = Arc::new(Mutex::new(RefRegistry::new()));

        // Pre-populate registry.
        refs.lock().await.assign("body>button");

        let args = serde_json::json!({ "url": "https://example.com" });
        let result = handle(Some(&args), bridge, refs.clone()).await;
        assert!(result.is_error, "no webview should error");

        // Refs should NOT be invalidated on failure.
        assert!(
            refs.lock().await.lookup("e1").is_some(),
            "refs should be preserved when navigate fails"
        );
    }

    #[tokio::test]
    async fn test_navigate_no_webview() {
        let bridge: Arc<dyn WebviewBridge> = Arc::new(NoWebviewBridge);
        let refs = Arc::new(Mutex::new(RefRegistry::new()));
        let args = serde_json::json!({ "url": "https://example.com" });
        let result = handle(Some(&args), bridge, refs).await;
        assert!(result.is_error, "no webview should error");
        assert!(result.content[0].text.contains("No webview available"));
    }

    #[tokio::test]
    async fn test_navigate_localhost_url_is_valid() {
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge);
        let refs = Arc::new(Mutex::new(RefRegistry::new()));
        let args = serde_json::json!({ "url": "http://localhost:1420" });
        let result = handle(Some(&args), bridge, refs).await;
        assert!(!result.is_error, "localhost http URL should be accepted");
    }
}
