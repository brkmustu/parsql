//! MCP tool definitions and dispatchers (8 safe-by-default database tools).

use crate::codegen::{generate_rust_code, CodegenBackend};
use crate::config::McpServerConfig;
use crate::explain::explain_query;
use parsql_migrations::{
    lint_migration, lint_sql, DatabaseKind, LintDialect, MigrationEngine,
};
use serde_json::{json, Value};

/// Returns MCP `tools/list` schema descriptors for all 8 tools.
#[must_use]
pub fn tool_definitions() -> Value {
    json!([
        {
            "name": "inspect_schema",
            "description": "Introspect live database tables, columns, primary keys, indexes, and foreign keys (read-only).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "database_url": { "type": "string", "description": "Optional override database URL (postgresql://, scramdb://, sqlite:)" },
                    "table": { "type": "string", "description": "Optional single table name filter" }
                }
            }
        },
        {
            "name": "migration_status",
            "description": "Return applied/pending status, file format, checksum verification state, and DDL lint report for all migrations.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "database_url": { "type": "string", "description": "Optional override database URL" }
                }
            }
        },
        {
            "name": "migration_lint",
            "description": "Run the custom DDL safety linter (DDL001-DDL009) across the migrations directory or provided inline SQL.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sql": { "type": "string", "description": "Optional raw SQL string to lint instead of scanning migrations_dir" },
                    "dialect": { "type": "string", "enum": ["postgres", "scramdb", "sqlite", "generic"], "description": "Target SQL dialect" }
                }
            }
        },
        {
            "name": "migration_create",
            "description": "Create a new timestamped SQL migration (.up.sql + .down.sql), optionally populating its SQL and running DDL lint immediately.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Migration name (e.g. create_users_table)" },
                    "up_sql": { "type": "string", "description": "Optional SQL body for the UP migration" },
                    "down_sql": { "type": "string", "description": "Optional SQL body for the DOWN rollback migration" },
                    "dialect": { "type": "string", "enum": ["postgres", "scramdb", "sqlite", "generic"] }
                },
                "required": ["name"]
            }
        },
        {
            "name": "migration_dry_run",
            "description": "Preview pending migrations or rollbacks without mutating the database.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "database_url": { "type": "string" },
                    "target_version": { "type": "integer" },
                    "rollback_to": { "type": "integer", "description": "When provided, previews rollback down to this version instead of forward migrations" }
                }
            }
        },
        {
            "name": "migration_apply",
            "description": "Apply pending migrations against the target database. Disabled unless server was started with --allow-migrate.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "database_url": { "type": "string" },
                    "target_version": { "type": "integer" }
                }
            }
        },
        {
            "name": "generate_parsql_code",
            "description": "Generate idiomatic parsql Rust structs (FromRow, Insertable, Queryable, Updateable, Deletable, Filterable) from a live table schema.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "table": { "type": "string", "description": "Table name to generate code for" },
                    "backend": { "type": "string", "enum": ["sqlite", "postgres", "tokio-postgres", "deadpool-postgres", "scramdb"], "description": "Target parsql adapter backend" },
                    "database_url": { "type": "string" }
                },
                "required": ["table"]
            }
        },
        {
            "name": "explain_query",
            "description": "Run read-only EXPLAIN or EXPLAIN ANALYZE (in a rolled-back read-only transaction) for a SELECT/WITH query.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sql": { "type": "string", "description": "Read-only SELECT or WITH SQL query" },
                    "analyze": { "type": "boolean", "description": "Run EXPLAIN ANALYZE on PostgreSQL/ScramDB (default false)" },
                    "database_url": { "type": "string" }
                },
                "required": ["sql"]
            }
        }
    ])
}

/// Dispatches an MCP `tools/call` invocation and returns `(payload_json, is_error)`.
pub fn call_tool(cfg: &McpServerConfig, name: &str, args: &Value) -> (Value, bool) {
    match dispatch_tool(cfg, name, args) {
        Ok(val) => (val, false),
        Err(err) => (json!({ "error": err.to_string() }), true),
    }
}

fn resolve_db_url(cfg: &McpServerConfig, args: &Value) -> anyhow::Result<String> {
    if let Some(override_url) = args
        .get("database_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !cfg.allow_url_override {
            anyhow::bail!(
                "Per-call database_url override is disabled; restart MCP server with --allow-url-override to permit it"
            );
        }
        return Ok(override_url.to_string());
    }

    cfg.database_url
        .clone()
        .ok_or_else(|| anyhow::anyhow!("No database_url configured or provided"))
}

fn resolve_dialect(cfg: &McpServerConfig, raw_dialect: Option<&str>) -> anyhow::Result<LintDialect> {
    match raw_dialect.map(str::to_ascii_lowercase).as_deref() {
        Some("postgres" | "postgresql" | "pg") => Ok(LintDialect::Postgres),
        Some("scramdb") => Ok(LintDialect::ScramDb),
        Some("sqlite") => Ok(LintDialect::Sqlite),
        Some("generic") => Ok(LintDialect::Generic),
        Some(other) => anyhow::bail!("Unsupported dialect '{other}'"),
        None if cfg
            .database_url
            .as_deref()
            .is_some_and(|u| u.starts_with("scramdb://")) =>
        {
            Ok(LintDialect::ScramDb)
        }
        None => Ok(cfg
            .database_url
            .as_deref()
            .and_then(|u| DatabaseKind::from_url(u).ok())
            .map_or(LintDialect::Generic, DatabaseKind::as_lint_dialect)),
    }
}

