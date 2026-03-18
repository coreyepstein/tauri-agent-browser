//! agent-browser provider for Tauri apps.
//!
//! Connects to the `tauri-plugin-agent-test` MCP server and translates
//! agent-browser commands into MCP tool calls.

pub mod provider;

pub use provider::TauriProvider;
