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
}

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
                        const result = (function() {{ {js} }})();
                        window.__TAURI__.event.emit("{event_name}", result);
                    }} catch(e) {{
                        window.__TAURI__.event.emit("{event_name}", JSON.stringify({{error: e.message}}));
                    }}
                }})()"#,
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
}
