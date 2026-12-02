//! Unified [`MigrationEngine`] facade shared by CLI, TUI v2, and MCP tools.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::config::MigrationConfig;
use crate::error::{MigrationError, Result};
use crate::introspect::DatabaseSchema;
use crate::linter::{lint_migration, LintDialect, LintReport};
use crate::loader::{
    create_rust_migration, create_sql_migration, load_migrations_from_dir, CreatedMigrationFiles,
    MigrationFormat, SqlFileMigration,
};
use crate::runner_simple::MigrationRunner;
#[cfg(any(feature = "sqlite", feature = "postgres"))]
use crate::traits_simple::MigrationConnection;
use crate::traits_simple::{Migration, MigrationRecord};
use crate::types::MigrationReport;

/// Backend database type inferred from a connection URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DatabaseKind {
    /// `PostgreSQL` (`postgresql://` / `postgres://`).
    Postgres,
    /// `SQLite` (`sqlite:` / `.db` / `.sqlite`).
    Sqlite,
}

fn has_sqlite_extension(url: &str) -> bool {
    std::path::Path::new(url).extension().is_some_and(|ext| {
        ext.eq_ignore_ascii_case("db")
            || ext.eq_ignore_ascii_case("sqlite")
            || ext.eq_ignore_ascii_case("sqlite3")
    })
}

impl DatabaseKind {
    /// Parses a connection URL into a [`DatabaseKind`].
    ///
    /// # Errors
    /// Returns an error if the URL scheme is unsupported.
    pub fn from_url(url: &str) -> Result<Self> {
        if url.starts_with("postgresql://")
            || url.starts_with("postgres://")
            || url.starts_with("scramdb://")
        {
            Ok(Self::Postgres)
        } else if url.starts_with("sqlite:")
            || has_sqlite_extension(url)
        {
            Ok(Self::Sqlite)
        } else {
            Err(MigrationError::Custom(format!(
                "Unsupported database URL format '{url}'. Expected postgresql:// or sqlite:"
            )))
        }
    }

    /// Converts the backend into the matching [`LintDialect`].
    #[must_use]
    pub const fn as_lint_dialect(self) -> LintDialect {
        match self {
            Self::Postgres => LintDialect::Postgres,
            Self::Sqlite => LintDialect::Sqlite,
        }
    }
}

/// Detailed status for a migration including file content, format, checksum state, and lint report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetailedMigrationStatus {
    /// Migration version.
    pub version: i64,
    /// Migration name.
    pub name: String,
    /// Migration directory format (`parsql`, `sqlx`, `diesel`).
    pub format: MigrationFormat,
    /// Whether the migration has been applied to the database.
    pub applied: bool,
    /// Timestamp when the migration was applied.
    pub applied_at: Option<DateTime<Utc>>,
    /// Execution time in milliseconds.
    pub execution_time_ms: Option<i64>,
    /// Current SHA-256 checksum calculated from the file on disk.
    pub local_checksum: String,
    /// Stored checksum in the database migrations table, if applied.
    pub stored_checksum: Option<String>,
    /// `Some(true)` if checksums match, `Some(false)` on mismatch, `None` if not applied or no stored checksum.
    pub checksum_matches: Option<bool>,
    /// Contents of the `up` SQL file.
    pub up_sql: String,
    /// Contents of the `down` SQL file, if available.
    pub down_sql: Option<String>,
    /// DDL lint report for this migration.
    pub lint: LintReport,
}

/// Planned item returned on dry-run execution.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlannedMigration {
    /// Migration version.
    pub version: i64,
    /// Migration name.
    pub name: String,
}

/// Outcome returned by [`MigrationEngine::run`] and [`MigrationEngine::rollback`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineRunOutcome {
    /// Whether this execution was a dry run.
    pub dry_run: bool,
    /// Migrations that would be executed during a dry run.
    pub planned: Vec<PlannedMigration>,
    /// Execution report when `dry_run` is `false`.
    pub report: Option<MigrationReport>,
}

/// Gap detected between consecutive migration versions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GapInfo {
    /// Preceding version.
    pub previous_version: i64,
    /// Next version.
    pub next_version: i64,
}

/// Validation summary produced by [`MigrationEngine::validate`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationSummary {
    /// Total migration files found on disk.
    pub total_migrations: usize,
    /// Non-sequential version gaps when `check_gaps` is enabled.
    pub gaps: Vec<GapInfo>,
    /// Checksum mismatches against a live database when `verify_checksums` and `database_url` are provided.
    pub checksum_mismatches: Vec<i64>,
    /// Combined DDL lint report across all migrations.
    pub lint_report: LintReport,
}

/// Summary of adopting applied rows from `_sqlx_migrations` into `parsql_migrations`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AdoptSqlxReport {
    /// Migration versions newly recorded in `parsql_migrations`.
    pub adopted: Vec<i64>,
    /// Migration versions already present in `parsql_migrations`.
    pub already_present: Vec<i64>,
    /// Versions present in `_sqlx_migrations` with no matching local migration file.
    pub skipped_unmatched: Vec<i64>,
}

