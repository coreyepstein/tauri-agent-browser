//! `click` tool — dispatches a click event sequence on an element by @ref.
//!
//! Flow:
//!   1. Parse `ClickInput` to get the ref string.
//!   2. Look up the DOM path in the `RefRegistry`.
//!   3. Inject JS into the webview to:
//!      a. Resolve the element from the path.
//!      b. Dispatch mousedown → mouseup → click events.
//!   4. Return a confirmation or error.

use std::sync::Arc;

use serde_json::Value;
use tokio::sync::Mutex;

use shared::mcp::CallToolResult;
use shared::tools::ClickInput;

use crate::refs::RefRegistry;
use crate::webview::{WebviewBridge, WebviewError};

// ---------------------------------------------------------------------------
// JS click snippet template
// ---------------------------------------------------------------------------

/// JavaScript template injected into the webview to fire a click sequence.
///
/// `{path_json}` is replaced with a JSON-encoded string literal before injection,
/// ensuring that paths containing special characters are safe to embed in JS.
const JS_CLICK_TEMPLATE: &str = r#"
(function() {
    var path = {path_json};

    function resolveByPath(pathStr) {
        var parts = pathStr.split('>');
        var el = null;
        for (var i = 0; i < parts.length; i++) {
            var part = parts[i];
            var m = part.match(/^([a-z0-9]+)(?:\[(\d+)\])?$/);
            if (!m) return null;
            var tag = m[1];
            var idx = m[2] ? parseInt(m[2], 10) : 0;
            if (tag === 'body') { el = document.body; continue; }
            if (!el) return null;
            var matching = [];
            for (var j = 0; j < el.children.length; j++) {
                if (el.children[j].tagName.toLowerCase() === tag) {
                    matching.push(el.children[j]);
                }
            }
            if (idx >= matching.length) return null;
            el = matching[idx];
        }
        return el;
    }

    var el = resolveByPath(path);
    if (!el) {
        return JSON.stringify({ error: 'Element not found for path: ' + path });
    }

    el.dispatchEvent(new MouseEvent('mousedown', { bubbles: true, cancelable: true, view: window }));
    el.dispatchEvent(new MouseEvent('mouseup',   { bubbles: true, cancelable: true, view: window }));
    el.dispatchEvent(new MouseEvent('click',     { bubbles: true, cancelable: true, view: window }));

    return JSON.stringify({ ok: true, tag: el.tagName.toLowerCase(), path: path });
})()
"#;

// ---------------------------------------------------------------------------
// Handler
// ---------------------------------------------------------------------------

