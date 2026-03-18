//! MCP tool definitions and JSON-RPC protocol types shared between crates.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

// ---------------------------------------------------------------------------
// Domain types
// ---------------------------------------------------------------------------

/// Available MCP tool names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolName {
    Snapshot,
    Click,
    Fill,
    Screenshot,
    Navigate,
    Close,
}

/// A reference to a DOM element.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ElementRef(pub String);

/// Bounding box of an element.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BoundingBox {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// A node in the accessibility/DOM tree.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessibilityNode {
    pub r#ref: ElementRef,
    pub element_type: String,
    pub text: Option<String>,
    pub bounds: Option<BoundingBox>,
    pub interactive: bool,
    pub children: Vec<AccessibilityNode>,
}

// ---------------------------------------------------------------------------
// JSON-RPC 2.0 envelope types
// ---------------------------------------------------------------------------

/// A JSON-RPC 2.0 request (method + optional params).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Option<Value>,
}

/// A successful JSON-RPC 2.0 response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    pub id: Option<Value>,
    pub result: Value,
}

impl JsonRpcResponse {
    pub fn ok(id: Option<Value>, result: Value) -> Self {
        Self {
            jsonrpc: "2.0".into(),
            id,
            result,
        }
    }
}

/// A JSON-RPC 2.0 error response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcError {
    pub jsonrpc: String,
    pub id: Option<Value>,
    pub error: RpcErrorObject,
}

impl JsonRpcError {
    pub fn method_not_found(id: Option<Value>, method: &str) -> Self {
        Self {
            jsonrpc: "2.0".into(),
            id,
            error: RpcErrorObject {
                code: -32601,
                message: format!("Method not found: {method}"),
                data: None,
            },
        }
    }

    pub fn invalid_params(id: Option<Value>, msg: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0".into(),
            id,
            error: RpcErrorObject {
                code: -32602,
                message: msg.into(),
                data: None,
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcErrorObject {
    pub code: i32,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

// ---------------------------------------------------------------------------
// MCP protocol types
// ---------------------------------------------------------------------------

/// MCP initialize result.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResult {
    pub protocol_version: String,
    pub capabilities: ServerCapabilities,
    pub server_info: ServerInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerCapabilities {
    pub tools: HashMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerInfo {
    pub name: String,
    pub version: String,
}

/// A single MCP tool definition (for tools/list response).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolDef {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

/// tools/list result.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListToolsResult {
    pub tools: Vec<McpToolDef>,
}

/// tools/call result content item.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallToolContent {
    pub r#type: String,
    pub text: String,
}

/// tools/call result.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CallToolResult {
    pub content: Vec<CallToolContent>,
    pub is_error: bool,
}

impl CallToolResult {
    pub fn text(s: impl Into<String>) -> Self {
        Self {
            content: vec![CallToolContent {
                r#type: "text".into(),
                text: s.into(),
            }],
            is_error: false,
        }
    }

    pub fn error(s: impl Into<String>) -> Self {
        Self {
            content: vec![CallToolContent {
                r#type: "text".into(),
                text: s.into(),
            }],
            is_error: true,
        }
    }
}

// ---------------------------------------------------------------------------
// Tool list builder
// ---------------------------------------------------------------------------

fn string_schema(required: &[&str], properties: Value) -> Value {
    serde_json::json!({
        "type": "object",
        "properties": properties,
        "required": required,
    })
}

/// Return the canonical list of 6 MCP tool definitions.
pub fn all_tool_defs() -> Vec<McpToolDef> {
    vec![
        McpToolDef {
            name: "snapshot".into(),
            description: "Get a semantic snapshot of the webview DOM".into(),
            input_schema: string_schema(
                &[],
                serde_json::json!({
                    "interactive_only": {
                        "type": "boolean",
                        "description": "If true, only return interactive elements (buttons, links, inputs, etc.)",
                        "default": false
                    }
                }),
            ),
        },
        McpToolDef {
            name: "click".into(),
            description: "Click an element by ref".into(),
            input_schema: string_schema(
                &["ref"],
                serde_json::json!({
                    "ref": { "type": "string", "description": "Element ref to click" }
                }),
            ),
        },
        McpToolDef {
            name: "fill".into(),
            description: "Fill an input by ref".into(),
            input_schema: string_schema(
                &["ref", "value"],
                serde_json::json!({
                    "ref":   { "type": "string", "description": "Element ref to fill" },
                    "value": { "type": "string", "description": "Value to type" }
                }),
            ),
        },
        McpToolDef {
            name: "screenshot".into(),
            description: "Capture the webview as a PNG screenshot".into(),
            input_schema: string_schema(&[], serde_json::json!({})),
        },
        McpToolDef {
            name: "navigate".into(),
            description: "Navigate the webview to a URL".into(),
            input_schema: string_schema(
                &["url"],
                serde_json::json!({
                    "url": { "type": "string", "description": "URL to navigate to" }
                }),
            ),
        },
        McpToolDef {
            name: "close".into(),
            description: "Close the MCP session".into(),
            input_schema: string_schema(&[], serde_json::json!({})),
        },
    ]
}
