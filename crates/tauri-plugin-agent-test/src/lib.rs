//! Tauri v2 plugin that exposes an MCP server for AI-driven UI testing.
//!
//! Add this plugin to your Tauri app in development mode to enable
//! AI agents to interact with your app via MCP tool calls.
//!

mod refs;
mod server;
mod tools;
mod webview;

use std::sync::Arc;

use tauri::{
    plugin::{Builder, TauriPlugin},
    Manager, Runtime,
};
use tokio::sync::oneshot;

/// Default MCP server port.
const DEFAULT_PORT: u16 = 9876;

// ---------------------------------------------------------------------------
// Shutdown handle — sends on drop to gracefully stop the server
// ---------------------------------------------------------------------------

struct ShutdownHandle(Option<oneshot::Sender<()>>);

impl Drop for ShutdownHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.0.take() {
            let _ = tx.send(());
        }
    }
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Test helpers — only compiled when the `test-helpers` feature is enabled.
// Not part of the stable public API.
// ---------------------------------------------------------------------------

#[cfg(feature = "test-helpers")]
pub mod __testing {
    pub use crate::server::run as run_server;
    pub use crate::webview::{WebviewBridge, WebviewError};
    pub use crate::refs::RefRegistry;
    use std::sync::Arc;
    use tokio::sync::oneshot;

    /// Start the MCP server on the given port with the provided bridge.
    ///
    /// Returns the shutdown sender — drop it (or call `send(())`) to stop the
    /// server.  Awaits 60 ms after spawning to let the listener bind.
    pub async fn start_test_server(
        port: u16,
        bridge: Arc<dyn WebviewBridge>,
    ) -> oneshot::Sender<()> {
        let (tx, rx) = oneshot::channel::<()>();
        tokio::spawn(crate::server::run(port, rx, bridge));
        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
        tx
    }
}

/// Initialize the agent-test plugin on the default port (9876).
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    init_with_port(DEFAULT_PORT)
}

/// Initialize the agent-test plugin with a custom port.
pub fn init_with_port<R: Runtime>(port: u16) -> TauriPlugin<R> {
    Builder::new("agent-test")
        .setup(move |app, _api| {
            let bridge: Arc<dyn webview::WebviewBridge> =
                Arc::new(webview::TauriWebviewBridge::new(app.app_handle().clone()));
            let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
            tauri::async_runtime::spawn(server::run(port, shutdown_rx, bridge));
            // Store the handle in Tauri managed state — dropped when the app exits
            app.manage(ShutdownHandle(Some(shutdown_tx)));
            Ok(())
        })
        .build()
}
