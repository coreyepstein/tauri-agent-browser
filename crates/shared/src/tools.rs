//! Tool input/output types for MCP tool calls.

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Tool input types (parsed from tools/call `arguments`)
// ---------------------------------------------------------------------------

/// Input for the `snapshot` tool.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SnapshotInput {
    #[serde(default)]
    pub interactive_only: bool,
}

/// Input for the `click` tool.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClickInput {
    pub r#ref: String,
}

/// Input for the `fill` tool.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FillInput {
    pub r#ref: String,
    pub value: String,
}

/// Input for the `navigate` tool.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NavigateInput {
    pub url: String,
}

// ---------------------------------------------------------------------------
// tools/call request envelope
// ---------------------------------------------------------------------------

/// Parsed tools/call params from the JSON-RPC request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallToolParams {
    pub name: String,
    #[serde(default)]
    pub arguments: Option<serde_json::Value>,
}