/// Unified migration engine consolidating file loading, linting, execution, rollback, status, and introspection.
#[derive(Debug, Clone)]
pub struct MigrationEngine {
    migrations_dir: PathBuf,
    config: MigrationConfig,
}

impl MigrationEngine {
    /// Creates a new [`MigrationEngine`] operating on `migrations_dir` with `config`.
    #[must_use]
    pub fn new(migrations_dir: impl Into<PathBuf>, config: MigrationConfig) -> Self {
        Self {
            migrations_dir: migrations_dir.into(),
            config,
        }
    }

    /// Returns the configured migrations directory.
    #[must_use]
    pub fn migrations_dir(&self) -> &Path {
        &self.migrations_dir
    }

    /// Returns the underlying [`MigrationConfig`].
    #[must_use]
    pub fn config(&self) -> &MigrationConfig {
        &self.config
    }

    /// Loads all SQL migrations from disk in ascending version order.
    ///
    /// # Errors
    /// Returns an error if reading files fails or duplicate versions exist.
    pub fn load_migrations(&self) -> Result<Vec<SqlFileMigration>> {
        load_migrations_from_dir(&self.migrations_dir)
    }

    /// Creates a new paired `.up.sql` / `.down.sql` migration file on disk.
    ///
    /// # Errors
    /// Returns an error if the directory or files cannot be created.
    pub fn create_sql_migration(&self, name: &str) -> Result<CreatedMigrationFiles> {
        create_sql_migration(&self.migrations_dir, name)
    }

    /// Creates a new Rust migration file on disk.
    ///
    /// # Errors
    /// Returns an error if the directory or file cannot be created.
    pub fn create_rust_migration(&self, name: &str) -> Result<CreatedMigrationFiles> {
        create_rust_migration(&self.migrations_dir, name)
    }

    /// Lints all SQL migrations in the migrations directory.
    ///
    /// # Errors
    /// Returns an error if migrations cannot be loaded.
    pub fn lint_all(&self, dialect: LintDialect) -> Result<Vec<(SqlFileMigration, LintReport)>> {
        self.lint_since(dialect, None)
    }

    /// Lints SQL migrations with `version >= since_version` (or all migrations when `None`).
    ///
    /// # Errors
    /// Returns an error if migrations cannot be loaded.
    pub fn lint_since(
        &self,
        dialect: LintDialect,
        since_version: Option<i64>,
    ) -> Result<Vec<(SqlFileMigration, LintReport)>> {
        let migrations = self.load_migrations()?;
        Ok(migrations
            .into_iter()
            .filter(|m| since_version.is_none_or(|min| m.version >= min))
            .map(|m| {
                let rep = lint_migration(&m, dialect);
                (m, rep)
            })
            .collect())
    }

    /// Lints a single migration by version.
    ///
    /// # Errors
    /// Returns an error if migrations cannot be loaded or the version does not exist.
    pub fn lint_version(&self, version: i64, dialect: LintDialect) -> Result<LintReport> {
        let migrations = self.load_migrations()?;
        let mig = migrations
            .into_iter()
            .find(|m| m.version == version)
            .ok_or(MigrationError::NotFound(version))?;
        Ok(lint_migration(&mig, dialect))
    }

    /// Computes detailed status for all migrations against `database_url`.
    ///
    /// If `database_url` points to a `SQLite` file that does not exist yet, all migrations
    /// are reported as pending without creating an empty database file.
    ///
    /// # Errors
    /// Returns an error if loading files fails or querying an existing database fails.
    pub fn status(&self, database_url: &str) -> Result<Vec<DetailedMigrationStatus>> {
        let kind = DatabaseKind::from_url(database_url)?;
        let dialect = kind.as_lint_dialect();
        let migrations = self.load_migrations()?;
        let applied_map = self.fetch_applied_map_if_available(database_url, kind)?;

        let statuses = migrations
            .into_iter()
            .map(|m| {
                let local_checksum = m.checksum();
                let lint = lint_migration(&m, dialect);
                if let Some(rec) = applied_map.get(&m.version) {
                    let checksum_matches = rec
                        .checksum
                        .as_ref()
                        .map(|stored| stored == &local_checksum);
                    DetailedMigrationStatus {
                        version: m.version,
                        name: m.name,
                        format: m.format,
                        applied: true,
                        applied_at: Some(rec.applied_at),
                        execution_time_ms: rec.execution_time_ms,
                        local_checksum,
                        stored_checksum: rec.checksum.clone(),
                        checksum_matches,
                        up_sql: m.up_sql,
                        down_sql: m.down_sql,
                        lint,
                    }
                } else {
                    DetailedMigrationStatus {
                        version: m.version,
                        name: m.name,
                        format: m.format,
                        applied: false,
                        applied_at: None,
                        execution_time_ms: None,
                        local_checksum,
                        stored_checksum: None,
                        checksum_matches: None,
                        up_sql: m.up_sql,
                        down_sql: m.down_sql,
                        lint,
                    }
                }
            })
            .collect();

        Ok(statuses)
    }

