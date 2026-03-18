//! Tauri v2 plugin that exposes an MCP server for AI-driven UI testing.
//!
//! Add this plugin to your Tauri app in development mode to enable
//! AI agents to interact with your app via MCP tool calls.

use tauri::{plugin::{Builder, TauriPlugin}, Runtime};

/// Initialize the agent-test plugin.
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("agent-test")
        .setup(|_app, _api| {
            // MCP server will be started here in US-002
            Ok(())
        })
        .build()
}
