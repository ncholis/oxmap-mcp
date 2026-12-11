//! oxmap-mcp: tree-sitter repo maps, code skeletons and symbol lookup.
//!
//! The [`core`] module is the library API and has no CLI or protocol code.
//! The [`mcp`] module wraps it in a stdio JSON-RPC 2.0 MCP server.
//!
//! ```no_run
//! use std::path::Path;
//! use oxmap_mcp::core::{MapOptions, repo_map};
//!
//! let map = repo_map(Path::new("."), &MapOptions::default(), None)?;
//! print!("{}", map.text);
//! # Ok::<(), oxmap_mcp::core::CoreError>(())
//! ```

pub mod core;
pub mod mcp;
