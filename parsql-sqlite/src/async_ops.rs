//! Optional asynchronous SQLite connection/pool wrapper powered by `tokio::task::spawn_blocking`.

use std::path::Path;
use std::sync::Arc;

use parsql_core::dialect::Sqlite;
use parsql_core::error::{ParsqlError, ParsqlResult};
use parsql_core::trace_sql;
use parsql_core::traits::{
    DynamicQuery, FromRow, SqlCommand, SqlInsert, SqlParams, SqlQuery, UpdateParams,
};
use rusqlite::{types::FromSql, Connection, Row, ToSql, Transaction};
use tokio::sync::Mutex;

use crate::crud_ops::{self, map_sqlite_err};
use crate::pragmas::SqlitePragmas;

/// Trait-object alias for `'static` SQLite parameters in [`AsyncCrudOps`].
pub type StaticSqliteParam = dyn ToSql + 'static;

/// Asynchronous wrapper around a SQLite [`Connection`] safe to share across Tokio tasks.
///
/// Operations run on Tokio's blocking thread pool (`tokio::task::spawn_blocking`) while
/// preserving SQLite's `prepare_cached` and zero-allocation parameter ergonomics.
#[derive(Clone)]
pub struct AsyncSqlitePool {
    conn: Arc<Mutex<Connection>>,
}

/// Alias for [`AsyncSqlitePool`].
pub type AsyncSqliteConn = AsyncSqlitePool;

impl AsyncSqlitePool {
    /// Wraps an existing synchronous [`Connection`] in an [`AsyncSqlitePool`].
    #[must_use]
    pub fn from_connection(conn: Connection) -> Self {
        Self {
            conn: Arc::new(Mutex::new(conn)),
        }
    }

    /// Opens a file-backed SQLite database on the blocking thread pool.
    pub async fn open(path: impl AsRef<Path> + Send + 'static) -> ParsqlResult<Self> {
        let path_buf = path.as_ref().to_path_buf();
        let conn = tokio::task::spawn_blocking(move || Connection::open(path_buf))
            .await
            .map_err(|e| ParsqlError::Other(format!("blocking task join error: {e}")))?
            .map_err(map_sqlite_err)?;
        Ok(Self::from_connection(conn))
    }

    /// Opens an in-memory SQLite database on the blocking thread pool.
    pub async fn open_in_memory() -> ParsqlResult<Self> {
        let conn = tokio::task::spawn_blocking(Connection::open_in_memory)
            .await
            .map_err(|e| ParsqlError::Other(format!("blocking task join error: {e}")))?
            .map_err(map_sqlite_err)?;
        Ok(Self::from_connection(conn))
    }

    /// Opens a file-backed SQLite database and applies [`SqlitePragmas`] (for example,
    /// [`SqlitePragmas::hardened`]).
    pub async fn open_with_pragmas(
        path: impl AsRef<Path> + Send + 'static,
        pragmas: SqlitePragmas,
    ) -> ParsqlResult<Self> {
        let path_buf = path.as_ref().to_path_buf();
        let conn = tokio::task::spawn_blocking(move || -> ParsqlResult<Connection> {
            let conn = Connection::open(path_buf).map_err(map_sqlite_err)?;
            pragmas.apply(&conn)?;
            Ok(conn)
        })
        .await
        .map_err(|e| ParsqlError::Other(format!("blocking task join error: {e}")))??;
        Ok(Self::from_connection(conn))
    }

    /// Opens an in-memory SQLite database and applies [`SqlitePragmas`].
    pub async fn open_in_memory_with_pragmas(pragmas: SqlitePragmas) -> ParsqlResult<Self> {
        let conn = tokio::task::spawn_blocking(move || -> ParsqlResult<Connection> {
            let conn = Connection::open_in_memory().map_err(map_sqlite_err)?;
            pragmas.apply(&conn)?;
            Ok(conn)
        })
        .await
        .map_err(|e| ParsqlError::Other(format!("blocking task join error: {e}")))??;
        Ok(Self::from_connection(conn))
    }

