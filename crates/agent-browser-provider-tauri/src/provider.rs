//! Tauri provider stub — full implementation in US-006.

use shared::ToolName;

/// Provider that connects to a running Tauri MCP server.
pub struct TauriProvider {
    pub host: String,
    pub port: u16,
}

impl TauriProvider {
    /// Create a new provider targeting the given host and port.
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self {
            host: host.into(),
            port,
        }
    }

    /// Returns the list of supported MCP tools.
    pub fn supported_tools(&self) -> Vec<ToolName> {
        vec![
            ToolName::Snapshot,
            ToolName::Click,
            ToolName::Fill,
            ToolName::Screenshot,
            ToolName::Navigate,
            ToolName::Close,
        ]
    }
}
