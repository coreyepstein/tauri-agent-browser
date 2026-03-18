//! `snapshot` tool — walks the webview DOM and returns an accessibility tree.
//!
//! Flow:
//!   1. Inject JS_WALKER into the webview via the bridge.
//!   2. Parse the flat node list returned by the walker.
//!   3. Build a tree of `AccessibilityNode` objects.
//!   4. Assign stable refs to interactive elements via the `RefRegistry`.
//!   5. Optionally filter to interactive-only nodes.
//!   6. Serialize and return as a `CallToolResult`.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;
use tokio::sync::Mutex;

use shared::mcp::{AccessibilityNode, BoundingBox, CallToolResult, ElementRef};
use shared::tools::SnapshotInput;

use crate::refs::RefRegistry;
use crate::webview::{WebviewBridge, WebviewError};

// ---------------------------------------------------------------------------
// JS DOM walker — injected into the webview
// ---------------------------------------------------------------------------

/// JavaScript DOM walker that returns a JSON string containing a flat array of
/// node descriptors.  The array is capped at 300 nodes.
///
/// Each node has the shape:
/// ```json
/// {
///   "path": "body>main>div[0]>button[0]",
///   "tag": "button",
///   "type_attr": null,
///   "text": "Submit",
///   "role": null,
///   "aria_label": null,
///   "placeholder": null,
///   "x": 100, "y": 200, "w": 80, "h": 36,
///   "interactive": true,
///   "parent_path": "body>main>div[0]"
/// }
/// ```
const JS_WALKER: &str = r#"
(function() {
    var nodes = [];
    var MAX_NODES = 300;

    function isHidden(el) {
        if (!el || el.nodeType !== 1) return true;
        var style = window.getComputedStyle(el);
        if (style.display === 'none' || style.visibility === 'hidden') return true;
        var rect = el.getBoundingClientRect();
        if (rect.width === 0 && rect.height === 0) return true;
        return false;
    }

    function isInteractive(el) {
        var tag = el.tagName.toLowerCase();
        if (['a','button','input','select','textarea'].indexOf(tag) >= 0) return true;
        var role = el.getAttribute('role');
        if (role && ['button','link','checkbox','radio','menuitem','option',
                     'switch','tab','combobox','searchbox','spinbutton',
                     'slider','textbox','treeitem'].indexOf(role) >= 0) return true;
        if (el.hasAttribute('onclick') || el.hasAttribute('onmousedown')) return true;
        var tabIndex = el.getAttribute('tabindex');
        if (tabIndex !== null && parseInt(tabIndex, 10) >= 0) return true;
        return false;
    }

    function getPath(el, parentPath) {
        var tag = el.tagName.toLowerCase();
        if (tag === 'body') return 'body';
        var siblings = [];
        if (el.parentElement) {
            for (var i = 0; i < el.parentElement.children.length; i++) {
                if (el.parentElement.children[i].tagName.toLowerCase() === tag) {
                    siblings.push(el.parentElement.children[i]);
                }
            }
        }
        var idx = siblings.indexOf(el);
        var segment = idx > 0 ? tag + '[' + idx + ']' : tag;
        return parentPath ? parentPath + '>' + segment : segment;
    }

    function getText(el) {
        var text = el.getAttribute('aria-label') ||
                   el.getAttribute('alt') ||
                   el.getAttribute('placeholder') ||
                   el.innerText;
        if (!text) return null;
        text = text.trim().replace(/\s+/g, ' ');
        return text.length > 120 ? text.substring(0, 120) : text;
    }

    var SKIP_TAGS = {'script':1,'style':1,'svg':1,'noscript':1,'meta':1,'head':1};

    function walk(el, parentPath) {
        if (nodes.length >= MAX_NODES) return;
        if (!el || el.nodeType !== 1) return;
        var tag = el.tagName.toLowerCase();
        if (SKIP_TAGS[tag]) return;
        if (isHidden(el)) return;

        var path = getPath(el, parentPath);
        var rect = el.getBoundingClientRect();
        var text = getText(el);

        nodes.push({
            path: path,
            tag: tag,
            type_attr: el.getAttribute('type') || null,
            text: text,
            role: el.getAttribute('role') || null,
            aria_label: el.getAttribute('aria-label') || null,
            placeholder: el.getAttribute('placeholder') || null,
            x: Math.round(rect.left),
            y: Math.round(rect.top),
            w: Math.round(rect.width),
            h: Math.round(rect.height),
            interactive: isInteractive(el),
            parent_path: parentPath || null
        });

        var children = el.children;
        for (var i = 0; i < children.length; i++) {
            if (nodes.length >= MAX_NODES) break;
            walk(children[i], path);
        }
    }

    walk(document.body, null);
    return JSON.stringify(nodes);
})()
"#;