    /// Executes a SQL batch (for example, DDL setup) on the underlying [`Connection`].
    pub async fn batch_execute(&self, sql: impl Into<String>) -> ParsqlResult<()> {
        let sql = sql.into();
        self.interact(move |conn| conn.execute_batch(&sql).map_err(map_sqlite_err))
            .await
    }

    /// Runs a synchronous closure against the underlying [`Connection`] on Tokio's blocking pool.
    pub async fn interact<F, R>(&self, f: F) -> ParsqlResult<R>
    where
        F: FnOnce(&mut Connection) -> ParsqlResult<R> + Send + 'static,
        R: Send + 'static,
    {
        let guard = self.conn.clone().lock_owned().await;
        tokio::task::spawn_blocking(move || {
            let mut guard = guard;
            f(&mut guard)
        })
        .await
        .map_err(|e| ParsqlError::Other(format!("blocking task join error: {e}")))?
    }

    /// Executes a synchronous closure inside an automatic SQLite transaction (commit on `Ok`,
    /// rollback on `Err`).
    pub async fn transaction<F, R>(&self, f: F) -> ParsqlResult<R>
    where
        F: FnOnce(&Transaction<'_>) -> ParsqlResult<R> + Send + 'static,
        R: Send + 'static,
    {
        self.interact(move |conn| crate::transactional_ops::with_transaction_err(conn, f))
            .await
    }

    /// Executes a synchronous closure inside an automatic SQLite transaction with a custom
    /// domain error type `E: From<ParsqlError>` (commit on `Ok`, rollback on `Err`).
    pub async fn with_transaction_err<T, E, F>(&self, f: F) -> Result<T, E>
    where
        E: From<ParsqlError> + Send + 'static,
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>) -> Result<T, E> + Send + 'static,
    {
        self.interact(move |conn| Ok(crate::transactional_ops::with_transaction_err(conn, f)))
            .await?
    }

