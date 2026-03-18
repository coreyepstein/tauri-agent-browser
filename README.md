# tauri-agent-browser

AI-driven UI testing for Tauri desktop apps — without CDP.

macOS WebKit (WKWebView) doesn't support the Chrome DevTools Protocol, so
the standard `agent-browser` toolchain can't inspect or interact with Tauri
app windows.  This workspace solves that by embedding a lightweight **MCP
server** directly inside the Tauri app and providing an **agent-browser
provider** that translates commands into MCP tool calls.

## Architecture

```
┌─────────────────────────────────────────────────────────────┐
│  AI agent (Claude Code, Cursor, etc.)                        │
│                                                             │
│  agent-browser connect tauri://127.0.0.1:9876               │
└────────────────────────────┬────────────────────────────────┘
                             │  HTTP + SSE (JSON-RPC 2.0)
                             ▼
┌─────────────────────────────────────────────────────────────┐
│  agent-browser-provider-tauri  (this repo, crates/…)        │
│  Maps snapshot/click/fill/screenshot/navigate → MCP tools   │
└────────────────────────────┬────────────────────────────────┘
                             │  localhost:9876
                             ▼
┌─────────────────────────────────────────────────────────────┐
│  tauri-plugin-agent-test  (this repo, crates/…)             │
│  MCP HTTP+SSE server embedded inside your Tauri app         │
│                                                             │
│  Tools: snapshot  click  fill  screenshot  navigate  close  │
│                                                             │
│  Uses wry evaluate_script() to inject JS into WKWebView     │
└─────────────────────────────────────────────────────────────┘
                             │  JS eval via AppHandle
                             ▼
┌─────────────────────────────────────────────────────────────┐
│  macOS WKWebView  (Tauri app's rendered UI)                 │
└─────────────────────────────────────────────────────────────┘
```

### Workspace layout

```
tauri-agent-browser/
├── crates/
│   ├── tauri-plugin-agent-test/   # Tauri v2 plugin — embeds the MCP server
│   ├── agent-browser-provider-tauri/ # agent-browser transport adapter
│   └── shared/                   # Shared MCP types + tool definitions
└── tests/
    └── integration/
        ├── main.rs                # Automated integration tests (no GUI needed)
        └── test-app/              # Minimal Tauri app for manual E2E testing
```

---

## Installation

### Prerequisites

