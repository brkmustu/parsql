//! Asynchronous `PostgreSQL` & `SQLite` migration runner (`tokio-postgres`, `deadpool-postgres`, `AsyncSqlitePool`).

#[cfg(feature = "tokio-postgres")]
use std::collections::{HashMap, HashSet};
#[cfg(feature = "tokio-postgres")]
use std::time::Instant;

#[cfg(feature = "tokio-postgres")]
use chrono::{DateTime, Utc};
#[cfg(feature = "tokio-postgres")]
use tokio_postgres::Client;

use crate::config::MigrationConfig;
use crate::error::{MigrationError, Result};
use crate::loader::SqlFileMigration;
#[cfg(feature = "tokio-postgres")]
use crate::runner_simple::migration_lock_key;
#[cfg(feature = "tokio-postgres")]
use crate::traits_simple::{Migration, MigrationRecord};
use crate::types::{MigrationReport, MigrationStatus};
#[cfg(feature = "tokio-postgres")]
use crate::types::MigrationResult;

/// Asynchronous migration runner for `tokio-postgres` clients and `deadpool-postgres` pools.
pub struct AsyncMigrationRunner {
    migrations: Vec<SqlFileMigration>,
    config: MigrationConfig,
}

impl AsyncMigrationRunner {
    /// Creates a new [`AsyncMigrationRunner`] with default configuration.
    #[must_use]
    pub fn new() -> Self {
        Self {
            migrations: Vec::new(),
            config: MigrationConfig::default(),
        }
    }

    /// Creates a new [`AsyncMigrationRunner`] with the given [`MigrationConfig`].
    #[must_use]
    pub fn with_config(config: MigrationConfig) -> Self {
        Self {
            migrations: Vec::new(),
            config,
        }
    }

    /// Adds a SQL file migration to the runner.
    pub fn add_migration(&mut self, migration: SqlFileMigration) -> &mut Self {
        self.migrations.push(migration);
        self
    }

    /// Adds an embedded SQL migration directly by version, name, and SQL string.
    pub fn add_sql(
        &mut self,
        version: i64,
        name: impl Into<String>,
        up_sql: impl Into<String>,
    ) -> &mut Self {
        self.migrations
            .push(SqlFileMigration::embedded(version, name, up_sql));
        self
    }

    /// Adds multiple SQL file migrations to the runner.
    pub fn add_migrations(&mut self, migrations: Vec<SqlFileMigration>) -> &mut Self {
        self.migrations.extend(migrations);
        self
    }

    /// Runs all pending migrations on a `tokio_postgres::Client`.
    ///
    /// # Errors
    /// Returns an error if locking, validation, checksum verification, or SQL execution fails.
    #[cfg(feature = "tokio-postgres")]
    pub async fn run(&mut self, client: &mut Client) -> Result<MigrationReport> {
        self.run_to(client, None).await
    }

    /// Runs pending migrations up to an optional `target_version`.
    ///
    /// # Errors
    /// Returns an error if locking, validation, checksum verification, or SQL execution fails.
    #[cfg(feature = "tokio-postgres")]
    pub async fn run_to(
        &mut self,
        client: &mut Client,
        target_version: Option<i64>,
    ) -> Result<MigrationReport> {
        let lock_key = migration_lock_key(&self.config.table.table_name);
        let locked = acquire_advisory_lock(client, lock_key).await?;

        let res = self.run_to_locked(client, target_version).await;
        if locked {
            release_advisory_lock(client, lock_key).await?;
        }

        res
    }

    #[cfg(feature = "tokio-postgres")]
    fn verify_applied_checksum(
        &self,
        migration: &SqlFileMigration,
        rec: &MigrationRecord,
    ) -> Result<()> {
        if self.config.verify_checksums
            && let Some(ref stored) = rec.checksum
        {
            let actual = migration.checksum();
            if stored != &actual {
                return Err(MigrationError::ChecksumMismatch {
                    version: migration.version,
                    expected: stored.clone(),
                    actual,
                });
            }
        }
        Ok(())
    }