    /// Runs pending migrations (or plans them when `dry_run` is `true`).
    ///
    /// # Errors
    /// Returns an error if loading migrations, connecting, locking, checksums, or execution fail.
    pub fn run(
        &self,
        database_url: &str,
        target_version: Option<i64>,
        dry_run: bool,
    ) -> Result<EngineRunOutcome> {
        let kind = DatabaseKind::from_url(database_url)?;
        let migrations = self.load_migrations()?;

        if dry_run {
            let applied = self.fetch_applied_map_if_available(database_url, kind)?;
            let planned = migrations
                .into_iter()
                .filter(|m| !applied.contains_key(&m.version))
                .filter(|m| target_version.is_none_or(|t| m.version <= t))
                .map(|m| PlannedMigration {
                    version: m.version,
                    name: m.name,
                })
                .collect();
            return Ok(EngineRunOutcome {
                dry_run: true,
                planned,
                report: None,
            });
        }

        let mut runner = MigrationRunner::with_config(self.config.clone());
        for m in migrations {
            runner.add_migration(Box::new(m));
        }

        #[cfg_attr(
            not(any(feature = "sqlite", feature = "postgres")),
            allow(unused_variables)
        )]
        let report = match kind {
            DatabaseKind::Sqlite => {
                #[cfg(feature = "sqlite")]
                {
                    let db_path = strip_sqlite_prefix(database_url);
                    let mut conn = rusqlite::Connection::open(db_path)
                        .map_err(|e| MigrationError::database(e.to_string()))?;
                    let mut mconn =
                        crate::sqlite_simple::SqliteMigrationConnection::new(&mut conn);
                    runner.run_to(&mut mconn, target_version)?
                }
                #[cfg(not(feature = "sqlite"))]
                {
                    return Err(MigrationError::Custom(
                        "SQLite support not compiled in; enable 'sqlite' feature".to_string(),
                    ));
                }
            }
            DatabaseKind::Postgres => {
                #[cfg(feature = "postgres")]
                {
                    let mut client = crate::tls::connect_postgres_sync(database_url)?;
                    let mut mconn =
                        crate::postgres_simple::PostgresMigrationConnection::new(&mut client);
                    runner.run_to(&mut mconn, target_version)?
                }
                #[cfg(not(feature = "postgres"))]
                {
                    return Err(MigrationError::Custom(
                        "PostgreSQL support not compiled in; enable 'postgres' feature"
                            .to_string(),
                    ));
                }
            }
        };

        #[cfg_attr(not(any(feature = "sqlite", feature = "postgres")), allow(unreachable_code))]
        Ok(EngineRunOutcome {
            dry_run: false,
            planned: Vec::new(),
            report: Some(report),
        })
    }

    /// Rolls back migrations down to `target_version` (exclusive).
    ///
    /// # Errors
    /// Returns an error if loading migrations, connecting, locking, or rollback fails.
    pub fn rollback(
        &self,
        database_url: &str,
        target_version: i64,
        dry_run: bool,
    ) -> Result<EngineRunOutcome> {
        let kind = DatabaseKind::from_url(database_url)?;
        let mut migrations = self.load_migrations()?;

        if dry_run {
            let applied = self.fetch_applied_map_if_available(database_url, kind)?;
            migrations.sort_by_key(|m| std::cmp::Reverse(m.version));
            let planned = migrations
                .into_iter()
                .filter(|m| m.version > target_version)
                .filter(|m| applied.contains_key(&m.version))
                .map(|m| PlannedMigration {
                    version: m.version,
                    name: m.name,
                })
                .collect();
            return Ok(EngineRunOutcome {
                dry_run: true,
                planned,
                report: None,
            });
        }

        let mut runner = MigrationRunner::with_config(self.config.clone());
        for m in migrations {
            runner.add_migration(Box::new(m));
        }

        #[cfg_attr(
            not(any(feature = "sqlite", feature = "postgres")),
            allow(unused_variables)
        )]
        let report = match kind {
            DatabaseKind::Sqlite => {
                #[cfg(feature = "sqlite")]
                {
                    let db_path = strip_sqlite_prefix(database_url);
                    let mut conn = rusqlite::Connection::open(db_path)
                        .map_err(|e| MigrationError::database(e.to_string()))?;
                    let mut mconn =
                        crate::sqlite_simple::SqliteMigrationConnection::new(&mut conn);
                    runner.rollback(&mut mconn, target_version)?
                }
                #[cfg(not(feature = "sqlite"))]
                {
                    return Err(MigrationError::Custom(
                        "SQLite support not compiled in; enable 'sqlite' feature".to_string(),
                    ));
                }
            }
            DatabaseKind::Postgres => {
                #[cfg(feature = "postgres")]
                {
                    let mut client = crate::tls::connect_postgres_sync(database_url)?;
                    let mut mconn =
                        crate::postgres_simple::PostgresMigrationConnection::new(&mut client);
                    runner.rollback(&mut mconn, target_version)?
                }
                #[cfg(not(feature = "postgres"))]
                {
                    return Err(MigrationError::Custom(
                        "PostgreSQL support not compiled in; enable 'postgres' feature"
                            .to_string(),
                    ));
                }
            }
        };

        #[cfg_attr(not(any(feature = "sqlite", feature = "postgres")), allow(unreachable_code))]
        Ok(EngineRunOutcome {
            dry_run: false,
            planned: Vec::new(),
            report: Some(report),
        })
    }

    /// Validates migration files on disk (gaps, DDL lint, and optional DB checksum comparison).
    ///
    /// # Errors
    /// Returns an error if loading files or querying an optional database fails.
    pub fn validate(
        &self,
        database_url: Option<&str>,
        check_gaps: bool,
        verify_checksums: bool,
    ) -> Result<ValidationSummary> {
        let migrations = self.load_migrations()?;
        let kind = database_url.and_then(|u| DatabaseKind::from_url(u).ok());
        let dialect = kind.map_or(LintDialect::Generic, DatabaseKind::as_lint_dialect);

        let mut gaps = Vec::new();
        if check_gaps && migrations.len() > 1 {
            for pair in migrations.windows(2) {
                if pair[1].version - pair[0].version > 1 {
                    gaps.push(GapInfo {
                        previous_version: pair[0].version,
                        next_version: pair[1].version,
                    });
                }
            }
        }

        let mut lint_report = LintReport::new();
        for m in &migrations {
            lint_report.extend(lint_migration(m, dialect));
        }

        let mut checksum_mismatches = Vec::new();
        if verify_checksums && let (Some(url), Some(k)) = (database_url, kind) {
            let applied = self.fetch_applied_map_if_available(url, k)?;
            for m in &migrations {
                if let Some(rec) = applied.get(&m.version)
                    && let Some(ref stored) = rec.checksum
                    && stored != &m.checksum()
                {
                    checksum_mismatches.push(m.version);
                }
            }
        }

        Ok(ValidationSummary {
            total_migrations: migrations.len(),
            gaps,
            checksum_mismatches,
            lint_report,
        })
    }

    /// Adopts previously applied records from `_sqlx_migrations` into `parsql_migrations`
    /// using checksums computed from local migration files.
    ///
    /// Returns without modifying data when `dry_run` is `true` or when `_sqlx_migrations` does not exist.
    ///
    /// # Errors
    /// Returns an error if loading local files, connecting, or querying/inserting records fails.
    pub fn adopt_sqlx(&self, database_url: &str, dry_run: bool) -> Result<AdoptSqlxReport> {
        let migrations = self.load_migrations()?;
        match DatabaseKind::from_url(database_url)? {
            DatabaseKind::Sqlite => {
                #[cfg(feature = "sqlite")]
                {
                    let db_path = strip_sqlite_prefix(database_url);
                    if db_path == ":memory:" || !Path::new(db_path).exists() {
                        return Ok(AdoptSqlxReport::default());
                    }
                    let conn = rusqlite::Connection::open(db_path)
                        .map_err(|e| MigrationError::database(e.to_string()))?;
                    adopt_sqlx_sqlite_conn(&conn, &self.config, &migrations, dry_run)
                }
                #[cfg(not(feature = "sqlite"))]
                {
                    let _ = dry_run;
                    let _ = migrations;
                    Err(MigrationError::Custom(
                        "SQLite support not compiled in; enable 'sqlite' feature".to_string(),
                    ))
                }
            }
            DatabaseKind::Postgres => {
                #[cfg(feature = "postgres")]
                {
                    let mut client = crate::tls::connect_postgres_sync(database_url)?;
                    adopt_sqlx_postgres_client(&mut client, &self.config, &migrations, dry_run)
                }
                #[cfg(not(feature = "postgres"))]
                {
                    let _ = dry_run;
                    let _ = migrations;
                    Err(MigrationError::Custom(
                        "PostgreSQL support not compiled in; enable 'postgres' feature"
                            .to_string(),
                    ))
                }
            }
        }
    }

    /// Introspects the live schema of the target database.
    ///
    /// # Errors
    /// Returns an error if connecting or querying database catalogs fails.
    pub fn introspect(&self, database_url: &str) -> Result<DatabaseSchema> {
        match DatabaseKind::from_url(database_url)? {
            DatabaseKind::Sqlite => {
                #[cfg(feature = "sqlite")]
                {
                    let db_path = strip_sqlite_prefix(database_url);
                    let conn = rusqlite::Connection::open(db_path)
                        .map_err(|e| MigrationError::database(e.to_string()))?;
                    crate::introspect::introspect_sqlite(&conn)
                }
                #[cfg(not(feature = "sqlite"))]
                {
                    Err(MigrationError::Custom(
                        "SQLite support not compiled in; enable 'sqlite' feature".to_string(),
                    ))
                }
            }
            DatabaseKind::Postgres => {
                #[cfg(feature = "postgres")]
                {
                    let mut client = crate::tls::connect_postgres_sync(database_url)?;
                    crate::introspect::introspect_postgres(&mut client, None)
                }
                #[cfg(not(feature = "postgres"))]
                {
                    Err(MigrationError::Custom(
                        "PostgreSQL support not compiled in; enable 'postgres' feature"
                            .to_string(),
                    ))
                }
            }
        }
    }

    /// Tests database connectivity and returns a masked summary or backend version string.
    ///
    /// # Errors
    /// Returns an error if the URL is invalid or the database connection fails.
    pub fn test_connection(database_url: &str) -> Result<String> {
        match DatabaseKind::from_url(database_url)? {
            DatabaseKind::Sqlite => {
                #[cfg(feature = "sqlite")]
                {
                    let db_path = strip_sqlite_prefix(database_url);
                    if db_path != ":memory:"
                        && let Some(parent) = Path::new(db_path).parent()
                        && !parent.as_os_str().is_empty()
                        && !parent.exists()
                    {
                        return Err(MigrationError::Custom(format!(
                            "Parent directory does not exist: {}",
                            parent.display()
                        )));
                    }
                    let conn = rusqlite::Connection::open(db_path)
                        .map_err(|e| MigrationError::database(e.to_string()))?;
                    let version: String = conn
                        .query_row("SELECT sqlite_version()", [], |r| r.get(0))
                        .map_err(|e| MigrationError::database(e.to_string()))?;
                    Ok(format!("SQLite {version}"))
                }
                #[cfg(not(feature = "sqlite"))]
                {
                    Err(MigrationError::Custom(
                        "SQLite support not compiled in; enable 'sqlite' feature".to_string(),
                    ))
                }
            }
            DatabaseKind::Postgres => {
                #[cfg(feature = "postgres")]
                {
                    let mut client = crate::tls::connect_postgres_sync(database_url)?;
                    let ver: String = client
                        .query_one("SELECT version()", &[])
                        .map_err(|e| MigrationError::database(e.to_string()))?
                        .get(0);
                    Ok(ver)
                }
                #[cfg(not(feature = "postgres"))]
                {
                    Err(MigrationError::Custom(
                        "PostgreSQL support not compiled in; enable 'postgres' feature"
                            .to_string(),
                    ))
                }
            }
        }
    }

    fn fetch_applied_map_if_available(
        &self,
        database_url: &str,
        kind: DatabaseKind,
    ) -> Result<HashMap<i64, MigrationRecord>> {
        match kind {
            DatabaseKind::Sqlite => {
                #[cfg(feature = "sqlite")]
                {
                    let db_path = strip_sqlite_prefix(database_url);
                    if db_path == ":memory:" || !Path::new(db_path).exists() {
                        return Ok(HashMap::new());
                    }
                    let mut conn = rusqlite::Connection::open(db_path)
                        .map_err(|e| MigrationError::database(e.to_string()))?;
                    let mut mconn =
                        crate::sqlite_simple::SqliteMigrationConnection::new(&mut conn);
                    let records = mconn.query_migrations(&self.config.table.table_name)?;
                    Ok(records.into_iter().map(|r| (r.version, r)).collect())
                }
                #[cfg(not(feature = "sqlite"))]
                {
                    let _ = database_url;
                    Err(MigrationError::Custom(
                        "SQLite support not compiled in".to_string(),
                    ))
                }
            }
            DatabaseKind::Postgres => {
                #[cfg(feature = "postgres")]
                {
                    let mut client = crate::tls::connect_postgres_sync(database_url)?;
                    let mut mconn =
                        crate::postgres_simple::PostgresMigrationConnection::new(&mut client);
                    let records = mconn.query_migrations(&self.config.table.table_name)?;
                    Ok(records.into_iter().map(|r| (r.version, r)).collect())
                }
                #[cfg(not(feature = "postgres"))]
                {
                    let _ = database_url;
                    Err(MigrationError::Custom(
                        "PostgreSQL support not compiled in".to_string(),
                    ))
                }
            }
        }
    }
}

