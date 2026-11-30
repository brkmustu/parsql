//! Schema introspection command implementation.

use crate::config::Config;
use anyhow::{bail, Context, Result};
use colored::Colorize;
use parsql_migrations::{introspect_from_migrations, DatabaseSchema, MigrationEngine};
use std::fs;
use std::path::Path;

/// Input source for schema dump and drift check operations.
pub enum SchemaSource {
    /// Live database connection URL.
    Live(String),
    /// Offline SQL migration directory or `.sql` schema file.
    Migrations {
        /// Path to migration directory or `.sql` file.
        path: String,
        /// SQL dialect hint (`auto`, `postgres`, `postgresql`, `scramdb`, `sqlite`).
        dialect: String,
    },
}

fn load_schema_from_source(source: &SchemaSource, config: &Config) -> Result<DatabaseSchema> {
    match source {
        SchemaSource::Live(database_url) => {
            let engine = MigrationEngine::new(
                &config.migrations.directory,
                config.to_parsql_migration_config(),
            );
            engine
                .introspect(database_url)
                .context("Failed to introspect database schema")
        }
        SchemaSource::Migrations { path, dialect } => {
            introspect_from_migrations(Path::new(path), Some(dialect.as_str())).with_context(|| {
                format!("Failed to extract offline schema from migrations at '{path}'")
            })
        }
    }
}

/// Introspects the target database schema and prints it as human-readable text or JSON.
pub fn handle_command(database_url: &str, config: &Config, json: bool) -> Result<()> {
    let engine = MigrationEngine::new(
        &config.migrations.directory,
        config.to_parsql_migration_config(),
    );

    let schema = engine
        .introspect(database_url)
        .context("Failed to introspect database schema")?;

    if json {
        let serialized = serde_json::to_string_pretty(&schema)
            .context("Failed to serialize database schema to JSON")?;
        println!("{serialized}");
        return Ok(());
    }

    println!(
        "{} ({}, {} table(s))",
        "Database Schema".bright_blue().bold(),
        schema.dialect,
        schema.tables.len()
    );
    println!("{}", "===============".bright_blue());

    if schema.tables.is_empty() {
        println!("No tables found.");
        return Ok(());
    }

    for table in &schema.tables {
        println!("\n{} {}", "Table:".cyan().bold(), table.name.bold());
        if !table.schema.is_empty() && table.schema != "main" {
            println!("  Schema: {}", table.schema);
        }

        println!("  Columns:");
        for col in &table.columns {
            let mut flags = Vec::new();
            if col.is_primary_key {
                flags.push("PK".yellow().to_string());
            }
            if !col.nullable {
                flags.push("NOT NULL".to_string());
            }
            if let Some(ref def) = col.default_value {
                flags.push(format!("DEFAULT {def}"));
            }
            let suffix = if flags.is_empty() {
                String::new()
            } else {
                format!(" [{}]", flags.join(", "))
            };
            println!("    - {}: {}{}", col.name, col.data_type.dimmed(), suffix);
        }

        if !table.indexes.is_empty() {
            println!("  Indexes:");
            for idx in &table.indexes {
                let kind = if idx.is_unique { "UNIQUE " } else { "" };
                println!("    - {}{} ({})", kind, idx.name, idx.columns.join(", "));
            }
        }

        if !table.foreign_keys.is_empty() {
            println!("  Foreign Keys:");
            for fk in &table.foreign_keys {
                println!(
                    "    - {} -> {}.{}",
                    fk.column, fk.referenced_table, fk.referenced_column
                );
            }
        }
    }

    Ok(())
}

/// Introspects the target database schema and writes it to `output_path` as formatted JSON.
pub fn handle_dump(database_url: &str, config: &Config, output_path: &str) -> Result<()> {
    handle_dump_from(&SchemaSource::Live(database_url.to_string()), config, output_path)
}

/// Extracts schema from either a live database or offline migration DDL files and writes JSON.
pub fn handle_dump_from(
    source: &SchemaSource,
    config: &Config,
    output_path: &str,
) -> Result<()> {
    let schema = load_schema_from_source(source, config)?;
    let serialized = serde_json::to_string_pretty(&schema)
        .context("Failed to serialize database schema to JSON")?;
    let out = Path::new(output_path);
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).context("Failed to create snapshot parent directory")?;
    }
    fs::write(out, format!("{serialized}\n"))
        .with_context(|| format!("Failed to write schema snapshot to '{}'", out.display()))?;
    println!(
        "{} Wrote {} table(s) ({}) to {}",
        "✓".green().bold(),
        schema.tables.len(),
        schema.dialect,
        out.display()
    );
    Ok(())
}

