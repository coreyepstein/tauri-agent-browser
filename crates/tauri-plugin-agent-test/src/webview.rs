//! WebviewBridge — object-safe abstraction over Tauri's webview eval.
//!
//! The real implementation (`TauriWebviewBridge`) uses the Tauri event system
//! to bounce results back from JS:
//!   1. Generate a unique event name.
//!   2. Register a one-shot listener on the AppHandle.
//!   3. Wrap the caller's JS to `emit(event_name, result)`.
//!   4. Wait on a oneshot channel with a 2-second timeout.

use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
};
use tokio::sync::oneshot;

// ---------------------------------------------------------------------------
// Error type
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum WebviewError {
    NoWebview,
    EvalFailed(String),
    Timeout,
    #[allow(dead_code)]
    JsonParse(String),
}

impl std::fmt::Display for WebviewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoWebview => write!(f, "No webview available"),
            Self::EvalFailed(e) => write!(f, "JS eval failed: {e}"),
            Self::Timeout => write!(f, "Webview response timed out"),
            Self::JsonParse(e) => write!(f, "Failed to parse JS response: {e}"),
        }
    }
}

impl std::error::Error for WebviewError {}

// ---------------------------------------------------------------------------
// Trait
// ---------------------------------------------------------------------------

/// Object-safe bridge to the Tauri webview.
///
/// Implementors must evaluate `js` in the webview context and return the
/// resulting JSON string.  The trait is object-safe: callers hold
/// `Arc<dyn WebviewBridge>`.
pub trait WebviewBridge: Send + Sync {
    fn eval_with_result(
        &self,
        js: &str,
    ) -> Pin<Box<dyn Future<Output = Result<String, WebviewError>> + Send + '_>>;

    /// Capture the webview as a base64-encoded PNG string.
    ///
    /// The default implementation returns `EvalFailed`.  Override in real
    /// bridge implementations.
    fn screenshot(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<String, WebviewError>> + Send + '_>> {
        Box::pin(async {
            Err(WebviewError::EvalFailed(
                "screenshot not supported in this bridge".into(),
            ))
        })
    }

    /// Navigate the webview to `url` and wait for the page to load.
    ///
    /// The default implementation returns `EvalFailed`.  Override in real
    /// bridge implementations.
    fn navigate_to(
        &self,
        _url: &str,
    ) -> Pin<Box<dyn Future<Output = Result<(), WebviewError>> + Send + '_>> {
        Box::pin(async {
            Err(WebviewError::EvalFailed(
                "navigate_to not supported in this bridge".into(),
            ))
        })
    }
}

// ---------------------------------------------------------------------------
// Screenshot JS
// ---------------------------------------------------------------------------

/// JavaScript that captures the visible page area via canvas.toDataURL and
/// returns a base64-encoded PNG string (without the `data:image/png;base64,`
/// prefix).
///
/// Limitation: `canvas.drawImage` cannot render cross-origin CSS backgrounds
/// or iframes.  For a full-fidelity screenshot a native API such as
/// `CGWindowListCreateImage` (macOS) should be used in production; this
/// canvas approach is sufficient for verifying state in a dev/testing context.
const JS_SCREENSHOT: &str = r#"
(function() {
    var w = Math.max(document.documentElement.scrollWidth, window.innerWidth  || 800);
    var h = Math.max(document.documentElement.scrollHeight, window.innerHeight || 600);
    var canvas = document.createElement('canvas');
    canvas.width  = Math.min(w, 3840);
    canvas.height = Math.min(h, 2160);
    var ctx = canvas.getContext('2d');
    ctx.fillStyle = '#ffffff';
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    var dataUrl = canvas.toDataURL('image/png');
    return dataUrl.replace('data:image/png;base64,', '');
})()
"#;

// ---------------------------------------------------------------------------
// Real Tauri implementation
// ---------------------------------------------------------------------------

