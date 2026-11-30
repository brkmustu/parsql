//! Prelude module for convenient imports.
//!
//! When a single backend feature is enabled (`sqlite`, `postgres`, `tokio-postgres`,
//! `deadpool-postgres`, or `scramdb`), this module re-exports that backend's full
//! `prelude::*`. When multiple backends are enabled simultaneously (for example under
//! workspace feature unification), use the backend-specific preludes such as
//! `parsql::sqlite::prelude::*`, `parsql::postgres::prelude::*`, or
//! `parsql::scramdb::prelude::*`.

// Single-backend preludes (mutually exclusive feature combinations)
#[cfg(all(
    feature = "sqlite",
    not(feature = "postgres"),
    not(feature = "tokio-postgres"),
    not(feature = "deadpool-postgres"),
    not(feature = "scramdb")
))]
pub use parsql_sqlite::prelude::*;

#[cfg(all(
    feature = "postgres",
    not(feature = "sqlite"),
    not(feature = "tokio-postgres"),
    not(feature = "deadpool-postgres"),
    not(feature = "scramdb")
))]
pub use parsql_postgres::prelude::*;

#[cfg(all(
    feature = "tokio-postgres",
    not(feature = "sqlite"),
    not(feature = "postgres"),
    not(feature = "deadpool-postgres"),
    not(feature = "scramdb")
))]
pub use parsql_tokio_postgres::prelude::*;

#[cfg(all(
    feature = "deadpool-postgres",
    not(feature = "sqlite"),
    not(feature = "postgres"),
    not(feature = "tokio-postgres"),
    not(feature = "scramdb")
))]
pub use parsql_deadpool_postgres::prelude::*;

#[cfg(all(
    feature = "scramdb",
    not(feature = "sqlite"),
    not(feature = "postgres"),
    not(feature = "tokio-postgres"),
    not(feature = "deadpool-postgres")
))]
pub use parsql_scramdb::prelude::*;

// Zero or multiple backends enabled: expose non-conflicting core + dialect-explicit items
#[cfg(not(any(
    all(
        feature = "sqlite",
        not(feature = "postgres"),
        not(feature = "tokio-postgres"),
        not(feature = "deadpool-postgres"),
        not(feature = "scramdb")
    ),
    all(
        feature = "postgres",
        not(feature = "sqlite"),
        not(feature = "tokio-postgres"),
        not(feature = "deadpool-postgres"),
        not(feature = "scramdb")
    ),
    all(
        feature = "tokio-postgres",
        not(feature = "sqlite"),
        not(feature = "postgres"),
        not(feature = "deadpool-postgres"),
        not(feature = "scramdb")
    ),
    all(
        feature = "deadpool-postgres",
        not(feature = "sqlite"),
        not(feature = "postgres"),
        not(feature = "tokio-postgres"),
        not(feature = "scramdb")
    ),
    all(
        feature = "scramdb",
        not(feature = "sqlite"),
        not(feature = "postgres"),
        not(feature = "tokio-postgres"),
        not(feature = "deadpool-postgres")
    )
)))]
pub use parsql_core;

#[cfg(not(any(
    all(
        feature = "sqlite",
        not(feature = "postgres"),
        not(feature = "tokio-postgres"),
        not(feature = "deadpool-postgres"),
        not(feature = "scramdb")
    ),
    all(
        feature = "postgres",
        not(feature = "sqlite"),
        not(feature = "tokio-postgres"),
        not(feature = "deadpool-postgres"),
        not(feature = "scramdb")
    ),
    all(
        feature = "tokio-postgres",
        not(feature = "sqlite"),
        not(feature = "postgres"),
        not(feature = "deadpool-postgres"),
        not(feature = "scramdb")
    ),
    all(
        feature = "deadpool-postgres",
        not(feature = "sqlite"),
        not(feature = "postgres"),
        not(feature = "tokio-postgres"),
        not(feature = "scramdb")
    ),
    all(
        feature = "scramdb",
        not(feature = "sqlite"),
        not(feature = "postgres"),
        not(feature = "tokio-postgres"),
        not(feature = "deadpool-postgres")
    )
)))]
pub use parsql_core::prelude::*;