/// Checks the live database schema against a saved JSON snapshot, failing if any drift is detected.
pub fn handle_check(database_url: &str, config: &Config, file_path: &str) -> Result<()> {
    handle_check_from(&SchemaSource::Live(database_url.to_string()), config, file_path)
}

/// Checks a live database or offline migrations against a saved JSON snapshot, exiting non-zero
/// on schema drift.
pub fn handle_check_from(
    source: &SchemaSource,
    config: &Config,
    file_path: &str,
) -> Result<()> {
    let raw = fs::read_to_string(file_path)
        .with_context(|| format!("Failed to read schema snapshot '{file_path}'"))?;
    let expected: DatabaseSchema = serde_json::from_str(&raw)
        .with_context(|| format!("Failed to parse schema snapshot '{file_path}'"))?;

    let actual = load_schema_from_source(source, config)?;

    let diff = actual.diff(&expected);
    if diff.is_empty() {
        println!(
            "{} Schema matches snapshot '{}' ({} table(s)).",
            "✓".green().bold(),
            file_path,
            actual.tables.len()
        );
        return Ok(());
    }

    eprintln!(
        "{} Schema drift detected against '{}':\n{}",
        "✗".red().bold(),
        file_path,
        diff
    );
    bail!("Schema drift detected against '{file_path}'");
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use tempfile::tempdir;

    #[test]
    fn test_schema_dump_and_check_roundtrip_and_drift() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        let snap_path = dir.path().join("parsql-schema.json");
        let db_url = format!("sqlite:{}", db_path.display());

        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL UNIQUE);",
        )
        .unwrap();

        let cfg = Config::default();
        let snap_str = snap_path.to_str().unwrap();

        handle_dump(&db_url, &cfg, snap_str).unwrap();
        assert!(snap_path.is_file());
        handle_check(&db_url, &cfg, snap_str).unwrap();

        // Introduce schema drift in DB
        conn.execute_batch("ALTER TABLE users ADD COLUMN role TEXT;")
            .unwrap();
        let err = handle_check(&db_url, &cfg, snap_str).unwrap_err();
        assert!(err.to_string().contains("Schema drift detected"));
    }

    #[test]
    fn test_schema_dump_and_check_from_offline_migrations() {
        let dir = tempdir().unwrap();
        let mig_dir = dir.path().join("migrations");
        fs::create_dir_all(&mig_dir).unwrap();
        fs::write(
            mig_dir.join("001_init.up.sql"),
            "CREATE TABLE accounts (id BIGINT PRIMARY KEY, email TEXT NOT NULL UNIQUE);",
        )
        .unwrap();
        let snap_path = dir.path().join("parsql-schema.json");
        let cfg = Config::default();
        let mig_str = mig_dir.to_str().unwrap().to_string();
        let snap_str = snap_path.to_str().unwrap();

        let src = SchemaSource::Migrations {
            path: mig_str.clone(),
            dialect: "postgresql".to_string(),
        };
        handle_dump_from(&src, &cfg, snap_str).unwrap();
        handle_check_from(&src, &cfg, snap_str).unwrap();

        fs::write(
            mig_dir.join("002_add_role.up.sql"),
            "ALTER TABLE accounts ADD COLUMN role TEXT NOT NULL DEFAULT 'member';",
        )
        .unwrap();
        let err = handle_check_from(&src, &cfg, snap_str).unwrap_err();
        assert!(err.to_string().contains("Schema drift detected"));

        // Offline SQLite migrations check
        let sq_dir = dir.path().join("sq_migrations");
        fs::create_dir_all(&sq_dir).unwrap();
        fs::write(
            sq_dir.join("001_devices.sql"),
            "CREATE TABLE devices (id TEXT PRIMARY KEY, active INTEGER NOT NULL DEFAULT 1);",
        )
        .unwrap();
        let sq_snap = dir.path().join("sq-schema.json");
        let sq_src = SchemaSource::Migrations {
            path: sq_dir.to_str().unwrap().to_string(),
            dialect: "sqlite".to_string(),
        };
        handle_dump_from(&sq_src, &cfg, sq_snap.to_str().unwrap()).unwrap();
        handle_check_from(&sq_src, &cfg, sq_snap.to_str().unwrap()).unwrap();
    }
}
