//! Parsql CLI library
//!
//! This crate provides the command-line interface for the parsql database toolkit.

use clap::{Subcommand, ValueEnum};
use parsql_migrations::LintSeverity;
use serde::Serialize;
use std::path::Path;

pub mod config;
pub mod utils;
pub mod commands;
pub mod ui;

/// Output format for machine-readable CLI bridge commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum OutputFormat {
    #[default]
    Text,
    Json,
}

/// Single diagnostic item emitted by `--format json`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct JsonDiagnostic {
    pub code: String,
    pub severity: &'static str,
    pub file: Option<String>,
    pub line: Option<usize>,
    pub message: String,
}

/// Locked JSON bridge envelope (`schema_version = 1`).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct JsonReport {
    pub schema_version: u32,
    pub tool: &'static str,
    pub version: &'static str,
    pub command: &'static str,
    pub ok: bool,
    pub diagnostics: Vec<JsonDiagnostic>,
}

impl JsonReport {
    #[must_use]
    pub fn new(command: &'static str, ok: bool, diagnostics: Vec<JsonDiagnostic>) -> Self {
        Self {
            schema_version: 1,
            tool: "parsql",
            version: env!("CARGO_PKG_VERSION"),
            command,
            ok,
            diagnostics,
        }
    }
}

/// Converts [`LintSeverity`] to the wire-contract string (`"error" | "warning" | "info"`).
#[must_use]
pub const fn lint_severity_str(severity: LintSeverity) -> &'static str {
    match severity {
        LintSeverity::Error => "error",
        LintSeverity::Warning => "warning",
        LintSeverity::Info => "info",
    }
}

/// Normalizes a filesystem path for JSON output using forward slashes.
#[must_use]
pub fn normalize_path_str(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    raw.strip_prefix("./").unwrap_or(&raw).to_string()
}

#[derive(Subcommand)]
pub enum MigrateCommands {
    /// Create a new migration
    #[command(alias = "c")]
    Create {
        /// Migration name (e.g., "create_users_table")
        name: String,

        /// Migration type
        #[arg(short = 't', long, default_value = "sql", value_parser = ["sql", "rust"])]
        migration_type: String,

        /// Migrations directory override (defaults to `parsql.toml` setting)
        #[arg(long)]
        dir: Option<String>,
    },

    /// Run pending migrations
    #[command(alias = "r")]
    Run {
        /// Target database URL (overrides global --database-url)
        #[arg(long)]
        database_url: Option<String>,

        /// Migrations directory override (defaults to `parsql.toml` setting)
        #[arg(long)]
        dir: Option<String>,

        /// Dry run - show what would be executed without applying
        #[arg(long)]
        dry_run: bool,

        /// Target version (run up to this version)
        #[arg(long)]
        target: Option<i64>,
    },

    /// Rollback migrations
    #[command(alias = "b")]
    Rollback {
        /// Target version to rollback to
        #[arg(long, short = 't')]
        to: i64,

        /// Target database URL (overrides global --database-url)
        #[arg(long)]
        database_url: Option<String>,

        /// Migrations directory override (defaults to `parsql.toml` setting)
        #[arg(long)]
        dir: Option<String>,

        /// Dry run - show what would be rolled back without executing
        #[arg(long)]
        dry_run: bool,
    },

    /// Show migration status
    #[command(alias = "s")]
    Status {
        /// Target database URL (overrides global --database-url)
        #[arg(long)]
        database_url: Option<String>,

        /// Migrations directory override (defaults to `parsql.toml` setting)
        #[arg(long)]
        dir: Option<String>,

        /// Show detailed information including checksums
        #[arg(long)]
        detailed: bool,
    },

    /// Validate migration files
    #[command(alias = "v")]
    Validate {
        /// Migrations directory override (defaults to `parsql.toml` setting)
        #[arg(long)]
        dir: Option<String>,

        /// Check for version gaps
        #[arg(long)]
        check_gaps: bool,

        /// Verify migration checksums
        #[arg(long)]
        verify_checksums: bool,

        /// Output format (text or json)
        #[arg(long, value_enum, default_value_t = OutputFormat::Text)]
        format: OutputFormat,
    },

    /// List migration files
    #[command(alias = "l")]
    List {
        /// Migrations directory override (defaults to `parsql.toml` setting)
        #[arg(long)]
        dir: Option<String>,

        /// Show only pending migrations
        #[arg(long)]
        pending: bool,

        /// Show only applied migrations
        #[arg(long)]
        applied: bool,
    },

    /// Lint migration SQL files for dangerous DDL operations
    Lint {
        /// SQL dialect for linting rules (postgres, scramdb, sqlite, generic)
        #[arg(long)]
        dialect: Option<String>,

        /// Migrations directory override (defaults to `parsql.toml` setting)
        #[arg(long)]
        dir: Option<String>,

        /// Only lint migrations with version >= SINCE
        #[arg(long)]
        since: Option<i64>,

        /// Lint a single SQL file directly instead of scanning the migrations directory
        #[arg(long)]
        file: Option<String>,

        /// Exit with a non-zero status if error-severity issues are found
        #[arg(long)]
        strict: bool,

        /// Output format (text or json)
        #[arg(long, value_enum, default_value_t = OutputFormat::Text)]
        format: OutputFormat,
    },

    /// Adopt existing applied rows from `_sqlx_migrations` into `parsql_migrations`
    AdoptSqlx {
        /// Target database URL (overrides global --database-url)
        #[arg(long)]
        database_url: Option<String>,

        /// Migrations directory override (defaults to `parsql.toml` setting)
        #[arg(long)]
        dir: Option<String>,

        /// Dry run - show versions that would be adopted without modifying the database
        #[arg(long)]
        dry_run: bool,
    },
}

/// Subcommands under `parsql schema`
#[derive(Subcommand)]
pub enum SchemaCommands {
    /// Dump introspected schema snapshot to a JSON file for compile-time validation
    Dump {
        /// Output snapshot file path
        #[arg(short, long, default_value = "parsql-schema.json")]
        output: String,

        /// Target database URL (overrides global --database-url)
        #[arg(long)]
        database_url: Option<String>,

        /// Generate offline snapshot directly from migration SQL directory or .sql file
        #[arg(long)]
        from_migrations: Option<String>,

        /// SQL dialect used with --from-migrations (auto, postgres, postgresql, scramdb, sqlite)
        #[arg(
            long,
            default_value = "auto",
            value_parser = ["auto", "postgres", "postgresql", "scramdb", "sqlite"]
        )]
        dialect: String,
    },

    /// Check live database schema (or offline migrations) against a saved JSON snapshot (exits non-zero on drift)
    Check {
        /// Snapshot file path
        #[arg(short, long, default_value = "parsql-schema.json")]
        file: String,

        /// Target database URL (overrides global --database-url)
        #[arg(long)]
        database_url: Option<String>,

        /// Compare saved snapshot against offline migration SQL directory or .sql file instead of live DB
        #[arg(long)]
        from_migrations: Option<String>,

        /// SQL dialect used with --from-migrations (auto, postgres, postgresql, scramdb, sqlite)
        #[arg(
            long,
            default_value = "auto",
            value_parser = ["auto", "postgres", "postgresql", "scramdb", "sqlite"]
        )]
        dialect: String,

        /// Output format (text or json)
        #[arg(long, value_enum, default_value_t = OutputFormat::Text)]
        format: OutputFormat,
    },
}