pub async fn handle(
    args: Option<&Value>,
    bridge: Arc<dyn WebviewBridge>,
    refs: Arc<Mutex<RefRegistry>>,
) -> CallToolResult {
    // Parse input.
    let input: ClickInput = match args.and_then(|v| serde_json::from_value(v.clone()).ok()) {
        Some(i) => i,
        None => return CallToolResult::error("click requires a `ref` argument"),
    };

    // Resolve ref → DOM path.
    let path = {
        let registry = refs.lock().await;
        match registry.lookup(&input.r#ref) {
            Some(p) => p.to_string(),
            None => {
                return CallToolResult::error(format!(
                    "Stale or unknown ref: {} — run snapshot first",
                    input.r#ref
                ))
            }
        }
    };

    // Encode path as a JSON string literal for safe JS injection.
    let path_json = serde_json::to_string(&path).unwrap_or_else(|_| format!(r#""{}""#, path));
    let js = JS_CLICK_TEMPLATE.replace("{path_json}", &path_json);

    // Execute in the webview.
    let raw = match bridge.eval_with_result(&js).await {
        Ok(r) => r,
        Err(WebviewError::NoWebview) => {
            return CallToolResult::error("No webview available — is the Tauri app running?");
        }
        Err(e) => return CallToolResult::error(format!("Webview eval failed: {e}")),
    };

    // Check for JS-reported errors (the JS returns a JSON object with `error` key on failure).
    let trimmed = raw.trim();
    let trimmed_unquoted = trimmed.trim_matches('"');
    if trimmed.contains(r#""error""#) || trimmed_unquoted.contains(r#""error""#) {
        let json_str = if trimmed.starts_with('"') && trimmed.ends_with('"') {
            trimmed_unquoted
        } else {
            trimmed
        };
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(json_str) {
            if let Some(msg) = v["error"].as_str() {
                return CallToolResult::error(format!("Click failed: {msg}"));
            }
        }
        return CallToolResult::error(format!("Click failed: {raw}"));
    }

    CallToolResult::text(format!("Clicked ref={} ({})", input.r#ref, path))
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

    struct OkBridge {
        response: String,
    }

    impl WebviewBridge for OkBridge {
        fn eval_with_result(
            &self,
            _js: &str,
        ) -> Pin<Box<dyn Future<Output = Result<String, WebviewError>> + Send + '_>> {
            let r = self.response.clone();
            Box::pin(async move { Ok(r) })
        }
    }

    struct NoWebviewBridge;

    impl WebviewBridge for NoWebviewBridge {
        fn eval_with_result(
            &self,
            _js: &str,
        ) -> Pin<Box<dyn Future<Output = Result<String, WebviewError>> + Send + '_>> {
            Box::pin(async move { Err(WebviewError::NoWebview) })
        }
    }

    // -----------------------------------------------------------------------
    // Helpers
    // -----------------------------------------------------------------------

    fn registry_with_ref(path: &str) -> (Arc<Mutex<RefRegistry>>, String) {
        let mut reg = RefRegistry::new();
        let ref_id = reg.assign(path);
        (Arc::new(Mutex::new(reg)), ref_id)
    }

    // -----------------------------------------------------------------------
    // Tests
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn test_click_success() {
        let (refs, ref_id) = registry_with_ref("body>main>button");
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge {
            response: r#"{"ok":true,"tag":"button","path":"body>main>button"}"#.into(),
        });
        let args = serde_json::json!({ "ref": ref_id });
        let result = handle(Some(&args), bridge, refs).await;
        assert!(!result.is_error, "should succeed: {}", result.content[0].text);
        assert!(result.content[0].text.contains(&ref_id));
    }

    #[tokio::test]
    async fn test_click_stale_ref() {
        let refs = Arc::new(Mutex::new(RefRegistry::new()));
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge { response: "{}".into() });
        let args = serde_json::json!({ "ref": "e999" });
        let result = handle(Some(&args), bridge, refs).await;
        assert!(result.is_error, "stale ref should error");
        assert!(result.content[0].text.contains("Stale or unknown ref"));
    }

    #[tokio::test]
    async fn test_click_no_webview() {
        let (refs, ref_id) = registry_with_ref("body>button");
        let bridge: Arc<dyn WebviewBridge> = Arc::new(NoWebviewBridge);
        let args = serde_json::json!({ "ref": ref_id });
        let result = handle(Some(&args), bridge, refs).await;
        assert!(result.is_error, "no webview should error");
        assert!(result.content[0].text.contains("No webview available"));
    }

    #[tokio::test]
    async fn test_click_missing_ref_arg() {
        let refs = Arc::new(Mutex::new(RefRegistry::new()));
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge { response: "{}".into() });
        // Empty args object — no `ref` key.
        let args = serde_json::json!({});
        let result = handle(Some(&args), bridge, refs).await;
        assert!(result.is_error, "missing ref should error");
        assert!(result.content[0].text.contains("click requires"));
    }

    #[tokio::test]
    async fn test_click_no_args() {
        let refs = Arc::new(Mutex::new(RefRegistry::new()));
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge { response: "{}".into() });
        let result = handle(None, bridge, refs).await;
        assert!(result.is_error, "no args should error");
    }

    #[tokio::test]
    async fn test_click_js_element_not_found() {
        let (refs, ref_id) = registry_with_ref("body>button");
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge {
            response: r#"{"error":"Element not found for path: body>button"}"#.into(),
        });
        let args = serde_json::json!({ "ref": ref_id });
        let result = handle(Some(&args), bridge, refs).await;
        assert!(result.is_error, "JS element-not-found should produce error");
        assert!(result.content[0].text.contains("Click failed"));
    }

    #[tokio::test]
    async fn test_click_result_contains_ref_and_path() {
        let path = "body>nav>button";
        let (refs, ref_id) = registry_with_ref(path);
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge {
            response: format!(r#"{{"ok":true,"tag":"button","path":"{}"}}"#, path),
        });
        let args = serde_json::json!({ "ref": ref_id });
        let result = handle(Some(&args), bridge, refs).await;
        assert!(!result.is_error);
        assert!(result.content[0].text.contains(&ref_id));
        assert!(result.content[0].text.contains(path));
    }
}
