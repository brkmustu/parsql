//! MCP resource definitions and readers (`parsql://schema`, `parsql://migrations/status`, `parsql://config`).

use crate::config::{mask_database_url, McpServerConfig};
use parsql_migrations::MigrationEngine;
use serde_json::{json, Value};

/// Returns MCP `resources/list` descriptors for the 3 exposed resources.
#[must_use]
pub fn resource_definitions() -> Value {
    json!([
        {
            "uri": "parsql://schema",
            "name": "Database Schema",
            "description": "Live introspected tables, columns, indexes, and foreign keys.",
            "mimeType": "application/json"
        },
        {
            "uri": "parsql://migrations/status",
            "name": "Migration Status",
            "description": "Applied/pending migration status, checksum verification, and DDL lint summary.",
            "mimeType": "application/json"
        },
        {
            "uri": "parsql://config",
            "name": "Parsql Server Configuration",
            "description": "Active migration configuration, profile, and credential-redacted database URL.",
            "mimeType": "application/json"
        }
    ])
}

/// Reads an MCP resource by URI.
pub fn read_resource(cfg: &McpServerConfig, uri: &str) -> anyhow::Result<Value> {
    let payload: Value = match uri {
        "parsql://schema" => {
            let url = cfg
                .database_url
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("No database_url configured for parsql://schema"))?;
            let engine = MigrationEngine::new(&cfg.migrations_dir, cfg.migration_config.clone());
            serde_json::to_value(engine.introspect(url)?)?
        }

        "parsql://migrations/status" => {
            let url = cfg.database_url.as_deref().ok_or_else(|| {
                anyhow::anyhow!("No database_url configured for parsql://migrations/status")
            })?;
            let engine = MigrationEngine::new(&cfg.migrations_dir, cfg.migration_config.clone());
            serde_json::to_value(engine.status(url)?)?
        }

        "parsql://config" => {
            json!({
                "migrations_dir": cfg.migrations_dir,
                "table_name": cfg.migration_config.table.table_name,
                "transaction_per_migration": cfg.migration_config.transaction_per_migration,
                "verify_checksums": cfg.migration_config.verify_checksums,
                "allow_out_of_order": cfg.migration_config.allow_out_of_order,
                "active_profile": cfg.active_profile,
                "allow_migrate": cfg.allow_migrate,
                "allow_url_override": cfg.allow_url_override,
                "allow_analyze": cfg.allow_analyze,
                "database_url": cfg.database_url.as_deref().map(mask_database_url),
            })
        }

        other => anyhow::bail!("Unknown MCP resource URI '{other}'"),
    };

    Ok(json!({
        "contents": [{
            "uri": uri,
            "mimeType": "application/json",
            "text": serde_json::to_string_pretty(&payload)?
        }]
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_resource_includes_override_and_analyze_flags() {
        let cfg = McpServerConfig {
            allow_url_override: true,
            allow_analyze: true,
            ..McpServerConfig::default()
        };
        let res = read_resource(&cfg, "parsql://config").unwrap();
        let text = res["contents"][0]["text"].as_str().unwrap();
        let parsed: Value = serde_json::from_str(text).unwrap();
        assert_eq!(parsed["allow_url_override"], true);
        assert_eq!(parsed["allow_analyze"], true);
    }
}
