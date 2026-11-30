//! JSON-RPC 2.0 `stdio` transport and request dispatcher for MCP.

use crate::config::McpServerConfig;
use crate::resources::{read_resource, resource_definitions};
use crate::tools::{call_tool, tool_definitions};
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

/// Stateless-per-frame MCP server wrapping [`McpServerConfig`].
#[derive(Debug, Clone)]
pub struct McpServer {
    config: McpServerConfig,
}

impl McpServer {
    /// Creates an [`McpServer`] with the given configuration.
    #[must_use]
    pub const fn new(config: McpServerConfig) -> Self {
        Self { config }
    }

    /// Processes a single JSON-RPC 2.0 input line, returning a serialized response line if applicable.
    ///
    /// Notifications without an `id` produce `None`.
    #[must_use]
    pub fn handle_message(&self, line: &str) -> Option<String> {
        let req: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(err) => {
                return Some(
                    json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": {
                            "code": -32700,
                            "message": format!("Parse error: {err}")
                        }
                    })
                    .to_string(),
                );
            }
        };

        let id = req.get("id").cloned();
        let method = req
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        // JSON-RPC notifications (no `id`) receive no response frame.
        let req_id = id?;

        let response = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {
                        "tools": {},
                        "resources": {}
                    },
                    "serverInfo": {
                        "name": "parsql-mcp",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }
            }),

            "ping" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {}
            }),

            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "tools": tool_definitions()
                }
            }),

            "tools/call" => {
                let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
                    return Some(invalid_params(req_id, "Missing tool 'name'").to_string());
                };
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));

                let (payload, is_error) = call_tool(&self.config, tool_name, &args);
                let text =
                    serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());

                json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "content": [{
                            "type": "text",
                            "text": text
                        }],
                        "isError": is_error
                    }
                })
            }

            "resources/list" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "resources": resource_definitions()
                }
            }),

            "resources/read" => {
                let Some(uri) = params.get("uri").and_then(Value::as_str) else {
                    return Some(invalid_params(req_id, "Missing resource 'uri'").to_string());
                };
                match read_resource(&self.config, uri) {
                    Ok(res) => json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": res
                    }),
                    Err(err) => json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "error": {
                            "code": -32000,
                            "message": err.to_string()
                        }
                    }),
                }
            }

            other => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {
                    "code": -32601,
                    "message": format!("Method not found: {other}")
                }
            }),
        };

        Some(response.to_string())
    }

    /// Runs the JSON-RPC newline-delimited loop over arbitrary buffered reader/writer streams.
    pub fn run_io<R: BufRead, W: Write>(&self, reader: R, mut writer: W) -> anyhow::Result<()> {
        if self.config.verbose {
            eprintln!(
                "parsql-mcp v{} ready (migrations_dir={}, allow_migrate={})",
                env!("CARGO_PKG_VERSION"),
                self.config.migrations_dir.display(),
                self.config.allow_migrate
            );
        }

        for line_res in reader.lines() {
            let line = line_res?;
            if line.trim().is_empty() {
                continue;
            }
            if let Some(resp) = self.handle_message(&line) {
                writeln!(writer, "{resp}")?;
                writer.flush()?;
            }
        }

        Ok(())
    }
}

fn invalid_params(id: Value, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": -32602,
            "message": message
        }
    })
}

/// Runs the MCP server over standard input and standard output (`stdio`).
pub fn run_stdio(config: McpServerConfig) -> anyhow::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let server = McpServer::new(config);
    server.run_io(stdin.lock(), stdout.lock())
}
