//! # parsql
//!
//! Cohesive, zero-overhead SQL micro-CRUD, compile-time tenant/user isolation,
//! migration engine, and MCP toolkit for Rust (`v0.6.1`, MSRV `1.88`).
//!
//! ## Core Capabilities
//!
//! - **Zero-Escape `#[scope]` & `[scope.tables]` Isolation:** Enforce row-level
//!   tenant/user predicates across `Queryable`, `Updateable`, `Deletable`,
//!   `Filterable`, and inline `sql_query!` / `sql_exec!` during `cargo check`.
//! - **Micro-CRUD & Dynamic Filters:** `FromRow`, `Insertable`, `Queryable`,
//!   `Updateable`, `Deletable`, `Filterable` (including `#[keyset(...)]` cursor
//!   pagination and `CursorPage<T>`), `insert_many_returning`, and
//!   `fetch_scalars` / `tx_fetch_scalars`.
//! - **Backends (via feature flags):** `sqlite`, `sqlite-async`, `postgres`,
//!   `tokio-postgres` (`CachedClient`), `deadpool-postgres` (`PoolClient`),
//!   and `scramdb` / `scramdb-pool`.
//! - **Migrations & Schema Check:** `migrations-*` features and opt-in
//!   `schema-check` / `schema-check-live`.
//!
//! ## Quick Start
//!
//! ```rust,ignore
//! use parsql::sqlite::prelude::*;
//!
//! let row_id: i64 = conn.fetch_scalar(&sql_query!(
//!     scoped("user_id") "SELECT id FROM items WHERE id = :id AND user_id = :user_id" => i64,
//!     id = 1_i64,
//!     user_id = 42_i64,
//! ))?;
//! ```
//!
//! For single-backend projects import `parsql::prelude::*`, or select a
//! specific backend namespace such as `parsql::sqlite::prelude::*`,
//! `parsql::postgres::prelude::*`, or `parsql::scramdb::prelude::*`.

pub use parsql_core;
pub use parsql_core as core;

#[doc(hidden)]
pub mod __private {
    pub use parsql_core;

    #[cfg(feature = "sqlite")]
    pub use parsql_sqlite::{SqliteRow, SqliteToSql};

    #[cfg(feature = "postgres")]
    pub use parsql_postgres::{PgRow, PgToSql};
    #[cfg(all(not(feature = "postgres"), feature = "tokio-postgres"))]
    pub use parsql_tokio_postgres::{PgRow, PgToSql};
    #[cfg(all(
        not(feature = "postgres"),
        not(feature = "tokio-postgres"),
        feature = "deadpool-postgres"
    ))]
    pub use parsql_deadpool_postgres::{PgRow, PgToSql};
    #[cfg(all(
        not(feature = "postgres"),
        not(feature = "tokio-postgres"),
        not(feature = "deadpool-postgres"),
        feature = "scramdb"
    ))]
    pub use parsql_scramdb::{PgRow, PgToSql};
}

#[cfg(feature = "sqlite")]
pub use parsql_sqlite as sqlite;

#[cfg(feature = "postgres")]
pub use parsql_postgres as postgres;

#[cfg(feature = "tokio-postgres")]
pub use parsql_tokio_postgres as tokio_postgres;

#[cfg(feature = "deadpool-postgres")]
pub use parsql_deadpool_postgres as deadpool_postgres;

#[cfg(feature = "scramdb")]
pub use parsql_scramdb as scramdb;

#[cfg(feature = "migrations")]
pub use parsql_migrations as migrations;

pub mod prelude;

#[cfg(all(test, feature = "migrations-async"))]
mod migrations_reexport_tests {
    #[test]
    fn test_embedded_migrations_reexport() {
        let mig = crate::migrations::SqlFileMigration::embedded(
            1,
            "init",
            "CREATE TABLE t (id BIGINT PRIMARY KEY);",
        )
        .with_down_sql("DROP TABLE t;");
        assert_eq!(mig.version, 1);
        assert!(mig.down_sql.is_some());

        let mut runner = crate::migrations::AsyncMigrationRunner::new();
        runner.add_sql(1, "init", "CREATE TABLE t (id BIGINT PRIMARY KEY);");
    }
}

