//! MCP tool definitions shared between crates.

use serde::{Deserialize, Serialize};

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