    #[cfg(feature = "tokio-postgres")]
    async fn run_to_locked(
        &mut self,
        client: &mut Client,
        target_version: Option<i64>,
    ) -> Result<MigrationReport> {
        let mut report = MigrationReport::new();

        if self.config.auto_create_table {
            let create_sql = self.config.postgres_create_table_sql();
            self.exec_batch_with_retry(client, &create_sql).await?;
        }

        self.migrations.sort_by_key(|m| m.version);
        self.validate_migrations()?;

        let mut applied = self.query_applied_map(client).await?;

        for migration in &self.migrations {
            let version = migration.version;
            if let Some(rec) = applied.get(&version) {
                self.verify_applied_checksum(migration, rec)?;
                report.add_skipped(version);
                continue;
            }

            if let Some(target) = target_version
                && version > target
            {
                continue;
            }

            if !self.config.allow_out_of_order {
                check_gap(version, &self.migrations, &applied)?;
            }

            let start = Instant::now();
            let err_opt: Option<MigrationError> = match self
                .apply_single_migration_with_retry(client, migration, start)
                .await
            {
                Ok(()) => {
                    let elapsed = i64::try_from(start.elapsed().as_millis()).unwrap_or(i64::MAX);
                    applied.insert(
                        version,
                        MigrationRecord {
                            version,
                            name: migration.name.clone(),
                            applied_at: Utc::now(),
                            checksum: Some(migration.checksum()),
                            execution_time_ms: Some(elapsed),
                        },
                    );
                    report.add_success(MigrationResult::success(
                        version,
                        migration.name.clone(),
                        elapsed,
                    ));
                    None
                }
                Err(ApplyOutcome::DuplicateVersion(err)) => {
                    // Concurrent runner won the race to apply this version (for example when
                    // advisory locks are unsupported on ScramDB). Re-verify checksum and skip.
                    let refreshed = self.query_applied_map(client).await?;
                    if let Some(rec) = refreshed.get(&version) {
                        self.verify_applied_checksum(migration, rec)?;
                        applied.insert(version, rec.clone());
                        report.add_skipped(version);
                        None
                    } else {
                        Some(err)
                    }
                }
                Err(ApplyOutcome::Fatal(e) | ApplyOutcome::Retryable(e)) => Some(e),
            };

            if let Some(err) = err_opt {
                let elapsed = i64::try_from(start.elapsed().as_millis()).unwrap_or(i64::MAX);
                report.add_failure(MigrationResult::failure(
                    version,
                    migration.name.clone(),
                    err.to_string(),
                    elapsed,
                ));
                if self.config.stop_on_error {
                    report.complete();
                    return Ok(report);
                }
            }
        }

        report.complete();
        Ok(report)
    }

    #[cfg(feature = "tokio-postgres")]
    async fn exec_batch_with_retry(&self, client: &Client, sql: &str) -> Result<()> {
        let max_attempts = self.config.max_retries.saturating_add(1);
        for attempt in 0..max_attempts {
            match client.batch_execute(sql).await {
                Ok(()) => return Ok(()),
                Err(e) if attempt + 1 < max_attempts && is_transient_pg_error(&e) => {
                    let backoff = retry_backoff(self.config.retry_delay, attempt);
                    tokio::time::sleep(backoff).await;
                }
                Err(e) => return Err(MigrationError::database(e.to_string())),
            }
        }
        Ok(())
    }

    #[cfg(feature = "tokio-postgres")]
    async fn apply_single_migration_with_retry(
        &self,
        client: &mut Client,
        migration: &SqlFileMigration,
        start: Instant,
    ) -> std::result::Result<(), ApplyOutcome> {
        let max_attempts = self.config.max_retries.saturating_add(1);
        for attempt in 0..max_attempts {
            match self
                .apply_single_migration(client, migration, start)
                .await
            {
                Ok(()) => return Ok(()),
                Err(ApplyOutcome::Fatal(e)) => return Err(ApplyOutcome::Fatal(e)),
                Err(ApplyOutcome::DuplicateVersion(e)) => {
                    return Err(ApplyOutcome::DuplicateVersion(e));
                }
                Err(ApplyOutcome::Retryable(e)) => {
                    if attempt + 1 < max_attempts {
                        let backoff = retry_backoff(self.config.retry_delay, attempt);
                        tokio::time::sleep(backoff).await;
                    } else {
                        return Err(ApplyOutcome::Fatal(e));
                    }
                }
            }
        }
        unreachable!()
    }