    /// Inserts a record and returns the number of affected rows.
    pub async fn insert<T>(&self, entity: T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
    {
        <Self as AsyncCrudOps>::insert(self, entity).await
    }

    /// Executes any static SQL command (`sql_exec!`, `INSERT`, `UPDATE`, `DELETE`).
    pub async fn exec<T>(&self, command: T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
    {
        <Self as AsyncCrudOps>::exec(self, command).await
    }

    /// Inserts a record and returns the `RETURNING` column (or `last_insert_rowid()`).
    pub async fn insert_returning<T, P>(&self, entity: T) -> ParsqlResult<P>
    where
        T: SqlCommand<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P: FromSql + Send + Sync + 'static,
    {
        <Self as AsyncCrudOps>::insert_returning(self, entity).await
    }

    /// Inserts multiple records in chunked multi-row `INSERT` batches.
    pub async fn insert_many<T>(&self, entities: Vec<T>) -> ParsqlResult<u64>
    where
        T: SqlInsert<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
    {
        <Self as AsyncCrudOps>::insert_many(self, entities).await
    }

    /// Inserts multiple records in chunked multi-row `INSERT ... RETURNING` batches and decodes
    /// all returned rows.
    pub async fn insert_many_returning<T, R>(&self, entities: Vec<T>) -> ParsqlResult<Vec<R>>
    where
        T: SqlInsert<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        R: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static,
    {
        <Self as AsyncCrudOps>::insert_many_returning(self, entities).await
    }

    /// Updates records and returns the number of affected rows.
    pub async fn update<T>(&self, entity: T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Sqlite> + for<'a> UpdateParams<dyn ToSql + 'a> + Send + 'static,
    {
        <Self as AsyncCrudOps>::update(self, entity).await
    }

    /// Updates records with `RETURNING` and decodes the returned row, returning
    /// [`ParsqlError::NotFound`] if zero rows matched.
    pub async fn update_returning<T>(&self, entity: T) -> ParsqlResult<T::Result>
    where
        T: SqlQuery<Sqlite> + for<'a> UpdateParams<dyn ToSql + 'a> + Send + 'static,
        T::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static,
    {
        <Self as AsyncCrudOps>::update_returning(self, entity).await
    }

    /// Updates records with `RETURNING` and decodes an optional returned row (`Ok(None)` if zero
    /// rows matched).
    pub async fn update_returning_opt<T>(&self, entity: T) -> ParsqlResult<Option<T::Result>>
    where
        T: SqlQuery<Sqlite> + for<'a> UpdateParams<dyn ToSql + 'a> + Send + 'static,
        T::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static,
    {
        <Self as AsyncCrudOps>::update_returning_opt(self, entity).await
    }

    /// Updates records and returns [`ParsqlError::Conflict`] when zero rows matched (optimistic lock).
    pub async fn update_optimistic<T>(&self, entity: T) -> ParsqlResult<()>
    where
        T: SqlCommand<Sqlite> + for<'a> UpdateParams<dyn ToSql + 'a> + Send + 'static,
    {
        <Self as AsyncCrudOps>::update_optimistic(self, entity).await
    }

    /// Deletes records and returns the number of affected rows.
    pub async fn delete<T>(&self, entity: T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
    {
        <Self as AsyncCrudOps>::delete(self, entity).await
    }

    /// Fetches a single record, returning [`ParsqlError::NotFound`] if none matched.
    pub async fn fetch<P>(&self, params: P) -> ParsqlResult<P::Result>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static,
    {
        <Self as AsyncCrudOps>::fetch(self, params).await
    }

    /// Fetches an optional single record (`Ok(None)` if no row matched).
    pub async fn fetch_optional<P>(&self, params: P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static,
    {
        <Self as AsyncCrudOps>::fetch_optional(self, params).await
    }

    /// Alias for [`Self::fetch_optional`], matching [`Self::fetch_scalar_opt`].
    pub async fn fetch_one_opt<P>(&self, params: P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static,
    {
        <Self as AsyncCrudOps>::fetch_one_opt(self, params).await
    }

    /// Fetches all matching records.
    pub async fn fetch_all<P>(&self, params: P) -> ParsqlResult<Vec<P::Result>>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static,
    {
        <Self as AsyncCrudOps>::fetch_all(self, params).await
    }

    /// Executes a static query and decodes the first column of the first row as `P::Result`.
    pub async fn fetch_scalar<P>(&self, params: P) -> ParsqlResult<P::Result>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P::Result: FromSql + Send + 'static,
    {
        <Self as AsyncCrudOps>::fetch_scalar(self, params).await
    }

    /// Executes a static query and decodes an optional scalar (`Ok(None)` if no row matched).
    pub async fn fetch_scalar_opt<P>(&self, params: P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P::Result: FromSql + Send + 'static,
    {
        <Self as AsyncCrudOps>::fetch_scalar_opt(self, params).await
    }

    /// Executes a static query and decodes the first column of all matching rows into `Vec<P::Result>`.
    pub async fn fetch_scalars<P>(&self, params: P) -> ParsqlResult<Vec<P::Result>>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P::Result: FromSql + Send + 'static,
    {
        <Self as AsyncCrudOps>::fetch_scalars(self, params).await
    }

    /// Executes a static query and returns `true` if at least one row matched.
    pub async fn fetch_exists<P>(&self, params: P) -> ParsqlResult<bool>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
    {
        <Self as AsyncCrudOps>::fetch_exists(self, params).await
    }

    /// Executes a dynamic [`DynamicQuery`] (`#[derive(Filterable)]`).
    pub async fn filter<Q, R>(&self, query: Q) -> ParsqlResult<Vec<R>>
    where
        Q: DynamicQuery<Sqlite, StaticSqliteParam, Result = R> + Send + 'static,
        R: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static,
    {
        <Self as AsyncCrudOps>::filter(self, query).await
    }

    /// Executes a `SELECT COUNT(*)` query derived from [`DynamicQuery`].
    pub async fn count<Q>(&self, query: Q) -> ParsqlResult<i64>
    where
        Q: for<'a> DynamicQuery<Sqlite, dyn ToSql + 'a> + Send + 'static,
    {
        <Self as AsyncCrudOps>::count(self, query).await
    }

    /// Executes a `SELECT 1 ... LIMIT 1` existence check derived from [`DynamicQuery`].
    pub async fn exists<Q>(&self, query: Q) -> ParsqlResult<bool>
    where
        Q: for<'a> DynamicQuery<Sqlite, dyn ToSql + 'a> + Send + 'static,
    {
        <Self as AsyncCrudOps>::exists(self, query).await
    }
}

/// Asynchronous CRUD trait for [`AsyncSqlitePool`].
#[async_trait::async_trait]
pub trait AsyncCrudOps {
    /// Inserts a record and returns the number of affected rows.
    async fn insert<T>(&self, entity: T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static;

    /// Executes any static SQL command (`sql_exec!`, `INSERT`, `UPDATE`, `DELETE`).
    async fn exec<T>(&self, command: T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static;

    /// Inserts a record and returns the `RETURNING` column (or `last_insert_rowid()`).
    async fn insert_returning<T, P>(&self, entity: T) -> ParsqlResult<P>
    where
        T: SqlCommand<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P: FromSql + Send + Sync + 'static;

    /// Inserts multiple records in chunked multi-row `INSERT` batches.
    async fn insert_many<T>(&self, entities: Vec<T>) -> ParsqlResult<u64>
    where
        T: SqlInsert<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static;

    /// Inserts multiple records in chunked multi-row `INSERT ... RETURNING` batches and decodes
    /// all returned rows.
    async fn insert_many_returning<T, R>(&self, entities: Vec<T>) -> ParsqlResult<Vec<R>>
    where
        T: SqlInsert<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        R: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static;

    /// Updates records and returns the number of affected rows.
    async fn update<T>(&self, entity: T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Sqlite> + for<'a> UpdateParams<dyn ToSql + 'a> + Send + 'static;

    /// Updates records with `RETURNING` and decodes the returned row, returning
    /// [`ParsqlError::NotFound`] if zero rows matched.
    async fn update_returning<T>(&self, entity: T) -> ParsqlResult<T::Result>
    where
        T: SqlQuery<Sqlite> + for<'a> UpdateParams<dyn ToSql + 'a> + Send + 'static,
        T::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static;

    /// Updates records with `RETURNING` and decodes an optional returned row (`Ok(None)` if zero
    /// rows matched).
    async fn update_returning_opt<T>(&self, entity: T) -> ParsqlResult<Option<T::Result>>
    where
        T: SqlQuery<Sqlite> + for<'a> UpdateParams<dyn ToSql + 'a> + Send + 'static,
        T::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static;

    /// Updates records and returns [`ParsqlError::Conflict`] when zero rows matched (optimistic lock).
    async fn update_optimistic<T>(&self, entity: T) -> ParsqlResult<()>
    where
        T: SqlCommand<Sqlite> + for<'a> UpdateParams<dyn ToSql + 'a> + Send + 'static;

    /// Deletes records and returns the number of affected rows.
    async fn delete<T>(&self, entity: T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static;

    /// Fetches a single record, returning [`ParsqlError::NotFound`] if none matched.
    async fn fetch<P>(&self, params: P) -> ParsqlResult<P::Result>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static;

    /// Fetches an optional single record (`Ok(None)` if no row matched).
    async fn fetch_optional<P>(&self, params: P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static;

    /// Alias for [`AsyncCrudOps::fetch_optional`], matching [`AsyncCrudOps::fetch_scalar_opt`].
    async fn fetch_one_opt<P>(&self, params: P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static;

    /// Fetches all matching records.
    async fn fetch_all<P>(&self, params: P) -> ParsqlResult<Vec<P::Result>>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static;

    /// Executes a static query and decodes the first column of the first row as `P::Result`.
    async fn fetch_scalar<P>(&self, params: P) -> ParsqlResult<P::Result>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P::Result: FromSql + Send + 'static;

    /// Executes a static query and decodes an optional scalar (`Ok(None)` if no row matched).
    async fn fetch_scalar_opt<P>(&self, params: P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P::Result: FromSql + Send + 'static;

    /// Executes a static query and decodes the first column of all matching rows into `Vec<P::Result>`.
    async fn fetch_scalars<P>(&self, params: P) -> ParsqlResult<Vec<P::Result>>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P::Result: FromSql + Send + 'static;

    /// Executes a static query and returns `true` if at least one row matched.
    async fn fetch_exists<P>(&self, params: P) -> ParsqlResult<bool>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static;

    /// Executes a dynamic [`DynamicQuery`] (`#[derive(Filterable)]`).
    async fn filter<Q, R>(&self, query: Q) -> ParsqlResult<Vec<R>>
    where
        Q: DynamicQuery<Sqlite, StaticSqliteParam, Result = R> + Send + 'static,
        R: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static;

    /// Executes a `SELECT COUNT(*)` query derived from [`DynamicQuery`].
    async fn count<Q>(&self, query: Q) -> ParsqlResult<i64>
    where
        Q: for<'a> DynamicQuery<Sqlite, dyn ToSql + 'a> + Send + 'static;

    /// Executes a `SELECT 1 ... LIMIT 1` existence check derived from [`DynamicQuery`].
    async fn exists<Q>(&self, query: Q) -> ParsqlResult<bool>
    where
        Q: for<'a> DynamicQuery<Sqlite, dyn ToSql + 'a> + Send + 'static;
}

#[async_trait::async_trait]
impl AsyncCrudOps for AsyncSqlitePool {
    async fn insert<T>(&self, entity: T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
    {
        self.interact(move |conn| crud_ops::insert(conn, &entity))
            .await
    }

    async fn exec<T>(&self, command: T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
    {
        self.interact(move |conn| crud_ops::exec(conn, &command))
            .await
    }

    async fn insert_returning<T, P>(&self, entity: T) -> ParsqlResult<P>
    where
        T: SqlCommand<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P: FromSql + Send + Sync + 'static,
    {
        self.interact(move |conn| crud_ops::insert_returning(conn, &entity))
            .await
    }

    async fn insert_many<T>(&self, entities: Vec<T>) -> ParsqlResult<u64>
    where
        T: SqlInsert<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
    {
        self.interact(move |conn| crud_ops::insert_many(conn, &entities))
            .await
    }

    async fn insert_many_returning<T, R>(&self, entities: Vec<T>) -> ParsqlResult<Vec<R>>
    where
        T: SqlInsert<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        R: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static,
    {
        self.interact(move |conn| crud_ops::insert_many_returning(conn, &entities))
            .await
    }

    async fn update<T>(&self, entity: T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Sqlite> + for<'a> UpdateParams<dyn ToSql + 'a> + Send + 'static,
    {
        self.interact(move |conn| crud_ops::update(conn, &entity))
            .await
    }

    async fn update_returning<T>(&self, entity: T) -> ParsqlResult<T::Result>
    where
        T: SqlQuery<Sqlite> + for<'a> UpdateParams<dyn ToSql + 'a> + Send + 'static,
        T::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static,
    {
        self.interact(move |conn| crud_ops::update_returning(conn, &entity))
            .await
    }

    async fn update_returning_opt<T>(&self, entity: T) -> ParsqlResult<Option<T::Result>>
    where
        T: SqlQuery<Sqlite> + for<'a> UpdateParams<dyn ToSql + 'a> + Send + 'static,
        T::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static,
    {
        self.interact(move |conn| crud_ops::update_returning_opt(conn, &entity))
            .await
    }

    async fn update_optimistic<T>(&self, entity: T) -> ParsqlResult<()>
    where
        T: SqlCommand<Sqlite> + for<'a> UpdateParams<dyn ToSql + 'a> + Send + 'static,
    {
        self.interact(move |conn| crud_ops::update_optimistic(conn, &entity))
            .await
    }

    async fn delete<T>(&self, entity: T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
    {
        self.interact(move |conn| crud_ops::delete(conn, &entity))
            .await
    }

    async fn fetch<P>(&self, params: P) -> ParsqlResult<P::Result>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static,
    {
        self.interact(move |conn| crud_ops::fetch(conn, &params))
            .await
    }

    async fn fetch_optional<P>(&self, params: P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static,
    {
        self.interact(move |conn| crud_ops::fetch_optional(conn, &params))
            .await
    }

    async fn fetch_one_opt<P>(&self, params: P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static,
    {
        self.interact(move |conn| crud_ops::fetch_optional(conn, &params))
            .await
    }

    async fn fetch_all<P>(&self, params: P) -> ParsqlResult<Vec<P::Result>>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static,
    {
        self.interact(move |conn| crud_ops::fetch_all(conn, &params))
            .await
    }

    async fn fetch_scalar<P>(&self, params: P) -> ParsqlResult<P::Result>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P::Result: FromSql + Send + 'static,
    {
        self.interact(move |conn| crud_ops::fetch_scalar(conn, &params))
            .await
    }

    async fn fetch_scalar_opt<P>(&self, params: P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P::Result: FromSql + Send + 'static,
    {
        self.interact(move |conn| crud_ops::fetch_scalar_opt(conn, &params))
            .await
    }

    async fn fetch_scalars<P>(&self, params: P) -> ParsqlResult<Vec<P::Result>>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
        P::Result: FromSql + Send + 'static,
    {
        self.interact(move |conn| crud_ops::fetch_scalars(conn, &params))
            .await
    }

    async fn fetch_exists<P>(&self, params: P) -> ParsqlResult<bool>
    where
        P: SqlQuery<Sqlite> + for<'a> SqlParams<dyn ToSql + 'a> + Send + 'static,
    {
        self.interact(move |conn| crud_ops::fetch_exists(conn, &params))
            .await
    }

    async fn filter<Q, R>(&self, query: Q) -> ParsqlResult<Vec<R>>
    where
        Q: DynamicQuery<Sqlite, StaticSqliteParam, Result = R> + Send + 'static,
        R: for<'a> FromRow<Row<'a>, Error = ParsqlError> + Send + 'static,
    {
        self.interact(move |conn| {
            let (sql, params) = query.build_query()?;
            trace_sql!(&sql, dialect = "sqlite");
            let mut stmt = conn.prepare(&sql).map_err(map_sqlite_err)?;
            let mut rows = stmt.query(params.as_slice()).map_err(map_sqlite_err)?;
            let mut results = Vec::new();
            while let Some(row) = rows.next().map_err(map_sqlite_err)? {
                results.push(R::from_row(row)?);
            }
            Ok(results)
        })
        .await
    }

    async fn count<Q>(&self, query: Q) -> ParsqlResult<i64>
    where
        Q: for<'a> DynamicQuery<Sqlite, dyn ToSql + 'a> + Send + 'static,
    {
        self.interact(move |conn| crud_ops::count(conn, &query))
            .await
    }

    async fn exists<Q>(&self, query: Q) -> ParsqlResult<bool>
    where
        Q: for<'a> DynamicQuery<Sqlite, dyn ToSql + 'a> + Send + 'static,
    {
        self.interact(move |conn| crud_ops::exists(conn, &query))
            .await
    }
}
