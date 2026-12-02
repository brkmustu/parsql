//! Migration runner implementation using simplified traits.

use crate::{
    config::MigrationConfig,
    error::{MigrationError, Result},
    traits_simple::{Migration, MigrationConnection},
    types::{
        MigrationDetails, MigrationMap, MigrationReport, MigrationResult, MigrationState,
        MigrationStatus,
    },
};
use std::time::Instant;

/// Computes a deterministic positive `i64` advisory lock key from a migration table name.
#[must_use]
pub fn migration_lock_key(table_name: &str) -> i64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in table_name.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    i64::try_from(hash & 0x7FFF_FFFF_FFFF_FFFF).unwrap_or(1)
}

#[cfg(any(feature = "postgres", feature = "tokio-postgres"))]
pub(crate) fn format_advisory_lock_sql(lock_id: i64) -> String {
    format!("SELECT pg_advisory_lock({lock_id})")
}

#[cfg(any(feature = "postgres", feature = "tokio-postgres"))]
pub(crate) fn format_advisory_unlock_sql(lock_id: i64) -> String {
    format!("SELECT pg_advisory_unlock({lock_id})")
}

/// The main migration runner.
pub struct MigrationRunner {
    migrations: Vec<Box<dyn Migration>>,
    config: MigrationConfig,
}

impl MigrationRunner {
    /// Create a new migration runner with default configuration.
    #[must_use]
    pub fn new() -> Self {
        Self {
            migrations: Vec::new(),
            config: MigrationConfig::default(),
        }
    }

    /// Create a new migration runner with custom configuration.
    #[must_use]
    pub fn with_config(config: MigrationConfig) -> Self {
        Self {
            migrations: Vec::new(),
            config,
        }
    }

    /// Add a migration to the runner.
    pub fn add_migration(&mut self, migration: Box<dyn Migration>) -> &mut Self {
        self.migrations.push(migration);
        self
    }

    /// Add multiple migrations.
    pub fn add_migrations(&mut self, migrations: Vec<Box<dyn Migration>>) -> &mut Self {
        self.migrations.extend(migrations);
        self
    }

    /// Get the configuration.
    #[must_use]
    pub fn config(&self) -> &MigrationConfig {
        &self.config
    }

    /// Get mutable access to the configuration.
    pub fn config_mut(&mut self) -> &mut MigrationConfig {
        &mut self.config
    }

    /// Run all pending migrations.
    ///
    /// # Errors
    /// Returns an error if locking fails, validation detects duplicate/invalid versions,
    /// checksum verification fails, or a migration gap is found.
    pub fn run(&mut self, conn: &mut dyn MigrationConnection) -> Result<MigrationReport> {
        self.run_to(conn, None)
    }

    /// Run pending migrations up to an optional `target_version` (inclusive).
    ///
    /// # Errors
    /// Returns an error if locking fails, validation detects duplicate/invalid versions,
    /// checksum verification fails, or a migration gap is found.
    pub fn run_to(
        &mut self,
        conn: &mut dyn MigrationConnection,
        target_version: Option<i64>,
    ) -> Result<MigrationReport> {
        let lock_key = migration_lock_key(&self.config.table.table_name);
        conn.acquire_lock(lock_key)?;
        let run_result = self.run_to_locked(conn, target_version);
        let unlock_result = conn.release_lock(lock_key);
        let report = run_result?;
        unlock_result?;
        Ok(report)
    }

    fn run_to_locked(
        &mut self,
        conn: &mut dyn MigrationConnection,
        target_version: Option<i64>,
    ) -> Result<MigrationReport> {
        let mut report = MigrationReport::new();

        if self.config.auto_create_table {
            self.ensure_migration_table(conn)?;
        }

        self.migrations.sort_by_key(|m| m.version());
        self.validate_migrations()?;

        let mut applied = self.get_applied_migrations(conn)?;

        for migration in &self.migrations {
            let version = migration.version();

            if let Some(details) = applied.get(&version) {
                if self.config.verify_checksums
                    && let Some(ref stored) = details.checksum
                {
                    let actual = migration.checksum();
                    if stored != &actual {
                        return Err(MigrationError::ChecksumMismatch {
                            version,
                            expected: stored.clone(),
                            actual,
                        });
                    }
                }
                report.add_skipped(version);
                continue;
            }

            if let Some(target) = target_version
                && version > target
            {
                continue;
            }

            if !self.config.allow_out_of_order {
                self.check_migration_gap(version, &applied)?;
            }

            let result = self.execute_migration(conn, migration.as_ref(), &mut report);

            if result.is_ok() {
                let mut details = MigrationDetails::new(version, migration.name().to_string());
                details.checksum = Some(migration.checksum());
                details.mark_applied(0);
                applied.insert(version, details);
            } else if self.config.stop_on_error {
                report.complete();
                return Ok(report);
            }
        }

        report.complete();
        Ok(report)
    }