    #[cfg(feature = "tokio-postgres")]
    async fn apply_single_migration(
        &self,
        client: &mut Client,
        migration: &SqlFileMigration,
        start: Instant,
    ) -> std::result::Result<(), ApplyOutcome> {
        let version = migration.version;
        let use_tx = self.config.transaction_per_migration && migration.requires_transaction();
        let checksum = migration.checksum();
        let insert_sql = format!(
            "INSERT INTO {} ({}, {}, {}, {}) VALUES ($1, $2, $3, $4)",
            self.config.table.table_name,
            self.config.table.version_column,
            self.config.table.name_column,
            self.config.table.checksum_column,
            self.config.table.execution_time_column
        );

        let classify = |e: tokio_postgres::Error| -> ApplyOutcome {
            if is_transient_pg_error(&e) {
                ApplyOutcome::Retryable(MigrationError::database(e.to_string()))
            } else if is_duplicate_migration_version_error(&e, &self.config.table.table_name) {
                ApplyOutcome::DuplicateVersion(MigrationError::database(e.to_string()))
            } else {
                ApplyOutcome::Fatal(MigrationError::database(e.to_string()))
            }
        };

        if use_tx {
            let tx = client.transaction().await.map_err(&classify)?;
            if let Err(err) = tx.batch_execute(&migration.up_sql).await {
                let outcome = classify(err);
                let _ = tx.rollback().await;
                return Err(outcome);
            }
            let elapsed = i64::try_from(start.elapsed().as_millis()).unwrap_or(i64::MAX);
            if let Err(err) = tx
                .execute(&insert_sql, &[&version, &migration.name, &checksum, &elapsed])
                .await
            {
                let outcome = classify(err);
                let _ = tx.rollback().await;
                return Err(outcome);
            }
            tx.commit().await.map_err(classify)
        } else {
            client
                .batch_execute(&migration.up_sql)
                .await
                .map_err(&classify)?;
            let elapsed = i64::try_from(start.elapsed().as_millis()).unwrap_or(i64::MAX);
            client
                .execute(&insert_sql, &[&version, &migration.name, &checksum, &elapsed])
                .await
                .map(|_| ())
                .map_err(classify)
        }
    }

    /// Rolls back applied migrations down to `target_version` (exclusive).
    ///
    /// # Errors
    /// Returns an error if locking or querying applied migrations fails.
    #[cfg(feature = "tokio-postgres")]
    pub async fn rollback(
        &mut self,
        client: &mut Client,
        target_version: i64,
    ) -> Result<MigrationReport> {
        let lock_key = migration_lock_key(&self.config.table.table_name);
        let locked = acquire_advisory_lock(client, lock_key).await?;

        let res = self.rollback_locked(client, target_version).await;
        if locked {
            release_advisory_lock(client, lock_key).await?;
        }

        res
    }

