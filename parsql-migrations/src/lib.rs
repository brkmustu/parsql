//! # parsql-migrations
//!
//! Type-safe database migration engine, DDL linter, schema introspector,
//! and sync/async runners for `parsql`.

#![warn(missing_docs)]
#![warn(clippy::all)]
#![warn(clippy::pedantic)]
#![allow(clippy::module_name_repetitions)]
#![allow(clippy::missing_errors_doc)]

pub mod config;
pub mod ddl_schema;
pub mod engine;
pub mod error;
pub mod introspect;
pub mod linter;
pub mod loader;
pub mod runner_simple;
pub mod tls;
pub mod traits_simple;
pub mod types;

#[cfg(feature = "postgres")]
pub mod postgres_simple;

#[cfg(feature = "sqlite")]
pub mod sqlite_simple;

#[cfg(any(feature = "tokio-postgres", feature = "sqlite-async"))]
pub mod async_runner;

pub use config::MigrationConfig;
pub use ddl_schema::{introspect_from_migrations, parse_ddl_schema, parse_ddl_schemas};
pub use engine::{
    AdoptSqlxReport, DatabaseKind, DetailedMigrationStatus, EngineRunOutcome, GapInfo,
    MigrationEngine, PlannedMigration, ValidationSummary,
};
pub use error::MigrationError;
pub use introspect::{
    normalize_sql_type, ColumnSchema, DatabaseSchema, ForeignKeySchema, IndexSchema, SchemaDiff,
    TableSchema,
};
pub use linter::{lint_migration, lint_sql, LintDialect, LintIssue, LintReport, LintSeverity};
pub use loader::{
    compute_sql_checksum, create_rust_migration, create_sql_migration, load_migrations_from_dir,
    CreatedMigrationFiles, MigrationFormat, SqlFileMigration,
};
pub use runner_simple::{migration_lock_key, MigrationRunner};
pub use traits_simple::{Migration, MigrationConnection, MigrationRecord};
pub use types::{MigrationDetails, MigrationReport, MigrationStatus};

#[cfg(any(feature = "tokio-postgres", feature = "sqlite-async"))]
pub use async_runner::AsyncMigrationRunner;

/// Prelude module for convenient imports.
pub mod prelude {
    pub use crate::config::MigrationConfig;
    pub use crate::ddl_schema::{introspect_from_migrations, parse_ddl_schema, parse_ddl_schemas};
    pub use crate::engine::{DatabaseKind, MigrationEngine};
    pub use crate::error::MigrationError;
    pub use crate::introspect::DatabaseSchema;
    pub use crate::linter::{lint_migration, lint_sql, LintDialect, LintReport, LintSeverity};
    pub use crate::loader::{MigrationFormat, SqlFileMigration};
    pub use crate::runner_simple::MigrationRunner;
    pub use crate::traits_simple::{Migration, MigrationConnection};
    pub use crate::types::{MigrationReport, MigrationStatus};
}