- Rust (stable, 1.77+)
- macOS 13+ (Tauri v2 requires Xcode CLI tools)
- [Tauri CLI v2](https://v2.tauri.app/start/create-project/)

```bash
# Install Tauri CLI
cargo install tauri-cli --version "^2.0"
```

### Add the plugin to your Tauri app

In your app's `Cargo.toml`:

```toml
[dependencies]
tauri-plugin-agent-test = { git = "https://github.com/coreyepstein/tauri-agent-browser" }
```

In `src-tauri/src/main.rs` (add the plugin **in development builds only**):

```rust
fn main() {
    let mut builder = tauri::Builder::default();

    #[cfg(debug_assertions)]
    {
        builder = builder.plugin(tauri_plugin_agent_test::init());
        // Custom port: builder = builder.plugin(tauri_plugin_agent_test::init_with_port(9877));
    }

    builder
        .run(tauri::generate_context!())
        .expect("error running app");
}
```

### Use the provider

```toml
[dependencies]
agent-browser-provider-tauri = { git = "https://github.com/coreyepstein/tauri-agent-browser" }
```

```rust
use agent_browser_provider_tauri::TauriProvider;

let mut provider = TauriProvider::new("127.0.0.1", 9876);
provider.connect().await?;

// Snapshot the DOM
let snap = provider.snapshot(true).await?;  // interactive_only = true
println!("{}", snap.text);

// Click a button by @ref
provider.click("e1").await?;

// Fill an input
provider.fill("e2", "hello@example.com").await?;

// Capture a screenshot (returns base64 PNG)
let shot = provider.screenshot().await?;
```

---

## Usage guide

### 1 — Start your Tauri app (dev mode)

```bash
cargo tauri dev
```

You should see in the console:

```
INFO tauri_plugin_agent_test: MCP server started on 127.0.0.1:9876
```

### 2 — Connect with agent-browser

From a Claude Code session or custom script:

```
agent-browser connect tauri://127.0.0.1:9876
```

Or use the Rust provider directly (see above).

### 3 — Available MCP tools

| Tool         | Input fields                          | Returns                          |
|--------------|---------------------------------------|----------------------------------|
| `snapshot`   | `interactive_only?: boolean`          | JSON accessibility tree with refs |
| `click`      | `ref: string`                         | Confirmation message             |
| `fill`       | `ref: string`, `value: string`        | Confirmation message             |
| `screenshot` | _(none)_                              | Base64-encoded PNG               |
| `navigate`   | `url: string`                         | Confirmation after page load     |
| `close`      | _(none)_                              | Session closed                   |

**Refs** (`e1`, `e2`, …) are assigned to interactive elements by the
`snapshot` tool.  Always run `snapshot` first to populate the ref registry.
Refs are invalidated on page navigation.

---

## Running tests

### Automated integration tests (no Tauri runtime needed)

```bash
cargo test -p integration-tests
```

These tests spawn the MCP server in-process with a mock webview bridge,
then drive it over real HTTP to verify the JSON-RPC wire protocol and all
tool responses.

### Full workspace tests (unit + integration)

```bash
cargo test --workspace --exclude integration-tests  # fast, no network
cargo test --workspace                              # all tests
```

### Lints & checks

```bash
cargo check --workspace
cargo clippy --workspace -- -D warnings
```

---

## Manual end-to-end verification against the demo app

The `tests/integration/test-app/` directory contains a minimal Tauri v2 app
with a form (button, two inputs) — exactly the right surface to exercise all
MCP tools.

```bash
# 1. Build and launch the test app
cd tests/integration/test-app
cargo tauri dev

# You should see: MCP server started on 127.0.0.1:9876

# 2. In another terminal (or Claude Code session), run:
#    agent-browser connect tauri://127.0.0.1:9876
#
#    Then issue commands:
#      snapshot
#      click e1          # click the Submit button
#      fill e2 alice     # fill the Name input
#      screenshot        # capture the webview
#      close
```

### Verifying against indigo-hq-app

> **Note:** The indigo-hq-app is a private Tauri v2 app. These steps assume
> you have it checked out and can run it locally.

```bash
# 1. Add the plugin to indigo-hq-app's Cargo.toml (dev only)
#    tauri-plugin-agent-test = { path = "../tauri-agent-browser/crates/tauri-plugin-agent-test" }

# 2. Register in src/main.rs:
#    #[cfg(debug_assertions)]
#    { builder = builder.plugin(tauri_plugin_agent_test::init()); }

# 3. Start the app
pnpm tauri dev

# 4. Connect and verify
agent-browser connect tauri://127.0.0.1:9876

# Expected output from snapshot:
# - Home, Goals, Workers, Metrics, Docs navigation items (interactive)
# - Buttons and inputs within the active view
#
# Click the Goals nav item:
#   click <ref of goals button>
#
# Take a screenshot:
#   screenshot
```

---

## MCP tool reference

### `snapshot`

Injects a JavaScript DOM walker into the webview.  Returns an
accessibility tree of `AccessibilityNode` objects:

```json
[
  {
    "ref": { "0": "e1" },
    "element_type": "button",
    "text": "Submit",
    "bounds": { "x": 20, "y": 80, "width": 120, "height": 36 },
    "interactive": true,
    "children": []
  }
]
```

Refs are stable within a page load.  Use `interactive_only: true` for a
compact view of only clickable/fillable elements.

### `screenshot`

Renders the webview to an off-screen canvas and returns a base64-encoded
PNG string (no `data:image/png;base64,` prefix).

> **Limitation:** The canvas approach cannot render cross-origin CSS
> backgrounds or iframes.  For full-fidelity capture, a native macOS
> `CGWindowListCreateImage` call should be used.

### `navigate`

Sets `window.location.href` to the given URL and waits 500 ms for the page
to load.  The ref registry is **invalidated** after navigation — run
`snapshot` again before clicking.

---

## Security

The MCP server binds **localhost only** (`127.0.0.1`) and is intended as a
**dev-time testing tool**.  Do not include `tauri-plugin-agent-test` in
production builds.

```rust
// Correct: only in debug builds
#[cfg(debug_assertions)]
builder = builder.plugin(tauri_plugin_agent_test::init());
```

---

## Contributing

1. Fork + clone the repo
2. `cargo check --workspace` must pass before any PR
3. `cargo clippy --workspace -- -D warnings` must be clean
4. `cargo test --workspace` must pass
5. For provider changes, also run `cargo test -p integration-tests`

---

## License

MIT — see [LICENSE](LICENSE).