    #[cfg(feature = "tokio-postgres")]
    async fn rollback_locked(
        &mut self,
        client: &mut Client,
        target_version: i64,
    ) -> Result<MigrationReport> {
        let mut report = MigrationReport::new();
        let applied = self.query_applied_map(client).await?;

        self.migrations
            .sort_by_key(|m| std::cmp::Reverse(m.version));

        for migration in &self.migrations {
            let version = migration.version;
            if version <= target_version {
                break;
            }
            if !applied.contains_key(&version) {
                continue;
            }
            let Some(ref down_sql) = migration.down_sql else {
                continue;
            };

            let start = Instant::now();
            let use_tx = self.config.transaction_per_migration && migration.requires_transaction();
            let delete_sql = format!(
                "DELETE FROM {} WHERE {} = $1",
                self.config.table.table_name, self.config.table.version_column
            );

            let exec_res: Result<()> = if use_tx {
                let tx = client
                    .transaction()
                    .await
                    .map_err(|e| MigrationError::database(e.to_string()))?;
                if let Err(err) = tx
                    .batch_execute(down_sql)
                    .await
                    .map_err(|e| MigrationError::database(e.to_string()))
                {
                    let _ = tx.rollback().await;
                    Err(err)
                } else if let Err(err) = tx
                    .execute(&delete_sql, &[&version])
                    .await
                    .map_err(|e| MigrationError::database(e.to_string()))
                {
                    let _ = tx.rollback().await;
                    Err(err)
                } else {
                    tx.commit()
                        .await
                        .map_err(|e| MigrationError::database(e.to_string()))
                }
            } else {
                client
                    .batch_execute(down_sql)
                    .await
                    .map_err(|e| MigrationError::database(e.to_string()))?;
                client
                    .execute(&delete_sql, &[&version])
                    .await
                    .map(|_| ())
                    .map_err(|e| MigrationError::database(e.to_string()))
            };

            let elapsed = i64::try_from(start.elapsed().as_millis()).unwrap_or(i64::MAX);
            match exec_res {
                Ok(()) => report.add_success(MigrationResult::success(
                    version,
                    migration.name.clone(),
                    elapsed,
                )),
                Err(e) => {
                    report.add_failure(MigrationResult::failure(
                        version,
                        migration.name.clone(),
                        e.to_string(),
                        elapsed,
                    ));
                    if self.config.stop_on_error {
                        report.complete();
                        return Ok(report);
                    }
                }
            }
        }

        report.complete();
        Ok(report)
    }

    /// Queries the status of all known migrations against `PostgreSQL`.
    ///
    /// # Errors
    /// Returns an error if querying applied migrations fails.
    #[cfg(feature = "tokio-postgres")]
    pub async fn status(&self, client: &Client) -> Result<Vec<MigrationStatus>> {
        let applied = self.query_applied_map(client).await?;
        let mut statuses = Vec::with_capacity(self.migrations.len());

        for migration in &self.migrations {
            if let Some(rec) = applied.get(&migration.version) {
                statuses.push(MigrationStatus {
                    version: migration.version,
                    name: migration.name.clone(),
                    applied: true,
                    applied_at: Some(rec.applied_at),
                    execution_time_ms: rec.execution_time_ms,
                });
            } else {
                statuses.push(MigrationStatus {
                    version: migration.version,
                    name: migration.name.clone(),
                    applied: false,
                    applied_at: None,
                    execution_time_ms: None,
                });
            }
        }

        statuses.sort_by_key(|s| s.version);
        Ok(statuses)
    }

    /// Runs migrations using a `deadpool-postgres` pool connection.
    ///
    /// # Errors
    /// Returns an error if acquiring a pooled connection or running migrations fails.
    #[cfg(feature = "deadpool-postgres")]
    pub async fn run_pool(&mut self, pool: &deadpool_postgres::Pool) -> Result<MigrationReport> {
        let mut obj = pool
            .get()
            .await
            .map_err(|e| MigrationError::database(format!("Connection pool error: {e}")))?;
        let client: &mut Client = &mut obj;
        self.run(client).await
    }