#[cfg(not(any(
    all(
        feature = "sqlite",
        not(feature = "postgres"),
        not(feature = "tokio-postgres"),
        not(feature = "deadpool-postgres"),
        not(feature = "scramdb")
    ),
    all(
        feature = "postgres",
        not(feature = "sqlite"),
        not(feature = "tokio-postgres"),
        not(feature = "deadpool-postgres"),
        not(feature = "scramdb")
    ),
    all(
        feature = "tokio-postgres",
        not(feature = "sqlite"),
        not(feature = "postgres"),
        not(feature = "deadpool-postgres"),
        not(feature = "scramdb")
    ),
    all(
        feature = "deadpool-postgres",
        not(feature = "sqlite"),
        not(feature = "postgres"),
        not(feature = "tokio-postgres"),
        not(feature = "scramdb")
    ),
    all(
        feature = "scramdb",
        not(feature = "sqlite"),
        not(feature = "postgres"),
        not(feature = "tokio-postgres"),
        not(feature = "deadpool-postgres")
    )
)))]
pub use parsql_macros::{Deletable, Insertable, Queryable, SqlEnum, Updateable};

#[cfg(all(
    feature = "sqlite",
    any(
        feature = "postgres",
        feature = "tokio-postgres",
        feature = "deadpool-postgres",
        feature = "scramdb"
    )
))]
pub use parsql_macros::{
    FilterableSqlite, FromRowSqlite, SqlParamsSqlite, UpdateParamsSqlite,
};

#[cfg(all(
    feature = "sqlite",
    any(
        feature = "postgres",
        feature = "tokio-postgres",
        feature = "deadpool-postgres",
        feature = "scramdb"
    )
))]
pub use parsql_sqlite::{
    sql_exec as sql_exec_sqlite, sql_query as sql_query_sqlite, SqliteRow, SqliteToSql,
};

#[cfg(all(
    any(
        feature = "postgres",
        feature = "tokio-postgres",
        feature = "deadpool-postgres",
        feature = "scramdb"
    ),
    any(
        feature = "sqlite",
        all(feature = "postgres", feature = "tokio-postgres"),
        all(feature = "postgres", feature = "deadpool-postgres"),
        all(feature = "postgres", feature = "scramdb"),
        all(feature = "tokio-postgres", feature = "deadpool-postgres"),
        all(feature = "tokio-postgres", feature = "scramdb"),
        all(feature = "deadpool-postgres", feature = "scramdb")
    )
))]
pub use parsql_macros::{
    FilterablePostgres, FromRowPostgres, SqlParamsPostgres, UpdateParamsPostgres,
};

#[cfg(all(
    feature = "postgres",
    any(
        feature = "sqlite",
        feature = "tokio-postgres",
        feature = "deadpool-postgres",
        feature = "scramdb"
    )
))]
pub use parsql_postgres::{
    sql_exec as sql_exec_postgres, sql_query as sql_query_postgres, PgRow, PgToSql,
};

#[cfg(all(
    not(feature = "postgres"),
    feature = "tokio-postgres",
    any(
        feature = "sqlite",
        feature = "deadpool-postgres",
        feature = "scramdb"
    )
))]
pub use parsql_tokio_postgres::{
    sql_exec as sql_exec_postgres, sql_query as sql_query_postgres, PgRow, PgToSql,
};

#[cfg(all(
    not(feature = "postgres"),
    not(feature = "tokio-postgres"),
    feature = "deadpool-postgres",
    any(feature = "sqlite", feature = "scramdb")
))]
pub use parsql_deadpool_postgres::{
    sql_exec as sql_exec_postgres, sql_query as sql_query_postgres, PgRow, PgToSql,
};

#[cfg(all(
    not(feature = "postgres"),
    not(feature = "tokio-postgres"),
    not(feature = "deadpool-postgres"),
    feature = "scramdb",
    feature = "sqlite"
))]
pub use parsql_scramdb::{
    macros::{sql_exec as sql_exec_postgres, sql_query as sql_query_postgres},
    PgRow, PgToSql,
};
