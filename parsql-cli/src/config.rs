//! Configuration handling for parsql CLI

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Config {
    #[serde(default)]
    pub migrations: MigrationConfig,

    #[serde(default)]
    pub database: Option<DatabaseConfig>,

    #[serde(default)]
    pub profiles: BTreeMap<String, ProfileConfig>,

    #[serde(default)]
    pub scope: ScopeConfig,

    #[serde(skip)]
    pub database_url: Option<String>,

    #[serde(skip)]
    pub active_profile: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ScopeConfig {
    #[serde(default)]
    pub tables: BTreeMap<String, ScopeColumns>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum ScopeColumns {
    Single(String),
    Multiple(Vec<String>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MigrationConfig {
    #[serde(default = "default_migrations_dir")]
    pub directory: String,

    #[serde(default = "default_table_name")]
    pub table_name: String,

    #[serde(default = "default_true")]
    pub transaction_per_migration: bool,

    #[serde(default)]
    pub allow_out_of_order: bool,

    #[serde(default = "default_true")]
    pub verify_checksums: bool,

    #[serde(default)]
    pub auto_create_table: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatabaseConfig {
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProfileConfig {
    #[serde(default)]
    pub database_url: Option<String>,
    #[serde(default)]
    pub database: Option<DatabaseConfig>,
    #[serde(default)]
    pub directory: Option<String>,
    #[serde(default)]
    pub table_name: Option<String>,
    #[serde(default)]
    pub transaction_per_migration: Option<bool>,
    #[serde(default)]
    pub allow_out_of_order: Option<bool>,
    #[serde(default)]
    pub verify_checksums: Option<bool>,
    #[serde(default)]
    pub auto_create_table: Option<bool>,
}

impl MigrationConfig {
    pub fn to_parsql_migrations_config(&self) -> parsql_migrations::config::MigrationConfig {
        let mut config = parsql_migrations::config::MigrationConfig::default();
        config.table.table_name = self.table_name.clone();
        config.transaction_per_migration = self.transaction_per_migration;
        config.verify_checksums = self.verify_checksums;
        config.allow_out_of_order = self.allow_out_of_order;
        config.auto_create_table = self.auto_create_table.unwrap_or(true);
        config
    }
}

impl Default for MigrationConfig {
    fn default() -> Self {
        Self {
            directory: default_migrations_dir(),
            table_name: default_table_name(),
            transaction_per_migration: true,
            allow_out_of_order: false,
            verify_checksums: true,
            auto_create_table: Some(true),
        }
    }
}

fn default_migrations_dir() -> String {
    "migrations".to_string()
}

fn default_table_name() -> String {
    "parsql_migrations".to_string()
}

fn default_true() -> bool {
    true
}

pub fn load_config(path: &str) -> Result<Config> {
    let config_path = Path::new(path);
    
    if !config_path.exists() {
        // Return default config if file doesn't exist
        return Ok(Config::default());
    }
    
    let contents = fs::read_to_string(config_path)
        .with_context(|| format!("Failed to read config file: {}", path))?;
    
    let mut config: Config = toml::from_str(&contents)
        .with_context(|| format!("Failed to parse config file: {}", path))?;
    
    // If database URL is in config, use it
    if let Some(ref db_config) = config.database {
        config.database_url = Some(db_config.url.clone());
    }
    
    Ok(config)
}

impl Config {
    pub fn to_parsql_migration_config(&self) -> parsql_migrations::MigrationConfig {
        let mut config = parsql_migrations::MigrationConfig::default();
        
        config.table.table_name = self.migrations.table_name.clone();
        config.transaction_per_migration = self.migrations.transaction_per_migration;
        config.allow_out_of_order = self.migrations.allow_out_of_order;
        config.verify_checksums = self.migrations.verify_checksums;
        
        if let Some(auto_create) = self.migrations.auto_create_table {
            config.auto_create_table = auto_create;
        }
        
        config
    }

    /// Create a default config with custom migrations directory (useful for testing)
    pub fn default_with_directory(directory: &str) -> Self {
        let mut config = Config::default();
        config.migrations.directory = directory.to_string();
        config
    }

    /// Apply named configuration profile overrides onto this configuration.
    pub fn apply_profile(&mut self, name: &str) -> Result<()> {
        let Some(profile) = self.profiles.get(name).cloned() else {
            let available = self.profile_names();
            if available.is_empty() {
                anyhow::bail!("Profile '{name}' not found (no profiles defined in parsql.toml)");
            }
            anyhow::bail!(
                "Profile '{name}' not found. Available profiles: {}",
                available.join(", ")
            );
        };

        if let Some(url) = profile.database_url.or_else(|| profile.database.as_ref().map(|d| d.url.clone())) {
            self.database_url = Some(url.clone());
            self.database = Some(DatabaseConfig { url });
        }
        if let Some(dir) = profile.directory {
            self.migrations.directory = dir;
        }
        if let Some(table) = profile.table_name {
            self.migrations.table_name = table;
        }
        if let Some(tx) = profile.transaction_per_migration {
            self.migrations.transaction_per_migration = tx;
        }
        if let Some(ooo) = profile.allow_out_of_order {
            self.migrations.allow_out_of_order = ooo;
        }
        if let Some(verify) = profile.verify_checksums {
            self.migrations.verify_checksums = verify;
        }
        if let Some(auto_create) = profile.auto_create_table {
            self.migrations.auto_create_table = Some(auto_create);
        }

        self.active_profile = Some(name.to_string());
        Ok(())
    }

    /// Return sorted profile names defined in configuration.
    #[must_use]
    pub fn profile_names(&self) -> Vec<String> {
        self.profiles.keys().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_scope_tables_single_and_multiple_columns() {
        let toml = r#"
[migrations]
directory = "migrations"

[scope.tables]
vaults = "user_id"
"auth.sessions" = ["tenant_id", "user_id"]
"#;
        let cfg: Config = toml::from_str(toml).expect("parsql.toml should deserialize cleanly");
        assert_eq!(
            cfg.scope.tables.get("vaults"),
            Some(&ScopeColumns::Single("user_id".to_string()))
        );
        assert_eq!(
            cfg.scope.tables.get("auth.sessions"),
            Some(&ScopeColumns::Multiple(vec![
                "tenant_id".to_string(),
                "user_id".to_string(),
            ]))
        );
    }

    #[test]
    fn parses_config_without_scope_section() {
        let cfg: Config = toml::from_str("[migrations]\ndirectory = \"sql\"\n")
            .expect("config without [scope] should remain valid");
        assert!(cfg.scope.tables.is_empty());
    }
}