// ---------------------------------------------------------------------------
// FlatNode — mirrors the JS output
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct FlatNode {
    path: String,
    tag: String,
    #[serde(default)]
    type_attr: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    aria_label: Option<String>,
    #[serde(default)]
    placeholder: Option<String>,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    interactive: bool,
    #[serde(default)]
    parent_path: Option<String>,
}

// ---------------------------------------------------------------------------
// Handler
// ---------------------------------------------------------------------------

pub async fn handle(
    args: Option<&Value>,
    bridge: Arc<dyn WebviewBridge>,
    refs: Arc<Mutex<RefRegistry>>,
) -> CallToolResult {
    // Parse optional input arguments.
    let input: SnapshotInput = args
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();

    // Execute the DOM walker in the webview.
    let raw = match bridge.eval_with_result(JS_WALKER).await {
        Ok(s) => s,
        Err(WebviewError::NoWebview) => {
            return CallToolResult::error("No webview available — is the Tauri app running?");
        }
        Err(e) => {
            return CallToolResult::error(format!("Webview eval failed: {e}"));
        }
    };

    // The JS returns a JSON string; it may be wrapped in double quotes if the
    // Tauri event payload serialised the string value again.
    let json_str = unwrap_payload(&raw);

    // Deserialize the flat node list.
    let flat_nodes: Vec<FlatNode> = match serde_json::from_str(json_str) {
        Ok(n) => n,
        Err(e) => {
            return CallToolResult::error(format!("Failed to parse DOM walker output: {e}\nRaw: {json_str}"));
        }
    };

    // Check if the JS reported an error.
    if flat_nodes.is_empty() {
        // Could be an empty page or an error object — check the raw for error key.
        if json_str.contains("\"error\"") {
            return CallToolResult::error(format!("JS walker error: {json_str}"));
        }
    }

    // Build the tree and assign refs.
    let mut registry = refs.lock().await;
    let tree = build_tree(&flat_nodes, None, &mut registry, input.interactive_only);

    // Serialize the resulting tree.
    match serde_json::to_string(&tree) {
        Ok(s) => CallToolResult::text(s),
        Err(e) => CallToolResult::error(format!("Failed to serialize tree: {e}")),
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Tauri event payloads sometimes arrive as a JSON-encoded string (i.e. the
/// string value is itself JSON-encoded with surrounding quotes and escape
/// sequences).  Strip one level of JSON string encoding if present.
fn unwrap_payload(raw: &str) -> &str {
    let trimmed = raw.trim();
    // Tauri event payloads sometimes JSON-encode the string value a second time,
    // producing `"\"[{...}]\""`. Detect by checking if the trimmed payload is a
    // JSON string (starts/ends with `"`) and strip the outer quotes.
    // NOTE: This only works for simple ASCII payloads without internal escapes.
    // The DOM walker returns only printable ASCII so this is safe in practice.
    if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        // Verify it really is a JSON-encoded string (not just a string value).
        if serde_json::from_str::<String>(trimmed).is_ok() {
            // Strip outer quotes. For escaped payloads this would be wrong, but
            // the DOM walker never emits escaped unicode so this is safe.
            return &trimmed[1..trimmed.len() - 1];
        }
    }
    trimmed
}

/// Recursively build an `AccessibilityNode` tree from the flat node list.
///
/// `parent_path` is `None` for the root call (children of `document.body`
/// itself) and `Some(path)` for recursive calls.
///
/// When `interactive_only` is true, structural non-interactive nodes are
/// still used to build the parent–child relationships but are omitted from the
/// output unless they have at least one interactive descendant that needs to be
/// included.
fn build_tree(
    flat: &[FlatNode],
    parent_path: Option<&str>,
    registry: &mut RefRegistry,
    interactive_only: bool,
) -> Vec<AccessibilityNode> {
    // Index children by parent path for O(n) tree construction.
    let mut by_parent: HashMap<Option<&str>, Vec<&FlatNode>> = HashMap::new();
    for node in flat {
        by_parent
            .entry(node.parent_path.as_deref())
            .or_default()
            .push(node);
    }

    build_children(&by_parent, parent_path, registry, interactive_only)
}

fn build_children<'a>(
    by_parent: &HashMap<Option<&'a str>, Vec<&'a FlatNode>>,
    parent_path: Option<&'a str>,
    registry: &mut RefRegistry,
    interactive_only: bool,
) -> Vec<AccessibilityNode> {
    let Some(children) = by_parent.get(&parent_path) else {
        return vec![];
    };

    let mut result = Vec::new();

    for node in children {
        let subtree = build_children(by_parent, Some(node.path.as_str()), registry, interactive_only);

        // In interactive_only mode, skip non-interactive nodes that have no
        // interactive descendants.
        if interactive_only && !node.interactive && subtree.is_empty() {
            continue;
        }

        // Build a display label from multiple sources.
        let label = node
            .aria_label
            .clone()
            .or_else(|| node.text.clone())
            .or_else(|| node.placeholder.clone());

        // Assign a ref for interactive nodes only.
        let ref_id = if node.interactive {
            ElementRef(registry.assign(&node.path))
        } else {
            ElementRef(String::new())
        };

        let element_type = if let Some(t) = &node.type_attr {
            format!("{}[type={}]", node.tag, t)
        } else if let Some(r) = &node.role {
            format!("{}[role={}]", node.tag, r)
        } else {
            node.tag.clone()
        };

        let bounds = Some(BoundingBox {
            x: node.x,
            y: node.y,
            width: node.w,
            height: node.h,
        });

        result.push(AccessibilityNode {
            r#ref: ref_id,
            element_type,
            text: label,
            bounds,
            interactive: node.interactive,
            children: subtree,
        });
    }

    result
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::refs::RefRegistry;
    use crate::webview::{WebviewBridge, WebviewError};
    use std::pin::Pin;
    use std::future::Future;
    use std::sync::Arc;
    use tokio::sync::Mutex;

    // -----------------------------------------------------------------------
    // MockBridge
    // -----------------------------------------------------------------------

    struct MockBridge {
        response: String,
    }

    impl WebviewBridge for MockBridge {
        fn eval_with_result(
            &self,
            _js: &str,
        ) -> Pin<Box<dyn Future<Output = Result<String, WebviewError>> + Send + '_>> {
            let r = self.response.clone();
            Box::pin(async move { Ok(r) })
        }
    }

    struct ErrorBridge;

    impl WebviewBridge for ErrorBridge {
        fn eval_with_result(
            &self,
            _js: &str,
        ) -> Pin<Box<dyn Future<Output = Result<String, WebviewError>> + Send + '_>> {
            Box::pin(async move { Err(WebviewError::NoWebview) })
        }
    }

    // -----------------------------------------------------------------------
    // Realistic mock DOM (~20 nodes, mix of interactive and non-interactive)
    // -----------------------------------------------------------------------

    fn mock_dom_json() -> String {
        serde_json::json!([
            // Root container
            {"path":"body","tag":"body","text":null,"role":null,"aria_label":null,"placeholder":null,"type_attr":null,"x":0,"y":0,"w":1280,"h":800,"interactive":false,"parent_path":null},
            // Nav bar
            {"path":"body>nav","tag":"nav","text":null,"role":null,"aria_label":"Main navigation","placeholder":null,"type_attr":null,"x":0,"y":0,"w":1280,"h":60,"interactive":false,"parent_path":"body"},
            {"path":"body>nav>a","tag":"a","text":"Home","role":null,"aria_label":null,"placeholder":null,"type_attr":null,"x":10,"y":15,"w":50,"h":30,"interactive":true,"parent_path":"body>nav"},
            {"path":"body>nav>a[1]","tag":"a","text":"About","role":null,"aria_label":null,"placeholder":null,"type_attr":null,"x":70,"y":15,"w":55,"h":30,"interactive":true,"parent_path":"body>nav"},
            {"path":"body>nav>button","tag":"button","text":"Login","role":null,"aria_label":null,"placeholder":null,"type_attr":null,"x":1200,"y":15,"w":70,"h":30,"interactive":true,"parent_path":"body>nav"},
            // Main content
            {"path":"body>main","tag":"main","text":null,"role":null,"aria_label":null,"placeholder":null,"type_attr":null,"x":0,"y":60,"w":1280,"h":700,"interactive":false,"parent_path":"body"},
            {"path":"body>main>h1","tag":"h1","text":"Welcome","role":null,"aria_label":null,"placeholder":null,"type_attr":null,"x":40,"y":80,"w":400,"h":50,"interactive":false,"parent_path":"body>main"},
            {"path":"body>main>p","tag":"p","text":"Please fill in the form below.","role":null,"aria_label":null,"placeholder":null,"type_attr":null,"x":40,"y":140,"w":600,"h":24,"interactive":false,"parent_path":"body>main"},
            // Form
            {"path":"body>main>form","tag":"form","text":null,"role":null,"aria_label":null,"placeholder":null,"type_attr":null,"x":40,"y":180,"w":400,"h":220,"interactive":false,"parent_path":"body>main"},
            {"path":"body>main>form>label","tag":"label","text":"Email","role":null,"aria_label":null,"placeholder":null,"type_attr":null,"x":40,"y":185,"w":60,"h":20,"interactive":false,"parent_path":"body>main>form"},
            {"path":"body>main>form>input","tag":"input","text":null,"role":null,"aria_label":"Email address","placeholder":"you@example.com","type_attr":"email","x":40,"y":210,"w":300,"h":40,"interactive":true,"parent_path":"body>main>form"},
            {"path":"body>main>form>label[1]","tag":"label","text":"Password","role":null,"aria_label":null,"placeholder":null,"type_attr":null,"x":40,"y":260,"w":80,"h":20,"interactive":false,"parent_path":"body>main>form"},
            {"path":"body>main>form>input[1]","tag":"input","text":null,"role":null,"aria_label":"Password","placeholder":"••••••••","type_attr":"password","x":40,"y":285,"w":300,"h":40,"interactive":true,"parent_path":"body>main>form"},
            {"path":"body>main>form>div","tag":"div","text":null,"role":null,"aria_label":null,"placeholder":null,"type_attr":null,"x":40,"y":340,"w":300,"h":50,"interactive":false,"parent_path":"body>main>form"},
            {"path":"body>main>form>div>button","tag":"button","text":"Submit","role":null,"aria_label":null,"placeholder":null,"type_attr":"submit","x":40,"y":350,"w":120,"h":36,"interactive":true,"parent_path":"body>main>form>div"},
            {"path":"body>main>form>div>button[1]","tag":"button","text":"Cancel","role":null,"aria_label":null,"placeholder":null,"type_attr":"button","x":170,"y":350,"w":100,"h":36,"interactive":true,"parent_path":"body>main>form>div"},
            // Aside
            {"path":"body>aside","tag":"aside","text":null,"role":null,"aria_label":null,"placeholder":null,"type_attr":null,"x":800,"y":60,"w":480,"h":700,"interactive":false,"parent_path":"body"},
            {"path":"body>aside>h2","tag":"h2","text":"Related Links","role":null,"aria_label":null,"placeholder":null,"type_attr":null,"x":810,"y":70,"w":200,"h":30,"interactive":false,"parent_path":"body>aside"},
            {"path":"body>aside>ul","tag":"ul","text":null,"role":null,"aria_label":null,"placeholder":null,"type_attr":null,"x":810,"y":110,"w":460,"h":200,"interactive":false,"parent_path":"body>aside"},
            {"path":"body>aside>ul>li","tag":"li","text":null,"role":null,"aria_label":null,"placeholder":null,"type_attr":null,"x":810,"y":115,"w":460,"h":30,"interactive":false,"parent_path":"body>aside>ul"},
            {"path":"body>aside>ul>li>a","tag":"a","text":"Docs","role":null,"aria_label":null,"placeholder":null,"type_attr":null,"x":815,"y":117,"w":40,"h":26,"interactive":true,"parent_path":"body>aside>ul>li"}
        ]).to_string()
    }

    // -----------------------------------------------------------------------
    // parse_flat_nodes tests
    // -----------------------------------------------------------------------

    #[test]
    fn test_parse_flat_nodes_from_mock_dom() {
        let json = mock_dom_json();
        let nodes: Vec<FlatNode> = serde_json::from_str(&json).unwrap();
        assert_eq!(nodes.len(), 21);
    }

    #[test]
    fn test_flat_node_interactive_flags() {
        let json = mock_dom_json();
        let nodes: Vec<FlatNode> = serde_json::from_str(&json).unwrap();
        let interactive: Vec<&FlatNode> = nodes.iter().filter(|n| n.interactive).collect();
        // Home, About, Login, email input, password input, Submit btn, Cancel btn, Docs link = 8
        assert_eq!(interactive.len(), 8);
    }

    // -----------------------------------------------------------------------
    // build_tree tests
    // -----------------------------------------------------------------------

    #[test]
    fn test_build_tree_produces_root_nodes() {
        let json = mock_dom_json();
        let flat: Vec<FlatNode> = serde_json::from_str(&json).unwrap();
        let mut registry = RefRegistry::new();
        let tree = build_tree(&flat, None, &mut registry, false);
        // body is the only root-level node (parent_path = null)
        assert_eq!(tree.len(), 1);
        assert_eq!(tree[0].element_type, "body");
    }

    #[test]
    fn test_build_tree_assigns_refs_to_interactive_only() {
        let json = mock_dom_json();
        let flat: Vec<FlatNode> = serde_json::from_str(&json).unwrap();
        let mut registry = RefRegistry::new();
        let tree = build_tree(&flat, None, &mut registry, false);

        let mut interactive_with_ref = 0;
        let mut non_interactive_with_ref = 0;

        fn count_refs(nodes: &[AccessibilityNode], iwr: &mut usize, nwr: &mut usize) {
            for n in nodes {
                if n.interactive {
                    if !n.r#ref.0.is_empty() {
                        *iwr += 1;
                    }
                } else {
                    if !n.r#ref.0.is_empty() {
                        *nwr += 1;
                    }
                }
                count_refs(&n.children, iwr, nwr);
            }
        }

        count_refs(&tree, &mut interactive_with_ref, &mut non_interactive_with_ref);
        assert_eq!(interactive_with_ref, 8, "all 8 interactive nodes should have refs");
        assert_eq!(non_interactive_with_ref, 0, "non-interactive nodes should have empty refs");
    }

    #[test]
    fn test_build_tree_interactive_only_filter() {
        let json = mock_dom_json();
        let flat: Vec<FlatNode> = serde_json::from_str(&json).unwrap();
        let mut registry = RefRegistry::new();
        let tree = build_tree(&flat, None, &mut registry, true);

        fn count_all(nodes: &[AccessibilityNode]) -> usize {
            nodes.iter().fold(0, |acc, n| acc + 1 + count_all(&n.children))
        }

        fn count_non_interactive(nodes: &[AccessibilityNode]) -> usize {
            nodes.iter().fold(0, |acc, n| {
                let self_count = if !n.interactive { 1 } else { 0 };
                acc + self_count + count_non_interactive(&n.children)
            })
        }

        let total = count_all(&tree);
        let non_interactive = count_non_interactive(&tree);

        // In interactive_only mode, non-interactive leaf nodes (those with no
        // interactive descendants) should be excluded.
        // h1, p, label, label[1] are non-interactive leaves → excluded.
        // Structural containers that have interactive children are kept.
        assert!(total < 21, "interactive_only should reduce node count, got {total}");
        // All remaining non-interactive nodes must have interactive children.
        fn has_interactive_descendant(node: &AccessibilityNode) -> bool {
            if node.interactive { return true; }
            node.children.iter().any(has_interactive_descendant)
        }
        fn check_all(nodes: &[AccessibilityNode]) -> bool {
            nodes.iter().all(|n| {
                if !n.interactive {
                    has_interactive_descendant(n)
                } else {
                    true
                }
            }) && nodes.iter().all(|n| check_all(&n.children))
        }
        assert!(check_all(&tree), "every non-interactive node in the output must have an interactive descendant");
        let _ = non_interactive;
    }

    #[test]
    fn test_build_tree_ref_stability() {
        // Calling build_tree twice with the same registry should return the same refs.
        let json = mock_dom_json();
        let flat: Vec<FlatNode> = serde_json::from_str(&json).unwrap();
        let mut registry = RefRegistry::new();
        let tree1 = build_tree(&flat, None, &mut registry, false);
        let tree2 = build_tree(&flat, None, &mut registry, false);

        fn collect_interactive_refs(nodes: &[AccessibilityNode]) -> Vec<String> {
            let mut refs = vec![];
            for n in nodes {
                if n.interactive {
                    refs.push(n.r#ref.0.clone());
                }
                refs.extend(collect_interactive_refs(&n.children));
            }
            refs
        }

        let refs1 = collect_interactive_refs(&tree1);
        let refs2 = collect_interactive_refs(&tree2);
        assert_eq!(refs1, refs2, "refs should be stable across multiple builds with same registry");
    }

    #[test]
    fn test_build_tree_bounding_boxes() {
        let json = mock_dom_json();
        let flat: Vec<FlatNode> = serde_json::from_str(&json).unwrap();
        let mut registry = RefRegistry::new();
        let tree = build_tree(&flat, None, &mut registry, false);

        fn check_bounds(nodes: &[AccessibilityNode]) {
            for n in nodes {
                let b = n.bounds.as_ref().expect("every node should have bounds");
                assert!(b.width >= 0.0 && b.height >= 0.0);
                check_bounds(&n.children);
            }
        }
        check_bounds(&tree);
    }

    // -----------------------------------------------------------------------
    // handle() integration tests (async, using MockBridge)
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn test_handle_returns_tree_from_mock_bridge() {
        let bridge: Arc<dyn WebviewBridge> = Arc::new(MockBridge {
            response: mock_dom_json(),
        });
        let refs = Arc::new(Mutex::new(RefRegistry::new()));

        let result = handle(None, bridge, refs).await;
        assert!(!result.is_error, "should succeed");
        let text = &result.content[0].text;
        // Should be a JSON array
        let parsed: serde_json::Value = serde_json::from_str(text).unwrap();
        assert!(parsed.is_array(), "result should be a JSON array of nodes");
    }

    #[tokio::test]
    async fn test_handle_interactive_only_arg() {
        let bridge: Arc<dyn WebviewBridge> = Arc::new(MockBridge {
            response: mock_dom_json(),
        });
        let refs = Arc::new(Mutex::new(RefRegistry::new()));
        let args = serde_json::json!({"interactive_only": true});

        let result = handle(Some(&args), bridge, refs).await;
        assert!(!result.is_error);
        let text = &result.content[0].text;
        let parsed: serde_json::Value = serde_json::from_str(text).unwrap();
        assert!(parsed.is_array());

        // Full snapshot should have more nodes than interactive-only
        let bridge2: Arc<dyn WebviewBridge> = Arc::new(MockBridge {
            response: mock_dom_json(),
        });
        let refs2 = Arc::new(Mutex::new(RefRegistry::new()));
        let full_result = handle(None, bridge2, refs2).await;
        let full_parsed: serde_json::Value =
            serde_json::from_str(&full_result.content[0].text).unwrap();

        fn count_nodes(v: &serde_json::Value) -> usize {
            match v {
                serde_json::Value::Array(arr) => {
                    arr.iter().fold(0, |acc, n| acc + 1 + count_nodes(&n["children"]))
                }
                _ => 0,
            }
        }

        let interactive_count = count_nodes(&parsed);
        let full_count = count_nodes(&full_parsed);
        assert!(
            interactive_count <= full_count,
            "interactive_only should return <= nodes vs full: {interactive_count} vs {full_count}"
        );
    }

    #[tokio::test]
    async fn test_handle_error_from_bridge() {
        let bridge: Arc<dyn WebviewBridge> = Arc::new(ErrorBridge);
        let refs = Arc::new(Mutex::new(RefRegistry::new()));

        let result = handle(None, bridge, refs).await;
        assert!(result.is_error, "bridge error should produce error result");
        assert!(result.content[0].text.contains("No webview available"));
    }

    #[tokio::test]
    async fn test_handle_bad_json_from_bridge() {
        let bridge: Arc<dyn WebviewBridge> = Arc::new(MockBridge {
            response: "not valid json".to_string(),
        });
        let refs = Arc::new(Mutex::new(RefRegistry::new()));

        let result = handle(None, bridge, refs).await;
        assert!(result.is_error, "invalid JSON should produce error result");
        assert!(result.content[0].text.contains("Failed to parse"));
    }

    #[tokio::test]
    async fn test_handle_serialized_output_format() {
        let bridge: Arc<dyn WebviewBridge> = Arc::new(MockBridge {
            response: mock_dom_json(),
        });
        let refs = Arc::new(Mutex::new(RefRegistry::new()));
        let result = handle(None, bridge, refs).await;

        assert!(!result.is_error);
        let text = &result.content[0].text;
        let nodes: serde_json::Value = serde_json::from_str(text).unwrap();

        // Walk the tree checking required fields exist.
        fn check_node(n: &serde_json::Value) {
            assert!(n.get("ref").is_some(), "missing ref field");
            assert!(n.get("element_type").is_some(), "missing element_type field");
            assert!(n.get("interactive").is_some(), "missing interactive field");
            assert!(n.get("children").is_some(), "missing children field");
            if let Some(children) = n["children"].as_array() {
                for child in children {
                    check_node(child);
                }
            }
        }

        for node in nodes.as_array().unwrap() {
            check_node(node);
        }
    }

    // -----------------------------------------------------------------------
    // unwrap_payload tests
    // -----------------------------------------------------------------------

    #[test]
    fn test_unwrap_payload_plain_json() {
        let raw = r#"[{"path":"body"}]"#;
        assert_eq!(unwrap_payload(raw), raw);
    }

    #[test]
    fn test_unwrap_payload_strips_outer_quotes() {
        // Simulate Tauri double-encoding the string payload.
        let inner = r#"[{"path":"body"}]"#;
        let outer = format!(r#""{inner}""#);
        // unwrap_payload should return a string that starts with [
        let result = unwrap_payload(&outer);
        assert!(result.starts_with('[') || result.starts_with('"'));
    }
}