    /// Rollback migrations down to `target_version` (exclusive: rolls back versions `> target_version`).
    ///
    /// # Errors
    /// Returns an error if acquiring/releasing the migration lock or querying applied migrations fails.
    pub fn rollback(
        &mut self,
        conn: &mut dyn MigrationConnection,
        target_version: i64,
    ) -> Result<MigrationReport> {
        let lock_key = migration_lock_key(&self.config.table.table_name);
        conn.acquire_lock(lock_key)?;
        let rollback_result = self.rollback_locked(conn, target_version);
        let unlock_result = conn.release_lock(lock_key);
        let report = rollback_result?;
        unlock_result?;
        Ok(report)
    }

    fn rollback_locked(
        &mut self,
        conn: &mut dyn MigrationConnection,
        target_version: i64,
    ) -> Result<MigrationReport> {
        let mut report = MigrationReport::new();
        let applied = self.get_applied_migrations(conn)?;

        self.migrations
            .sort_by_key(|m| std::cmp::Reverse(m.version()));

        for migration in &self.migrations {
            let version = migration.version();

            if version <= target_version {
                break;
            }

            if !applied.contains_key(&version) {
                continue;
            }

            let result = self.execute_rollback(conn, migration.as_ref(), &mut report);

            if result.is_err() && self.config.stop_on_error {
                report.complete();
                return Ok(report);
            }
        }

        report.complete();
        Ok(report)
    }

    /// Get the status of all migrations.
    ///
    /// # Errors
    /// Returns an error if querying applied migrations fails.
    pub fn status(&self, conn: &mut dyn MigrationConnection) -> Result<Vec<MigrationStatus>> {
        let applied = self.get_applied_migrations(conn)?;

        let mut statuses = Vec::new();
        for migration in &self.migrations {
            let version = migration.version();
            let status = if let Some(details) = applied.get(&version) {
                MigrationStatus {
                    version,
                    name: migration.name().to_string(),
                    applied: true,
                    applied_at: details.applied_at,
                    execution_time_ms: details.execution_time_ms,
                }
            } else {
                MigrationStatus {
                    version,
                    name: migration.name().to_string(),
                    applied: false,
                    applied_at: None,
                    execution_time_ms: None,
                }
            };
            statuses.push(status);
        }

        statuses.sort_by_key(|s| s.version);
        Ok(statuses)
    }

    fn ensure_migration_table(&self, conn: &mut dyn MigrationConnection) -> Result<()> {
        let sql = match conn.database_type() {
            "postgresql" | "postgres" => self.config.postgres_create_table_sql(),
            "sqlite" => self.config.sqlite_create_table_sql(),
            "test" => {
                return conn.execute("CREATE TABLE IF NOT EXISTS parsql_migrations (version INT)");
            }
            db => {
                return Err(MigrationError::Custom(format!(
                    "Unsupported database type: {db}"
                )))
            }
        };

        conn.execute(&sql)?;
        Ok(())
    }

    fn get_applied_migrations(&self, conn: &mut dyn MigrationConnection) -> Result<MigrationMap> {
        let records = conn.query_migrations(&self.config.table.table_name)?;

        let mut map = MigrationMap::new();
        for record in records {
            let mut details = MigrationDetails::new(record.version, record.name);
            details.state = MigrationState::Applied;
            details.applied_at = Some(record.applied_at);
            details.checksum = record.checksum;
            details.execution_time_ms = record.execution_time_ms;

            map.insert(record.version, details);
        }

        Ok(map)
    }

    fn validate_migrations(&self) -> Result<()> {
        let mut versions = std::collections::HashSet::new();
        for migration in &self.migrations {
            let version = migration.version();
            if !versions.insert(version) {
                return Err(MigrationError::Custom(format!(
                    "Duplicate migration version: {version}"
                )));
            }

            if version <= 0 {
                return Err(MigrationError::InvalidVersion(version));
            }
        }

        Ok(())
    }

    fn check_migration_gap(&self, version: i64, applied: &MigrationMap) -> Result<()> {
        if applied.is_empty() {
            return Ok(());
        }

        let max_applied = applied
            .keys()
            .filter(|&&v| v < version)
            .max()
            .copied()
            .unwrap_or(0);

        if max_applied == 0 {
            return Ok(());
        }

        for migration in &self.migrations {
            let v = migration.version();
            if v > max_applied && v < version && !applied.contains_key(&v) {
                return Err(MigrationError::MigrationGap(v));
            }
        }

        Ok(())
    }