fn dispatch_tool(cfg: &McpServerConfig, name: &str, args: &Value) -> anyhow::Result<Value> {
    let engine = MigrationEngine::new(&cfg.migrations_dir, cfg.migration_config.clone());

    match name {
        "inspect_schema" => {
            let db_url = resolve_db_url(cfg, args)?;
            let mut schema = engine.introspect(&db_url)?;
            if let Some(table_filter) = args.get("table").and_then(Value::as_str) {
                schema.tables.retain(|t| t.name == table_filter);
            }
            Ok(serde_json::to_value(schema)?)
        }

        "migration_status" => {
            let db_url = resolve_db_url(cfg, args)?;
            let statuses = engine.status(&db_url)?;
            Ok(serde_json::to_value(statuses)?)
        }

        "migration_lint" => {
            let dialect = resolve_dialect(cfg, args.get("dialect").and_then(Value::as_str))?;
            if let Some(inline_sql) = args.get("sql").and_then(Value::as_str) {
                let report = lint_sql(inline_sql, dialect);
                return Ok(json!({
                    "dialect": dialect,
                    "report": report
                }));
            }

            let results = engine.lint_all(dialect)?;
            let items: Vec<Value> = results
                .into_iter()
                .map(|(mig, report)| {
                    json!({
                        "version": mig.version,
                        "name": mig.name,
                        "format": mig.format,
                        "report": report
                    })
                })
                .collect();
            Ok(json!({
                "dialect": dialect,
                "migrations": items
            }))
        }

        "migration_create" => {
            let mig_name = args
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow::anyhow!("Missing required parameter 'name'"))?;
            let created = engine.create_sql_migration(mig_name)?;

            if let Some(up_sql) = args.get("up_sql").and_then(Value::as_str) {
                std::fs::write(&created.primary_path, up_sql)?;
            }
            if let (Some(down_sql), Some(down_path)) = (
                args.get("down_sql").and_then(Value::as_str),
                created.secondary_path.as_ref(),
            ) {
                std::fs::write(down_path, down_sql)?;
            }

            let dialect = resolve_dialect(cfg, args.get("dialect").and_then(Value::as_str))?;
            let loaded = engine.load_migrations()?;
            let lint = loaded
                .iter()
                .find(|m| m.version == created.version)
                .map(|m| lint_migration(m, dialect));

            Ok(json!({
                "created": created,
                "lint": lint
            }))
        }

        "migration_dry_run" => {
            let db_url = resolve_db_url(cfg, args)?;
            let target = args.get("target_version").and_then(Value::as_i64);
            let rollback_to = args.get("rollback_to").and_then(Value::as_i64);

            let outcome = if let Some(ver) = rollback_to {
                engine.rollback(&db_url, ver, true)?
            } else {
                engine.run(&db_url, target, true)?
            };
            Ok(serde_json::to_value(outcome)?)
        }

        "migration_apply" => {
            if !cfg.allow_migrate {
                anyhow::bail!(
                    "migration_apply is disabled because server started without --allow-migrate"
                );
            }
            let db_url = resolve_db_url(cfg, args)?;
            let target = args.get("target_version").and_then(Value::as_i64);
            let outcome = engine.run(&db_url, target, false)?;
            Ok(serde_json::to_value(outcome)?)
        }

        "generate_parsql_code" => {
            let table_name = args
                .get("table")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow::anyhow!("Missing required parameter 'table'"))?;
            let db_url = resolve_db_url(cfg, args)?;
            let backend = match args.get("backend").and_then(Value::as_str) {
                Some(raw) => CodegenBackend::parse(raw)?,
                None => {
                    if db_url.starts_with("scramdb://") {
                        CodegenBackend::ScramDb
                    } else if matches!(DatabaseKind::from_url(&db_url)?, DatabaseKind::Sqlite) {
                        CodegenBackend::Sqlite
                    } else {
                        CodegenBackend::TokioPostgres
                    }
                }
            };

            let schema = engine.introspect(&db_url)?;
            let table = schema
                .tables
                .iter()
                .find(|t| t.name == table_name)
                .ok_or_else(|| anyhow::anyhow!("Table '{table_name}' not found in schema"))?;

            let code = generate_rust_code(table, backend);
            Ok(json!({
                "table": table_name,
                "backend": format!("{backend:?}"),
                "code": code
            }))
        }

        "explain_query" => {
            let sql = args
                .get("sql")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow::anyhow!("Missing required parameter 'sql'"))?;
            let analyze = args.get("analyze").and_then(Value::as_bool).unwrap_or(false);
            if analyze && !cfg.allow_analyze {
                anyhow::bail!(
                    "EXPLAIN ANALYZE is disabled; restart MCP server with --allow-analyze to permit it"
                );
            }
            let db_url = resolve_db_url(cfg, args)?;
            explain_query(&db_url, sql, analyze)
        }

        other => anyhow::bail!("Unknown MCP tool '{other}'"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_definitions_have_no_stale_version_string() {
        let defs = tool_definitions();
        let gen_tool = defs
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "generate_parsql_code")
            .unwrap();
        let desc = gen_tool["description"].as_str().unwrap();
        assert!(!desc.contains("v0.6.0"), "unexpected stale version in: {desc}");
    }
}
