//! Configuration and credential-redaction utilities for `parsql-mcp`.

use parsql_migrations::MigrationConfig;
use std::path::PathBuf;

/// Runtime configuration for [`crate::McpServer`].
#[derive(Debug, Clone)]
pub struct McpServerConfig {
    /// Directory containing migration files.
    pub migrations_dir: PathBuf,
    /// Migration engine settings (`table`, `transaction_per_migration`, `verify_checksums`, etc.).
    pub migration_config: MigrationConfig,
    /// Optional default database URL (`postgresql://...`, `scramdb://...`, or `sqlite:...`).
    pub database_url: Option<String>,
    /// Active profile name from `parsql.toml`, if any.
    pub active_profile: Option<String>,
    /// Whether `migration_apply` is permitted (`false` by default).
    pub allow_migrate: bool,
    /// Whether per-call `database_url` overrides are permitted in tool arguments (`false` by default).
    pub allow_url_override: bool,
    /// Whether `EXPLAIN ANALYZE` is permitted in `explain_query` (`false` by default).
    pub allow_analyze: bool,
    /// Whether verbose diagnostics should be emitted to `stderr`.
    pub verbose: bool,
}

impl Default for McpServerConfig {
    fn default() -> Self {
        Self {
            migrations_dir: PathBuf::from("migrations"),
            migration_config: MigrationConfig::default(),
            database_url: None,
            active_profile: None,
            allow_migrate: false,
            allow_url_override: false,
            allow_analyze: false,
            verbose: false,
        }
    }
}

/// Redacts embedded passwords from a database URL or libpq keyword connection string.
#[must_use]
pub fn mask_database_url(url: &str) -> String {
    if let Some(scheme_end) = url.find("://") {
        let scheme = &url[..scheme_end + 3];
        let rest = &url[scheme_end + 3..];
        if let Some(at_pos) = rest.find('@') {
            let auth = &rest[..at_pos];
            let host_and_path = &rest[at_pos + 1..];
            if let Some((user, _pass)) = auth.split_once(':') {
                return format!("{scheme}{user}:***@{host_and_path}");
            }
        }
        return url.to_string();
    }

    url.split_whitespace()
        .map(|token| {
            if let Some((k, _v)) = token.split_once('=')
                && k.eq_ignore_ascii_case("password")
            {
                return "password=***".to_string();
            }
            token.to_string()
        })
        .collect::<Vec<_>>()
        .join(" ")
}