    /// Adopts previously applied records from `_sqlx_migrations` into `parsql_migrations`
    /// over a `tokio_postgres::Client`.
    #[cfg(feature = "tokio-postgres")]
    pub async fn adopt_sqlx(
        &self,
        client: &Client,
        dry_run: bool,
    ) -> Result<crate::engine::AdoptSqlxReport> {
        let has_sqlx: bool = client
            .query_one(
                "SELECT EXISTS(SELECT 1 FROM information_schema.tables WHERE table_schema = CURRENT_SCHEMA() AND table_name = '_sqlx_migrations')",
                &[],
            )
            .await
            .map_err(|e| MigrationError::database(e.to_string()))?
            .get(0);
        if !has_sqlx {
            return Ok(crate::engine::AdoptSqlxReport::default());
        }

        if !dry_run && self.config.auto_create_table {
            let create_sql = self.config.postgres_create_table_sql();
            self.exec_batch_with_retry(client, &create_sql).await?;
        }

        let applied = self.query_applied_map(client).await?;
        let local_by_ver: HashMap<i64, &SqlFileMigration> =
            self.migrations.iter().map(|m| (m.version, m)).collect();
        let rows = client
            .query(
                "SELECT version, execution_time FROM _sqlx_migrations WHERE success = TRUE ORDER BY version",
                &[],
            )
            .await
            .map_err(|e| MigrationError::database(e.to_string()))?;

        let insert_sql = format!(
            "INSERT INTO \"{}\" ({}, {}, {}, {}) VALUES ($1, $2, $3, $4) ON CONFLICT ({}) DO NOTHING",
            self.config.table.table_name,
            self.config.table.version_column,
            self.config.table.name_column,
            self.config.table.checksum_column,
            self.config.table.execution_time_column,
            self.config.table.version_column
        );
        let mut report = crate::engine::AdoptSqlxReport::default();
        for row in rows {
            let version: i64 = row.get(0);
            let elapsed_ms = row.get::<_, Option<i64>>(1).unwrap_or(0) / 1_000_000;
            if applied.contains_key(&version) {
                report.already_present.push(version);
            } else if let Some(mig) = local_by_ver.get(&version) {
                if !dry_run {
                    let checksum = mig.checksum();
                    client
                        .execute(&insert_sql, &[&version, &mig.name, &checksum, &elapsed_ms])
                        .await
                        .map_err(|e| MigrationError::database(e.to_string()))?;
                }
                report.adopted.push(version);
            } else {
                report.skipped_unmatched.push(version);
            }
        }
        Ok(report)
    }

    /// Adopts previously applied records from `_sqlx_migrations` into `parsql_migrations`
    /// using a `deadpool-postgres` pool connection.
    #[cfg(feature = "deadpool-postgres")]
    pub async fn adopt_sqlx_pool(
        &self,
        pool: &deadpool_postgres::Pool,
        dry_run: bool,
    ) -> Result<crate::engine::AdoptSqlxReport> {
        let obj = pool
            .get()
            .await
            .map_err(|e| MigrationError::database(format!("Connection pool error: {e}")))?;
        let client: &Client = &obj;
        self.adopt_sqlx(client, dry_run).await
    }

    /// Runs all configured `SQLite` migrations asynchronously on an owned `rusqlite::Connection`.
    #[cfg(feature = "sqlite-async")]
    pub async fn run_sqlite_connection(
        &mut self,
        mut conn: rusqlite::Connection,
    ) -> Result<(rusqlite::Connection, MigrationReport)> {
        let config = self.config.clone();
        let migrations = self.migrations.clone();
        tokio::task::spawn_blocking(move || {
            let mut runner = crate::runner_simple::MigrationRunner::with_config(config);
            for mig in migrations {
                runner.add_migration(Box::new(mig));
            }
            let report = {
                let mut mconn = crate::sqlite_simple::SqliteMigrationConnection::new(&mut conn);
                runner.run(&mut mconn)?
            };
            Ok((conn, report))
        })
        .await
        .map_err(|e| MigrationError::Custom(format!("Migration blocking task join error: {e}")))?
    }

    /// Runs all configured migrations against a shared [`parsql_sqlite::AsyncSqlitePool`].
    #[cfg(feature = "sqlite-pool")]
    pub async fn run_sqlite_pool(
        &mut self,
        pool: &parsql_sqlite::AsyncSqlitePool,
    ) -> Result<MigrationReport> {
        self.run_sqlite_pool_to(pool, None).await
    }