    fn execute_migration(
        &self,
        conn: &mut dyn MigrationConnection,
        migration: &dyn Migration,
        report: &mut MigrationReport,
    ) -> Result<()> {
        let version = migration.version();
        let name = migration.name();
        let start = Instant::now();
        let use_tx = self.config.transaction_per_migration && migration.requires_transaction();

        let result = if use_tx {
            conn.begin_transaction()?;
            let migration_result = migration.up(conn);
            let elapsed_ms = i64::try_from(start.elapsed().as_millis()).unwrap_or(i64::MAX);
            let record_result = if migration_result.is_ok() {
                self.record_migration(conn, migration, elapsed_ms)
            } else {
                Ok(())
            };

            if migration_result.is_ok() && record_result.is_ok() {
                conn.commit_transaction()?;
                Ok(())
            } else {
                let _ = conn.rollback_transaction();
                migration_result.and(record_result)
            }
        } else {
            let migration_result = migration.up(conn);
            let elapsed_ms = i64::try_from(start.elapsed().as_millis()).unwrap_or(i64::MAX);
            let record_result = if migration_result.is_ok() {
                self.record_migration(conn, migration, elapsed_ms)
            } else {
                Ok(())
            };

            if migration_result.is_ok() && record_result.is_ok() {
                Ok(())
            } else {
                migration_result.and(record_result)
            }
        };

        let execution_time = i64::try_from(start.elapsed().as_millis()).unwrap_or(i64::MAX);

        match result {
            Ok(()) => {
                report.add_success(MigrationResult::success(
                    version,
                    name.to_string(),
                    execution_time,
                ));
                Ok(())
            }
            Err(e) => {
                report.add_failure(MigrationResult::failure(
                    version,
                    name.to_string(),
                    e.to_string(),
                    execution_time,
                ));
                Err(e)
            }
        }
    }

    fn execute_rollback(
        &self,
        conn: &mut dyn MigrationConnection,
        migration: &dyn Migration,
        report: &mut MigrationReport,
    ) -> Result<()> {
        let version = migration.version();
        let name = migration.name();
        let start = Instant::now();
        let use_tx = self.config.transaction_per_migration && migration.requires_transaction();

        let result = if use_tx {
            conn.begin_transaction()?;
            let migration_result = migration.down(conn);
            let record_result = if migration_result.is_ok() {
                self.remove_migration_record(conn, version)
            } else {
                Ok(())
            };

            if migration_result.is_ok() && record_result.is_ok() {
                conn.commit_transaction()?;
                Ok(())
            } else {
                let _ = conn.rollback_transaction();
                migration_result.and(record_result)
            }
        } else {
            let migration_result = migration.down(conn);
            let record_result = if migration_result.is_ok() {
                self.remove_migration_record(conn, version)
            } else {
                Ok(())
            };

            if migration_result.is_ok() && record_result.is_ok() {
                Ok(())
            } else {
                migration_result.and(record_result)
            }
        };

        let execution_time = i64::try_from(start.elapsed().as_millis()).unwrap_or(i64::MAX);

        match result {
            Ok(()) => {
                report.add_success(MigrationResult::success(
                    version,
                    name.to_string(),
                    execution_time,
                ));
                Ok(())
            }
            Err(e) => {
                report.add_failure(MigrationResult::failure(
                    version,
                    name.to_string(),
                    e.to_string(),
                    execution_time,
                ));
                Err(e)
            }
        }
    }

    fn record_migration(
        &self,
        conn: &mut dyn MigrationConnection,
        migration: &dyn Migration,
        execution_time_ms: i64,
    ) -> Result<()> {
        let sql = format!(
            "INSERT INTO {} ({}, {}, {}, {}) VALUES ({}, '{}', '{}', {})",
            self.config.table.table_name,
            self.config.table.version_column,
            self.config.table.name_column,
            self.config.table.checksum_column,
            self.config.table.execution_time_column,
            migration.version(),
            migration.name().replace('\'', "''"),
            migration.checksum(),
            execution_time_ms
        );

        conn.execute(&sql)?;
        Ok(())
    }

    fn remove_migration_record(&self, conn: &mut dyn MigrationConnection, version: i64) -> Result<()> {
        let sql = format!(
            "DELETE FROM {} WHERE {} = {}",
            self.config.table.table_name, self.config.table.version_column, version
        );

        conn.execute(&sql)?;
        Ok(())
    }
}

impl Default for MigrationRunner {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_runner_creation() {
        let runner = MigrationRunner::new();
        assert_eq!(runner.migrations.len(), 0);
        assert!(runner.config.transaction_per_migration);

        let config = MigrationConfig::new().with_transactions(false);
        let runner = MigrationRunner::with_config(config);
        assert!(!runner.config.transaction_per_migration);
    }

    #[test]
    fn test_migration_lock_key_deterministic() {
        let k1 = migration_lock_key("parsql_migrations");
        let k2 = migration_lock_key("parsql_migrations");
        let k3 = migration_lock_key("other_migrations");
        assert_eq!(k1, k2);
        assert_ne!(k1, k3);
        assert!(k1 > 0);
    }
}