#[cfg(feature = "sqlite")]
fn strip_sqlite_prefix(url: &str) -> &str {
    url.strip_prefix("sqlite://")
        .or_else(|| url.strip_prefix("sqlite:"))
        .unwrap_or(url)
}

#[cfg(feature = "sqlite")]
pub(crate) fn adopt_sqlx_sqlite_conn(
    conn: &rusqlite::Connection,
    config: &MigrationConfig,
    migrations: &[SqlFileMigration],
    dry_run: bool,
) -> Result<AdoptSqlxReport> {
    use std::collections::HashSet;

    let has_sqlx: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='_sqlx_migrations')",
            [],
            |row| row.get(0),
        )
        .map_err(|e| MigrationError::database(e.to_string()))?;
    if !has_sqlx {
        return Ok(AdoptSqlxReport::default());
    }

    if !dry_run && config.auto_create_table {
        conn.execute_batch(&config.sqlite_create_table_sql())
            .map_err(|e| MigrationError::database(e.to_string()))?;
    }

    let table_name = &config.table.table_name;
    let has_parsql: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            [table_name],
            |row| row.get(0),
        )
        .map_err(|e| MigrationError::database(e.to_string()))?;
    let mut existing = HashSet::new();
    if has_parsql {
        let q = format!(
            "SELECT {} FROM \"{}\"",
            config.table.version_column, table_name
        );
        let mut stmt = conn
            .prepare(&q)
            .map_err(|e| MigrationError::database(e.to_string()))?;
        let vers = stmt
            .query_map([], |row| row.get::<_, i64>(0))
            .map_err(|e| MigrationError::database(e.to_string()))?;
        for v in vers {
            existing.insert(v.map_err(|e| MigrationError::database(e.to_string()))?);
        }
    }

    let local_by_ver: HashMap<i64, &SqlFileMigration> =
        migrations.iter().map(|m| (m.version, m)).collect();
    let mut stmt = conn
        .prepare("SELECT version, execution_time FROM _sqlx_migrations WHERE success = 1 ORDER BY version")
        .map_err(|e| MigrationError::database(e.to_string()))?;
    let rows = stmt
        .query_map([], |row| {
            let ver: i64 = row.get(0)?;
            let elapsed_ns: i64 = row.get::<_, Option<i64>>(1)?.unwrap_or(0);
            Ok((ver, elapsed_ns / 1_000_000))
        })
        .map_err(|e| MigrationError::database(e.to_string()))?;

    let insert_sql = format!(
        "INSERT OR IGNORE INTO \"{}\" ({}, {}, {}, {}) VALUES (?1, ?2, ?3, ?4)",
        table_name,
        config.table.version_column,
        config.table.name_column,
        config.table.checksum_column,
        config.table.execution_time_column
    );
    let mut report = AdoptSqlxReport::default();
    for item in rows {
        let (version, elapsed_ms) = item.map_err(|e| MigrationError::database(e.to_string()))?;
        if existing.contains(&version) {
            report.already_present.push(version);
        } else if let Some(mig) = local_by_ver.get(&version) {
            if !dry_run {
                let checksum = mig.checksum();
                conn.execute(
                    &insert_sql,
                    rusqlite::params![version, mig.name, checksum, elapsed_ms],
                )
                .map_err(|e| MigrationError::database(e.to_string()))?;
            }
            report.adopted.push(version);
        } else {
            report.skipped_unmatched.push(version);
        }
    }
    Ok(report)
}

