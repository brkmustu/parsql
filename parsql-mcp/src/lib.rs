//! # parsql-mcp
//!
//! Model Context Protocol (MCP) server for `parsql` exposing database schema
//! introspection, migration status/linting/creation/dry-run/apply tools,
//! read-only query explain plans, and `parsql` v0.6.0 Rust code generation.

pub mod codegen;
pub mod config;
pub mod explain;
pub mod resources;
pub mod server;
pub mod tools;

pub use codegen::{generate_rust_code, CodegenBackend};
pub use config::{mask_database_url, McpServerConfig};
pub use explain::{explain_query, validate_read_only_select};
pub use server::{run_stdio, McpServer};
