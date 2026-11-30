//! External editor integration using `parsql_migrations::MigrationEngine`.

use anyhow::{Context, Result};
use parsql_migrations::{MigrationConfig, MigrationEngine};
use std::path::PathBuf;
use std::process::Command;

/// Locates a migration's `.up.sql` file via [`MigrationEngine`] and launches `$EDITOR`.
pub fn edit_migration_file(migrations_dir: &str, version: i64) -> Result<PathBuf> {
    let engine = MigrationEngine::new(migrations_dir, MigrationConfig::default());
    let migrations = engine
        .load_migrations()
        .context("Failed to scan migrations directory")?;

    let mig = migrations
        .into_iter()
        .find(|m| m.version == version)
        .with_context(|| format!("Migration version {version} not found"))?;

    let editor = std::env::var("EDITOR")
        .or_else(|_| std::env::var("VISUAL"))
        .unwrap_or_else(|_| {
            if cfg!(windows) {
                "notepad".to_string()
            } else {
                "vi".to_string()
            }
        });

    let status = Command::new(&editor)
        .arg(&mig.up_path)
        .status()
        .with_context(|| format!("Failed to launch editor '{editor}'"))?;

    if !status.success() {
        anyhow::bail!("Editor exited with status {:?}", status.code());
    }

    Ok(mig.up_path)
}
