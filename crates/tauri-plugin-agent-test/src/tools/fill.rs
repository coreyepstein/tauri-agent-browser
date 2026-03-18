//! `fill` tool — sets an input field value and dispatches interaction events.
//!
//! Flow:
//!   1. Parse `FillInput` to get the ref string and value.
//!   2. Look up the DOM path in the `RefRegistry`.
//!   3. Inject JS into the webview to:
//!      a. Resolve the element from the path.
//!      b. Verify the element is an input, textarea, or select.
//!      c. Set `.value` via the native descriptor (React/Vue-compatible).
//!      d. Dispatch focus → input → change events.
//!   4. Return a confirmation or error.

use std::sync::Arc;

use serde_json::Value;
use tokio::sync::Mutex;

use shared::mcp::CallToolResult;
use shared::tools::FillInput;

use crate::refs::RefRegistry;
use crate::webview::{WebviewBridge, WebviewError};

// ---------------------------------------------------------------------------
// JS fill snippet template
// ---------------------------------------------------------------------------

/// JavaScript template injected into the webview to fill an input element.
///
/// `{path_json}` and `{value_json}` are replaced with JSON-encoded string
/// literals before injection — ensuring quotes and unicode are safe.
///
/// The native value descriptor trick (`Object.getOwnPropertyDescriptor`) fires
/// React/Vue synthetic change events in addition to native DOM events, making
/// the fill compatible with controlled components.
const JS_FILL_TEMPLATE: &str = r#"
(function() {
    var path  = {path_json};
    var value = {value_json};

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

    var tag = el.tagName.toLowerCase();
    if (tag !== 'input' && tag !== 'textarea' && tag !== 'select') {
        return JSON.stringify({
            error: 'fill target must be input, textarea, or select; got: ' + tag
        });
    }

    // Focus first.
    el.focus();
    el.dispatchEvent(new Event('focus', { bubbles: true }));

    // Use the native prototype setter so React/Vue controlled components detect
    // the change via their own intercepted descriptors.
    var proto = tag === 'select'
        ? window.HTMLSelectElement.prototype
        : (tag === 'textarea' ? window.HTMLTextAreaElement.prototype : window.HTMLInputElement.prototype);
    var descriptor = Object.getOwnPropertyDescriptor(proto, 'value');
    if (descriptor && descriptor.set) {
        descriptor.set.call(el, value);
    } else {
        el.value = value;
    }

    el.dispatchEvent(new Event('input',  { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));

    return JSON.stringify({ ok: true, tag: tag, path: path, value: value });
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
    let input: FillInput = match args.and_then(|v| serde_json::from_value(v.clone()).ok()) {
        Some(i) => i,
        None => return CallToolResult::error("fill requires `ref` and `value` arguments"),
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

    // Encode path and value as JSON string literals for safe JS injection.
    let path_json = serde_json::to_string(&path).unwrap_or_else(|_| format!(r#""{}""#, path));
    let value_json = serde_json::to_string(&input.value)
        .unwrap_or_else(|_| format!(r#""{}""#, input.value));

    let js = JS_FILL_TEMPLATE
        .replace("{path_json}", &path_json)
        .replace("{value_json}", &value_json);

    // Execute in the webview.
    let raw = match bridge.eval_with_result(&js).await {
        Ok(r) => r,
        Err(WebviewError::NoWebview) => {
            return CallToolResult::error("No webview available — is the Tauri app running?");
        }
        Err(e) => return CallToolResult::error(format!("Webview eval failed: {e}")),
    };

    // Check for JS-reported errors.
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
                return CallToolResult::error(format!("Fill failed: {msg}"));
            }
        }
        return CallToolResult::error(format!("Fill failed: {raw}"));
    }

    CallToolResult::text(format!(
        "Filled ref={} ({}) with value={}",
        input.r#ref, path, input.value
    ))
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
    async fn test_fill_success() {
        let (refs, ref_id) = registry_with_ref("body>main>form>input");
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge {
            response: r#"{"ok":true,"tag":"input","path":"body>main>form>input","value":"hello"}"#
                .into(),
        });
        let args = serde_json::json!({ "ref": ref_id, "value": "hello" });
        let result = handle(Some(&args), bridge, refs).await;
        assert!(!result.is_error, "should succeed: {}", result.content[0].text);
        assert!(result.content[0].text.contains("hello"));
    }

    #[tokio::test]
    async fn test_fill_stale_ref() {
        let refs = Arc::new(Mutex::new(RefRegistry::new()));
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge { response: "{}".into() });
        let args = serde_json::json!({ "ref": "e999", "value": "test" });
        let result = handle(Some(&args), bridge, refs).await;
        assert!(result.is_error, "stale ref should error");
        assert!(result.content[0].text.contains("Stale or unknown ref"));
    }

    #[tokio::test]
    async fn test_fill_no_webview() {
        let (refs, ref_id) = registry_with_ref("body>form>input");
        let bridge: Arc<dyn WebviewBridge> = Arc::new(NoWebviewBridge);
        let args = serde_json::json!({ "ref": ref_id, "value": "hello" });
        let result = handle(Some(&args), bridge, refs).await;
        assert!(result.is_error, "no webview should error");
        assert!(result.content[0].text.contains("No webview available"));
    }

    #[tokio::test]
    async fn test_fill_missing_value_arg() {
        let refs = Arc::new(Mutex::new(RefRegistry::new()));
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge { response: "{}".into() });
        // `value` field missing — FillInput deserialization will fail.
        let args = serde_json::json!({ "ref": "e1" });
        let result = handle(Some(&args), bridge, refs).await;
        assert!(result.is_error, "missing value should error");
        assert!(result.content[0].text.contains("fill requires"));
    }

    #[tokio::test]
    async fn test_fill_no_args() {
        let refs = Arc::new(Mutex::new(RefRegistry::new()));
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge { response: "{}".into() });
        let result = handle(None, bridge, refs).await;
        assert!(result.is_error, "no args should error");
    }

    #[tokio::test]
    async fn test_fill_non_input_element() {
        let (refs, ref_id) = registry_with_ref("body>main>button");
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge {
            response: r#"{"error":"fill target must be input, textarea, or select; got: button"}"#
                .into(),
        });
        let args = serde_json::json!({ "ref": ref_id, "value": "hello" });
        let result = handle(Some(&args), bridge, refs).await;
        assert!(result.is_error, "non-input element should error");
        assert!(result.content[0].text.contains("Fill failed"));
        assert!(result.content[0].text.contains("button"));
    }

    #[tokio::test]
    async fn test_fill_element_not_found() {
        let (refs, ref_id) = registry_with_ref("body>form>input");
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge {
            response: r#"{"error":"Element not found for path: body>form>input"}"#.into(),
        });
        let args = serde_json::json!({ "ref": ref_id, "value": "test" });
        let result = handle(Some(&args), bridge, refs).await;
        assert!(result.is_error, "element-not-found should error");
        assert!(result.content[0].text.contains("Fill failed"));
    }

    #[tokio::test]
    async fn test_fill_special_chars_in_value() {
        // Double-quotes in value should be safely JSON-encoded and not break JS.
        let (refs, ref_id) = registry_with_ref("body>form>input");
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge {
            response: r#"{"ok":true,"tag":"input","path":"body>form>input","value":"test"}"#.into(),
        });
        let args = serde_json::json!({ "ref": ref_id, "value": r#"he said "hi""# });
        let result = handle(Some(&args), bridge, refs).await;
        // Should succeed — special chars are handled by serde_json encoding.
        assert!(!result.is_error, "special chars should not break fill");
    }

    #[tokio::test]
    async fn test_fill_textarea() {
        let (refs, ref_id) = registry_with_ref("body>form>textarea");
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge {
            response: r#"{"ok":true,"tag":"textarea","path":"body>form>textarea","value":"multi\nline"}"#.into(),
        });
        let args = serde_json::json!({ "ref": ref_id, "value": "multi\nline" });
        let result = handle(Some(&args), bridge, refs).await;
        assert!(!result.is_error, "textarea fill should succeed");
    }

    #[tokio::test]
    async fn test_fill_result_contains_ref_path_value() {
        let path = "body>main>form>input[1]";
        let (refs, ref_id) = registry_with_ref(path);
        let bridge: Arc<dyn WebviewBridge> = Arc::new(OkBridge {
            response: format!(
                r#"{{"ok":true,"tag":"input","path":"{}","value":"test@example.com"}}"#,
                path
            ),
        });
        let args = serde_json::json!({ "ref": ref_id, "value": "test@example.com" });
        let result = handle(Some(&args), bridge, refs).await;
        assert!(!result.is_error);
        assert!(result.content[0].text.contains(&ref_id));
        assert!(result.content[0].text.contains(path));
        assert!(result.content[0].text.contains("test@example.com"));
    }
}