#[cfg(all(test, feature = "migrations-sqlite-async"))]
mod sqlite_async_migrations_tests {
    #[tokio::test]
    async fn test_root_migrations_sqlite_async_pool_runner() {
        let pool = crate::sqlite::AsyncSqlitePool::open_in_memory()
            .await
            .unwrap();
        let mut runner = crate::migrations::AsyncMigrationRunner::new();
        runner.add_sql(
            1,
            "init_devices",
            "CREATE TABLE devices (id TEXT PRIMARY KEY, state TEXT NOT NULL);",
        );
        let report = runner.run_sqlite_pool(&pool).await.unwrap();
        assert_eq!(report.successful_count(), 1);
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod zero_import_root_sqlite_hygiene {
    use crate::sqlite::{
        sql_exec, sql_query, Deletable, Filterable, FromRow, Insertable, Queryable, SqlEnum,
        SqlParams, UpdateParams, Updateable,
    };

    #[derive(SqlEnum, Debug, Clone, Copy, PartialEq, Eq)]
    enum Status {
        Pending,
        Done,
    }

    #[derive(FromRow)]
    #[allow(dead_code)]
    struct Item {
        id: i64,
        #[column(sql_enum)]
        status: Status,
    }

    #[derive(Insertable, SqlParams)]
    #[table("items")]
    struct NewItem<'a> {
        title: &'a str,
        #[column(sql_enum)]
        status: Status,
    }

    #[derive(Queryable, SqlParams)]
    #[table("items")]
    #[result(Item)]
    #[where_clause("id = :id")]
    struct GetItem {
        id: i64,
    }

    #[derive(Updateable, UpdateParams)]
    #[table("items")]
    #[update("title")]
    #[where_clause("id = :id")]
    struct RenameItem<'a> {
        id: i64,
        title: &'a str,
        #[version]
        version: i64,
    }

    #[derive(Deletable, SqlParams)]
    #[table("items")]
    #[where_clause("id = :id")]
    struct DeleteItem {
        id: i64,
    }

    #[derive(Filterable, Default)]
    #[table("items")]
    #[result(Item)]
    #[select_columns]
    struct ItemFilter {
        title: Option<String>,
    }

    #[test]
    fn test_root_sqlite_macros_compile_without_prelude() {
        let new_item = NewItem {
            title: "alpha",
            status: Status::Pending,
        };
        let get_item = GetItem { id: 1 };
        let rename_item = RenameItem {
            id: 1,
            title: "beta",
            version: 1,
        };
        let del_item = DeleteItem { id: 1 };
        let filter = ItemFilter {
            title: Some("a".to_string()),
        };
        let q = sql_query!("SELECT :cols(Item) FROM items WHERE id = :id" => Item, id = 1i64);
        let e = sql_exec!("DELETE FROM items WHERE id = :id", id = 1i64);
        let _ = (new_item, get_item, rename_item, del_item, filter, q, e);
    }
}

#[cfg(all(test, feature = "scramdb"))]
mod zero_import_root_scramdb_hygiene {
    use crate::scramdb::{
        sql_exec, sql_query, Deletable, Filterable, FromRow, Insertable, Queryable, SqlEnum,
        SqlParams, UpdateParams, Updateable,
    };

    #[derive(SqlEnum, Debug, Clone, Copy, PartialEq, Eq)]
    #[sql_enum(rename_all = "snake_case")]
    enum JobStatus {
        Queued,
        Completed,
    }

    #[derive(FromRow)]
    #[allow(dead_code)]
    struct JobRow {
        id: i64,
        #[column(sql_enum)]
        status: JobStatus,
    }

    #[derive(Insertable, SqlParams)]
    #[table("jobs")]
    struct NewJob<'a> {
        name: &'a str,
        #[column(sql_enum)]
        status: JobStatus,
    }

    #[derive(Queryable, SqlParams)]
    #[table("jobs")]
    #[result(JobRow)]
    #[where_clause("id = :id")]
    struct GetJob {
        id: i64,
    }

    #[derive(Updateable, UpdateParams)]
    #[table("jobs")]
    #[update("name")]
    #[where_clause("id = :id")]
    struct RenameJob<'a> {
        id: i64,
        name: &'a str,
        #[version]
        version: i64,
    }

    #[derive(Deletable, SqlParams)]
    #[table("jobs")]
    #[where_clause("id = :id")]
    struct DeleteJob {
        id: i64,
    }

    #[derive(Filterable, Default)]
    #[table("jobs")]
    #[result(JobRow)]
    #[select_columns]
    struct JobFilter {
        name: Option<String>,
    }

    #[test]
    fn test_root_scramdb_macros_compile_without_prelude() {
        let new_job = NewJob {
            name: "transcode",
            status: JobStatus::Queued,
        };
        let get_job = GetJob { id: 1 };
        let rename_job = RenameJob {
            id: 1,
            name: "transcode-v2",
            version: 1,
        };
        let del_job = DeleteJob { id: 1 };
        let filter = JobFilter {
            name: Some("trans".to_string()),
        };
        let q = sql_query!("SELECT :cols(JobRow) FROM jobs WHERE id = :id" => JobRow, id = 1i64);
        let e = sql_exec!("DELETE FROM jobs WHERE id = :id", id = 1i64);
        let _ = (new_job, get_job, rename_job, del_job, filter, q, e);
    }
}
