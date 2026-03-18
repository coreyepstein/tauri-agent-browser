//! agent-browser provider for Tauri apps.
//!
//! Connects to the `tauri-plugin-agent-test` MCP server and translates
//! agent-browser commands into MCP tool calls.
//!
//! ## Quick start
//!
//! ```no_run
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! use agent_browser_provider_tauri::{TauriProvider, AgentBrowserCommand};
//!
//! // Connect to the Tauri app's MCP server
//! let mut provider = TauriProvider::new("127.0.0.1", 9876);
//! provider.connect().await?;
//!
//! // Use convenience methods
//! let snapshot = provider.snapshot(true).await?;
//! println!("{}", snapshot.text);
//!
//! // Or use the generic execute() with any command
//! let out = provider.execute(AgentBrowserCommand::Screenshot).await?;
//! if let Some(b64) = out.image_base64 {
//!     // ... save or display the PNG
//! }
//! # Ok(())
//! # }
//! ```

pub mod mapping;
pub mod provider;

pub use mapping::{AgentBrowserCommand, CommandOutput, McpCallParams, map_command};
pub use provider::{ProviderError, TauriProvider};
