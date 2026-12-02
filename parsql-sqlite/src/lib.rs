//! # parsql-sqlite
//!
//! Synchronous SQLite integration for `parsql`.

#[cfg(feature = "tokio")]
pub mod async_ops;
pub mod crud_ops;
pub mod macros;
pub mod pragmas;
pub mod traits;
pub mod transactional_ops;

#[cfg(feature = "tokio")]
pub use async_ops::{AsyncCrudOps, AsyncSqliteConn, AsyncSqlitePool};
pub use parsql_core;
#[doc(hidden)]
pub mod __private {
    pub use parsql_macros;
}
pub use pragmas::SqlitePragmas;
pub use rusqlite::types::ToSql as SqliteToSql;
pub use rusqlite::{Connection, Row as SqliteRow, Transaction};

pub use crud_ops::{
    count, delete, exec, exists, fetch, fetch_all, fetch_exists, fetch_one_opt, fetch_optional,
    fetch_scalar, fetch_scalar_opt, fetch_scalars, filter, insert, insert_many,
    insert_many_returning, insert_returning, select, select_all, update, update_optimistic,
    update_returning, update_returning_opt,
};
pub use macros::*;
pub use transactional_ops as transactional;
pub use transactional_ops::with_transaction_err;

/// Convenient SQLite prelude exporting core traits, macros, and row/param aliases.
pub mod prelude {
    #[cfg(feature = "tokio")]
    pub use crate::async_ops::{AsyncCrudOps, AsyncSqliteConn, AsyncSqlitePool};
    pub use crate::crud_ops::{
        count, delete, exec, exists, fetch, fetch_all, fetch_exists, fetch_one_opt,
        fetch_optional, fetch_scalar, fetch_scalar_opt, fetch_scalars, filter, insert, insert_many,
        insert_many_returning, insert_returning, select, select_all, update, update_optimistic,
        update_returning, update_returning_opt,
    };
    pub use crate::macros::*;
    pub use crate::pragmas::SqlitePragmas;
    pub use crate::traits::{
        CrudOps, DbErrorKind, DynamicQuery, FromRow, ParamBatch, ParamRefs, Params, ParsqlError,
        ParsqlResult, SqlCommand, SqlInsert, SqlParams, SqlQuery, Sqlite, UpdateParams,
    };
    pub use crate::transactional;
    pub use crate::transactional_ops::with_transaction_err;
    pub use crate::{Connection, SqliteRow, SqliteToSql, Transaction};
    pub use parsql_core;
    pub use parsql_core::prelude::*;
}