#[cfg(feature = "postgres")]
fn adopt_sqlx_postgres_client(
    client: &mut postgres::Client,
    config: &MigrationConfig,
    migrations: &[SqlFileMigration],
    dry_run: bool,
) -> Result<AdoptSqlxReport> {
    use std::collections::HashSet;

    let has_sqlx: bool = client
        .query_one(
            "SELECT EXISTS(SELECT 1 FROM information_schema.tables WHERE table_schema = CURRENT_SCHEMA() AND table_name = '_sqlx_migrations')",
            &[],
        )
        .map_err(|e| MigrationError::database(e.to_string()))?
        .get(0);
    if !has_sqlx {
        return Ok(AdoptSqlxReport::default());
    }

    if !dry_run && config.auto_create_table {
        client
            .batch_execute(&config.postgres_create_table_sql())
            .map_err(|e| MigrationError::database(e.to_string()))?;
    }

    let table_name = &config.table.table_name;
    let has_parsql: bool = client
        .query_one(
            "SELECT EXISTS(SELECT 1 FROM information_schema.tables WHERE table_schema = CURRENT_SCHEMA() AND table_name = $1)",
            &[table_name],
        )
        .map_err(|e| MigrationError::database(e.to_string()))?
        .get(0);
    let mut existing = HashSet::new();
    if has_parsql {
        let q = format!("SELECT {} FROM \"{}\"", config.table.version_column, table_name);
        for row in client
            .query(&q, &[])
            .map_err(|e| MigrationError::database(e.to_string()))?
        {
            existing.insert(row.get::<_, i64>(0));
        }
    }

    let local_by_ver: HashMap<i64, &SqlFileMigration> =
        migrations.iter().map(|m| (m.version, m)).collect();
    let rows = client
        .query(
            "SELECT version, execution_time FROM _sqlx_migrations WHERE success = TRUE ORDER BY version",
            &[],
        )
        .map_err(|e| MigrationError::database(e.to_string()))?;

    let insert_sql = format!(
        "INSERT INTO \"{}\" ({}, {}, {}, {}) VALUES ($1, $2, $3, $4) ON CONFLICT ({}) DO NOTHING",
        table_name,
        config.table.version_column,
        config.table.name_column,
        config.table.checksum_column,
        config.table.execution_time_column,
        config.table.version_column
    );
    let mut report = AdoptSqlxReport::default();
    for row in rows {
        let version: i64 = row.get(0);
        let elapsed_ms = row.get::<_, Option<i64>>(1).unwrap_or(0) / 1_000_000;
        if existing.contains(&version) {
            report.already_present.push(version);
        } else if let Some(mig) = local_by_ver.get(&version) {
            if !dry_run {
                let checksum = mig.checksum();
                client
                    .execute(&insert_sql, &[&version, &mig.name, &checksum, &elapsed_ms])
                    .map_err(|e| MigrationError::database(e.to_string()))?;
            }
            report.adopted.push(version);
        } else {
            report.skipped_unmatched.push(version);
        }
    }
    Ok(report)
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn test_engine_lifecycle_lint_and_introspect_sqlite() {
        let dir = TempDir::new().unwrap();
        let migrations_dir = dir.path().join("migrations");
        fs::create_dir_all(&migrations_dir).unwrap();
        let db_path = dir.path().join("app.db");
        let db_url = format!("sqlite:{}", db_path.display());

        fs::write(
            migrations_dir.join("1_create_users.up.sql"),
            "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL UNIQUE);",
        )
        .unwrap();
        fs::write(
            migrations_dir.join("1_create_users.down.sql"),
            "DROP TABLE IF EXISTS users;",
        )
        .unwrap();

        let engine = MigrationEngine::new(&migrations_dir, MigrationConfig::default());

        // Dry run must NOT create the SQLite file on disk
        let dry = engine.run(&db_url, None, true).unwrap();
        assert!(dry.dry_run);
        assert_eq!(dry.planned.len(), 1);
        assert!(!db_path.exists());

        // Real run
        let res = engine.run(&db_url, None, false).unwrap();
        assert!(res.report.unwrap().is_success());
        assert!(db_path.exists());

        // Status
        let status = engine.status(&db_url).unwrap();
        assert_eq!(status.len(), 1);
        assert!(status[0].applied);
        assert_eq!(status[0].checksum_matches, Some(true));

        // Introspect
        let schema = engine.introspect(&db_url).unwrap();
        assert!(schema.tables.iter().any(|t| t.name == "users"));

        // Tamper file -> checksum mismatch detected on validate & run
        fs::write(
            migrations_dir.join("1_create_users.up.sql"),
            "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT);",
        )
        .unwrap();
        let validation = engine.validate(Some(&db_url), true, true).unwrap();
        assert_eq!(validation.checksum_mismatches, vec![1]);
        assert!(matches!(
            engine.run(&db_url, None, false),
            Err(MigrationError::ChecksumMismatch { version: 1, .. })
        ));
    }

    #[test]
    fn test_database_kind_supports_scramdb_url() {
        assert_eq!(
            DatabaseKind::from_url("scramdb://scramdb@localhost:5432/analytics").unwrap(),
            DatabaseKind::Postgres
        );
    }

    #[test]
    fn test_adopt_sqlx_sqlite_and_lint_since() {
        let dir = TempDir::new().unwrap();
        let migrations_dir = dir.path().join("migrations");
        fs::create_dir_all(&migrations_dir).unwrap();
        let db_path = dir.path().join("adopt.db");
        let db_url = format!("sqlite:{}", db_path.display());

        let m1_sql = "CREATE TABLE existing_tbl (id INTEGER PRIMARY KEY);";
        let m2_sql = "CREATE TABLE new_tbl (id INTEGER PRIMARY KEY, bio TEXT);";
        fs::write(migrations_dir.join("1_init.sql"), m1_sql).unwrap();
        fs::write(migrations_dir.join("2_new.sql"), m2_sql).unwrap();

        // Simulate existing database managed by sqlx with version 1 already applied
        {
            let conn = rusqlite::Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE _sqlx_migrations (
                    version BIGINT PRIMARY KEY,
                    description TEXT NOT NULL,
                    installed_on TEXT NOT NULL,
                    success BOOLEAN NOT NULL,
                    checksum BLOB NOT NULL,
                    execution_time BIGINT NOT NULL
                );
                CREATE TABLE existing_tbl (id INTEGER PRIMARY KEY);
                INSERT INTO _sqlx_migrations VALUES (1, 'init', '2026-01-01', 1, X'00', 2000000);",
            )
            .unwrap();
        }

        let engine = MigrationEngine::new(&migrations_dir, MigrationConfig::default());
        let dry = engine.adopt_sqlx(&db_url, true).unwrap();
        assert_eq!(dry.adopted, vec![1]);

        let adopted = engine.adopt_sqlx(&db_url, false).unwrap();
        assert_eq!(adopted.adopted, vec![1]);

        let again = engine.adopt_sqlx(&db_url, false).unwrap();
        assert_eq!(again.already_present, vec![1]);

        // Running migrations now skips v1 cleanly and only applies v2
        let outcome = engine.run(&db_url, None, false).unwrap();
        let report = outcome.report.unwrap();
        assert_eq!(report.skipped, vec![1]);
        assert_eq!(report.successful.len(), 1);
        assert_eq!(report.successful[0].version, 2);

        // lint_since filters out older baseline files
        let only_v2 = engine.lint_since(LintDialect::Sqlite, Some(2)).unwrap();
        assert_eq!(only_v2.len(), 1);
        assert_eq!(only_v2[0].0.version, 2);
    }

    #[test]
    fn test_rollback_dry_run_empty_db_and_query_error_propagation() {
        let dir = TempDir::new().unwrap();
        let migrations_dir = dir.path().join("migrations");
        fs::create_dir_all(&migrations_dir).unwrap();
        fs::write(
            migrations_dir.join("1_init.up.sql"),
            "CREATE TABLE items (id INTEGER PRIMARY KEY);",
        )
        .unwrap();
        fs::write(
            migrations_dir.join("1_init.down.sql"),
            "DROP TABLE IF EXISTS items;",
        )
        .unwrap();

        let engine = MigrationEngine::new(&migrations_dir, MigrationConfig::default());

        // Non-existent SQLite file (0 applied migrations) -> 0 planned rollbacks
        let missing_db = dir.path().join("missing.db");
        let missing_url = format!("sqlite:{}", missing_db.display());
        let dry_missing = engine.rollback(&missing_url, 0, true).unwrap();
        assert!(dry_missing.dry_run);
        assert!(dry_missing.planned.is_empty());

        // Existing empty SQLite file without parsql_migrations table (0 applied) -> 0 planned rollbacks
        let empty_db = dir.path().join("empty.db");
        let empty_url = format!("sqlite:{}", empty_db.display());
        let _ = rusqlite::Connection::open(&empty_db).unwrap();
        let dry_empty = engine.rollback(&empty_url, 0, true).unwrap();
        assert!(dry_empty.dry_run);
        assert!(dry_empty.planned.is_empty());

        // Corrupt SQLite file -> DB query error propagates cleanly instead of being swallowed
        let corrupt_db = dir.path().join("corrupt.db");
        fs::write(&corrupt_db, b"not a valid sqlite database").unwrap();
        let corrupt_url = format!("sqlite:{}", corrupt_db.display());
        let err = engine.rollback(&corrupt_url, 0, true).unwrap_err();
        assert!(matches!(err, MigrationError::DatabaseError(_)));
    }

    #[test]
    fn test_run_dry_run_empty_db_and_query_error_propagation() {
        let dir = TempDir::new().unwrap();
        let migrations_dir = dir.path().join("migrations");
        fs::create_dir_all(&migrations_dir).unwrap();
        fs::write(
            migrations_dir.join("1_init.up.sql"),
            "CREATE TABLE items (id INTEGER PRIMARY KEY);",
        )
        .unwrap();

        let engine = MigrationEngine::new(&migrations_dir, MigrationConfig::default());

        // Existing empty SQLite file without parsql_migrations table -> 1 planned migration
        let empty_db = dir.path().join("empty.db");
        let empty_url = format!("sqlite:{}", empty_db.display());
        let _ = rusqlite::Connection::open(&empty_db).unwrap();
        let dry_empty = engine.run(&empty_url, None, true).unwrap();
        assert!(dry_empty.dry_run);
        assert_eq!(dry_empty.planned.len(), 1);

        // Corrupt SQLite file -> DB query error propagates cleanly instead of being swallowed
        let corrupt_db = dir.path().join("corrupt.db");
        fs::write(&corrupt_db, b"not a valid sqlite database").unwrap();
        let corrupt_url = format!("sqlite:{}", corrupt_db.display());
        let err = engine.run(&corrupt_url, None, true).unwrap_err();
        assert!(matches!(err, MigrationError::DatabaseError(_)));
    }

    #[test]
    fn test_sequential_pending_migrations_after_existing_baseline_do_not_trigger_gap() {
        let dir = TempDir::new().unwrap();
        let migrations_dir = dir.path().join("migrations");
        fs::create_dir_all(&migrations_dir).unwrap();
        fs::write(
            migrations_dir.join("1_init.sql"),
            "CREATE TABLE t1 (id INTEGER PRIMARY KEY);",
        )
        .unwrap();

        let db_path = dir.path().join("sequential.db");
        let db_url = format!("sqlite:{}", db_path.display());
        let engine = MigrationEngine::new(&migrations_dir, MigrationConfig::default());

        let rep1 = engine.run(&db_url, None, false).unwrap().report.unwrap();
        assert_eq!(rep1.successful_count(), 1);

        // Add two pending migrations at once after v1 is already applied.
        fs::write(
            migrations_dir.join("2_second.sql"),
            "CREATE TABLE t2 (id INTEGER PRIMARY KEY);",
        )
        .unwrap();
        fs::write(
            migrations_dir.join("3_third.sql"),
            "CREATE TABLE t3 (id INTEGER PRIMARY KEY);",
        )
        .unwrap();

        let rep2 = engine.run(&db_url, None, false).unwrap().report.unwrap();
        assert_eq!(rep2.skipped, vec![1]);
        assert_eq!(rep2.successful_count(), 2);
        assert_eq!(rep2.successful[0].version, 2);
        assert_eq!(rep2.successful[1].version, 3);
    }
}