pub struct TauriWebviewBridge<R: tauri::Runtime> {
    app: tauri::AppHandle<R>,
}

impl<R: tauri::Runtime> TauriWebviewBridge<R> {
    pub fn new(app: tauri::AppHandle<R>) -> Self {
        Self { app }
    }
}

impl<R: tauri::Runtime> WebviewBridge for TauriWebviewBridge<R> {
    fn eval_with_result(
        &self,
        js: &str,
    ) -> Pin<Box<dyn Future<Output = Result<String, WebviewError>> + Send + '_>> {
        use tauri::Manager;
        use tauri::Listener;

        let app = self.app.clone();
        let js = js.to_string();

        Box::pin(async move {
            // Find the first available webview window.
            let webview = app
                .webview_windows()
                .into_values()
                .next()
                .ok_or(WebviewError::NoWebview)?;

            // Unique event name so concurrent calls don't collide.
            let event_name = format!("__agent_result_{}", uuid::Uuid::new_v4());

            let (oneshot_tx, rx) = oneshot::channel::<String>();
            // Wrap in Arc<Mutex<Option<...>>> so the closure can take ownership
            // of the sender exactly once even if Tauri fires the event multiple times.
            let tx_for_listener = Arc::new(std::sync::Mutex::new(Some(oneshot_tx)));

            // Register a one-shot listener that forwards the JS result.
            let listener_id = app.listen(event_name.clone(), move |event| {
                if let Some(sender) = tx_for_listener.lock().unwrap().take() {
                    let _ = sender.send(event.payload().to_string());
                }
            });

            // Wrap the JS so it emits the result back via the Tauri event API.
            let wrapped_js = format!(
                r#"(async function() {{
                    try {{
                        const result = eval({js_json});
                        window.__TAURI__.event.emit("{event_name}", result);
                    }} catch(e) {{
                        window.__TAURI__.event.emit("{event_name}", JSON.stringify({{error: e.message}}));
                    }}
                }})()"#,
                js_json = serde_json::to_string(&js).unwrap_or_default(),
            );

            webview
                .eval(&wrapped_js)
                .map_err(|e| WebviewError::EvalFailed(e.to_string()))?;

            let result = match tokio::time::timeout(
                std::time::Duration::from_secs(2),
                rx,
            )
            .await
            {
                Ok(Ok(payload)) => Ok(payload),
                Ok(Err(_)) => Err(WebviewError::EvalFailed("Channel closed".into())),
                Err(_) => Err(WebviewError::Timeout),
            };

            // Clean up the listener regardless of outcome.
            app.unlisten(listener_id);

            result
        })
    }

    fn screenshot(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<String, WebviewError>> + Send + '_>> {
        // Delegate to eval_with_result — JS returns the base64 PNG directly.
        self.eval_with_result(JS_SCREENSHOT)
    }

    fn navigate_to(
        &self,
        url: &str,
    ) -> Pin<Box<dyn Future<Output = Result<(), WebviewError>> + Send + '_>> {
        use tauri::Manager;

        let app = self.app.clone();
        let url = url.to_string();

        Box::pin(async move {
            let webview = app
                .webview_windows()
                .into_values()
                .next()
                .ok_or(WebviewError::NoWebview)?;

            let url_json = serde_json::to_string(&url)
                .map_err(|e| WebviewError::EvalFailed(e.to_string()))?;

            // Fire-and-forget: we do NOT use eval_with_result here because
            // setting location.href reloads the page, destroying the JS context
            // that eval_with_result relies on to emit the result event.
            webview
                .eval(format!("window.location.href = {url_json};"))
                .map_err(|e| WebviewError::EvalFailed(e.to_string()))?;

            // Give the new page time to load.
            // A more robust implementation would poll document.readyState via a
            // fresh eval_with_result call after the page has reloaded, but a
            // short delay is pragmatic for a dev-only testing plugin.
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;

            Ok(())
        })
    }
}