    /// Runs pending migrations up to `target_version` against an [`parsql_sqlite::AsyncSqlitePool`].
    #[cfg(feature = "sqlite-pool")]
    pub async fn run_sqlite_pool_to(
        &mut self,
        pool: &parsql_sqlite::AsyncSqlitePool,
        target_version: Option<i64>,
    ) -> Result<MigrationReport> {
        let config = self.config.clone();
        let migrations = self.migrations.clone();
        pool.interact(move |conn| {
            let mut runner = crate::runner_simple::MigrationRunner::with_config(config);
            for mig in migrations {
                runner.add_migration(Box::new(mig));
            }
            let mut mconn = crate::sqlite_simple::SqliteMigrationConnection::new(conn);
            runner
                .run_to(&mut mconn, target_version)
                .map_err(|e| parsql_core::error::ParsqlError::Database(e.to_string()))
        })
        .await
        .map_err(|e| MigrationError::database(e.to_string()))
    }

    /// Queries applied migration status against a shared [`parsql_sqlite::AsyncSqlitePool`].
    #[cfg(feature = "sqlite-pool")]
    pub async fn status_sqlite_pool(
        &self,
        pool: &parsql_sqlite::AsyncSqlitePool,
    ) -> Result<Vec<MigrationStatus>> {
        let config = self.config.clone();
        let migrations = self.migrations.clone();
        pool.interact(move |conn| {
            let mut runner = crate::runner_simple::MigrationRunner::with_config(config);
            for mig in migrations {
                runner.add_migration(Box::new(mig));
            }
            let mut mconn = crate::sqlite_simple::SqliteMigrationConnection::new(conn);
            runner
                .status(&mut mconn)
                .map_err(|e| parsql_core::error::ParsqlError::Database(e.to_string()))
        })
        .await
        .map_err(|e| MigrationError::database(e.to_string()))
    }

    /// Adopts applied rows from `_sqlx_migrations` into `parsql_migrations` via [`parsql_sqlite::AsyncSqlitePool`].
    #[cfg(feature = "sqlite-pool")]
    pub async fn adopt_sqlx_sqlite_pool(
        &self,
        pool: &parsql_sqlite::AsyncSqlitePool,
        dry_run: bool,
    ) -> Result<crate::engine::AdoptSqlxReport> {
        let config = self.config.clone();
        let migrations = self.migrations.clone();
        pool.interact(move |conn| {
            crate::engine::adopt_sqlx_sqlite_conn(conn, &config, &migrations, dry_run)
                .map_err(|e| parsql_core::error::ParsqlError::Database(e.to_string()))
        })
        .await
        .map_err(|e| MigrationError::database(e.to_string()))
    }

    #[cfg(feature = "tokio-postgres")]
    fn validate_migrations(&self) -> Result<()> {
        let mut versions = HashSet::new();
        for m in &self.migrations {
            if !versions.insert(m.version) {
                return Err(MigrationError::Custom(format!(
                    "Duplicate migration version: {}",
                    m.version
                )));
            }
            if m.version <= 0 {
                return Err(MigrationError::InvalidVersion(m.version));
            }
        }
        Ok(())
    }

    #[cfg(feature = "tokio-postgres")]
    async fn query_applied_map(&self, client: &Client) -> Result<HashMap<i64, MigrationRecord>> {
        let table_exists: bool = client
            .query_one(
                "SELECT EXISTS(SELECT 1 FROM information_schema.tables WHERE table_schema = CURRENT_SCHEMA() AND table_name = $1)",
                &[&self.config.table.table_name],
            )
            .await
            .map_err(|e| MigrationError::database(e.to_string()))?
            .get(0);

        if !table_exists {
            return Ok(HashMap::new());
        }

        let sql = format!(
            "SELECT version, name, applied_at, checksum, execution_time_ms \
             FROM \"{}\" \
             ORDER BY version",
            self.config.table.table_name
        );
        let rows = client
            .query(&sql, &[])
            .await
            .map_err(|e| MigrationError::database(e.to_string()))?;

        let mut map = HashMap::with_capacity(rows.len());
        for row in rows {
            let applied_at: std::time::SystemTime = row.get(2);
            let applied_at = DateTime::<Utc>::from(applied_at);
            let version: i64 = row.get(0);
            map.insert(
                version,
                MigrationRecord {
                    version,
                    name: row.get(1),
                    applied_at,
                    checksum: row.get(3),
                    execution_time_ms: row.get(4),
                },
            );
        }

        Ok(map)
    }
}

impl Default for AsyncMigrationRunner {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "tokio-postgres")]
fn check_gap(
    version: i64,
    migrations: &[SqlFileMigration],
    applied: &HashMap<i64, MigrationRecord>,
) -> Result<()> {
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
    for m in migrations {
        if m.version > max_applied && m.version < version && !applied.contains_key(&m.version) {
            return Err(MigrationError::MigrationGap(m.version));
        }
    }
    Ok(())
}

#[cfg(feature = "tokio-postgres")]
enum ApplyOutcome {
    Retryable(MigrationError),
    DuplicateVersion(MigrationError),
    Fatal(MigrationError),
}

#[cfg(feature = "tokio-postgres")]
async fn acquire_advisory_lock(client: &Client, lock_key: i64) -> Result<bool> {
    let sql = crate::runner_simple::format_advisory_lock_sql(lock_key);
    match client.query_one(&sql, &[]).await {
        Ok(_) => Ok(true),
        Err(e) if is_advisory_lock_unsupported(&e) => Ok(false),
        Err(e) => Err(MigrationError::LockError(e.to_string())),
    }
}

#[cfg(feature = "tokio-postgres")]
async fn release_advisory_lock(client: &Client, lock_key: i64) -> Result<()> {
    let sql = crate::runner_simple::format_advisory_unlock_sql(lock_key);
    match client.query_one(&sql, &[]).await {
        Ok(_) => Ok(()),
        Err(e) if is_advisory_lock_unsupported(&e) => Ok(()),
        Err(e) => Err(MigrationError::LockError(e.to_string())),
    }
}

#[cfg(feature = "tokio-postgres")]
fn retry_backoff(base: std::time::Duration, attempt: u32) -> std::time::Duration {
    let shift = attempt.min(6);
    base.saturating_mul(1u32 << shift)
}

#[cfg(feature = "tokio-postgres")]
fn is_advisory_lock_unsupported_code(code: &str) -> bool {
    matches!(code, "0A000" | "42883")
}

#[cfg(feature = "tokio-postgres")]
fn is_advisory_lock_unsupported(err: &tokio_postgres::Error) -> bool {
    err.as_db_error()
        .is_some_and(|db| is_advisory_lock_unsupported_code(db.code().code()))
}

#[cfg(feature = "tokio-postgres")]
fn is_transient_pg_code(code: &str, constraint: Option<&str>, message: &str) -> bool {
    if matches!(code, "40001" | "40P01" | "55P03") {
        return true;
    }
    code == "23505"
        && (constraint.is_some_and(|c| {
            c.contains("pg_type_typname_nsp_index") || c.contains("pg_class_relname_nsp_index")
        }) || message.contains("pg_type_typname_nsp_index")
            || message.contains("pg_class_relname_nsp_index"))
}

#[cfg(feature = "tokio-postgres")]
fn is_transient_pg_error(err: &tokio_postgres::Error) -> bool {
    err.as_db_error()
        .is_some_and(|db| is_transient_pg_code(db.code().code(), db.constraint(), db.message()))
}

#[cfg(feature = "tokio-postgres")]
fn is_duplicate_migration_version_code(
    code: &str,
    constraint: Option<&str>,
    message: &str,
    table_name: &str,
) -> bool {
    code == "23505"
        && !is_transient_pg_code(code, constraint, message)
        && (constraint.is_some_and(|c| c.contains(table_name) || c.contains("pkey"))
            || message.contains(table_name)
            || message.contains("duplicate key"))
}

#[cfg(feature = "tokio-postgres")]
fn is_duplicate_migration_version_error(err: &tokio_postgres::Error, table_name: &str) -> bool {
    err.as_db_error().is_some_and(|db| {
        is_duplicate_migration_version_code(
            db.code().code(),
            db.constraint(),
            db.message(),
            table_name,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "tokio-postgres")]
    #[test]
    fn test_pg_error_classification_and_bare_advisory_lock_sql() {
        assert_eq!(
            crate::runner_simple::format_advisory_lock_sql(7_243_119_845_002_311),
            "SELECT pg_advisory_lock(7243119845002311)"
        );
        assert_eq!(
            crate::runner_simple::format_advisory_unlock_sql(7_243_119_845_002_311),
            "SELECT pg_advisory_unlock(7243119845002311)"
        );

        assert!(is_advisory_lock_unsupported_code("0A000"));
        assert!(is_advisory_lock_unsupported_code("42883"));
        assert!(!is_advisory_lock_unsupported_code("42P01"));

        assert!(is_transient_pg_code("40001", None, "serialization"));
        assert!(is_transient_pg_code("40P01", None, "deadlock"));
        assert!(is_transient_pg_code("55P03", None, "lock_not_available"));
        assert!(is_transient_pg_code(
            "23505",
            Some("pg_type_typname_nsp_index"),
            "duplicate key value violates unique constraint"
        ));
        assert!(is_transient_pg_code(
            "23505",
            None,
            "duplicate key value violates unique constraint \"pg_class_relname_nsp_index\""
        ));
        assert!(!is_transient_pg_code(
            "23505",
            Some("parsql_migrations_pkey"),
            "duplicate key"
        ));

        assert!(is_duplicate_migration_version_code(
            "23505",
            Some("parsql_migrations_pkey"),
            "duplicate key",
            "parsql_migrations"
        ));
        assert!(!is_duplicate_migration_version_code(
            "23505",
            Some("pg_type_typname_nsp_index"),
            "catalog race",
            "parsql_migrations"
        ));
    }

    #[cfg(feature = "sqlite-pool")]
    #[tokio::test]
    async fn test_async_sqlite_pool_migrations() {
        let pool = parsql_sqlite::AsyncSqlitePool::open_in_memory()
            .await
            .unwrap();
        let mut runner = AsyncMigrationRunner::new();
        runner.add_sql(
            1,
            "create_items",
            "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);",
        );
        let rep1 = runner.run_sqlite_pool(&pool).await.unwrap();
        assert_eq!(rep1.successful_count(), 1);

        runner.add_sql(2, "add_tag", "ALTER TABLE items ADD COLUMN tag TEXT;");
        let rep2 = runner.run_sqlite_pool(&pool).await.unwrap();
        assert_eq!(rep2.skipped.len(), 1);
        assert_eq!(rep2.successful_count(), 1);

        let statuses = runner.status_sqlite_pool(&pool).await.unwrap();
        assert_eq!(statuses.len(), 2);
        assert!(statuses.iter().all(|s| s.applied));
    }

    #[cfg(feature = "tokio-postgres")]
    #[test]
    fn test_check_gap_tracks_sequentially_applied_versions() {
        let migrations = vec![
            SqlFileMigration::embedded(1, "init", "SELECT 1;"),
            SqlFileMigration::embedded(2, "second", "SELECT 2;"),
            SqlFileMigration::embedded(3, "third", "SELECT 3;"),
        ];
        let mut applied = HashMap::new();
        applied.insert(
            1,
            MigrationRecord {
                version: 1,
                name: "init".to_string(),
                applied_at: Utc::now(),
                checksum: None,
                execution_time_ms: Some(1),
            },
        );

        // v2 follows existing v1 directly: allowed.
        assert!(check_gap(2, &migrations, &applied).is_ok());

        // Without inserting v2, v3 triggers a real gap on v2.
        assert!(matches!(
            check_gap(3, &migrations, &applied),
            Err(MigrationError::MigrationGap(2))
        ));

        // Once v2 is inserted into applied in the same run loop, v3 proceeds cleanly.
        applied.insert(
            2,
            MigrationRecord {
                version: 2,
                name: "second".to_string(),
                applied_at: Utc::now(),
                checksum: None,
                execution_time_ms: Some(1),
            },
        );
        assert!(check_gap(3, &migrations, &applied).is_ok());
    }
}
