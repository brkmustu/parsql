pub use parsql_core::dialect::Postgres;
pub use parsql_core::error::{DbErrorKind, ParsqlError, ParsqlResult, Result};
pub use parsql_core::traits::{
    DynamicQuery, FromRow, ParamBatch, ParamRefs, Params, SqlCommand, SqlInsert, SqlParams,
    SqlQuery, UpdateParams,
};
use tokio_postgres::{
    types::{FromSql, ToSql},
    Row,
};

/// Asynchronous CRUD operations on a `deadpool_postgres::Pool`, `PoolClient`, or `Transaction`.
#[async_trait::async_trait]
pub trait CrudOps {
    /// Inserts a record and returns the number of affected rows.
    async fn insert<'p, T>(&self, entity: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync;

    /// Inserts a record with `RETURNING` and decodes the first returned column.
    async fn insert_returning<'p, T, P>(&self, entity: &'p T) -> ParsqlResult<P>
    where
        T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        P: for<'a> FromSql<'a> + Send + Sync;

    /// Inserts multiple records in chunked multi-row `INSERT` batches.
    async fn insert_many<'p, T>(&self, entities: &'p [T]) -> ParsqlResult<u64>
    where
        T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync;

    /// Inserts multiple records in chunked multi-row `INSERT ... RETURNING` batches and decodes
    /// all returned rows.
    ///
    /// Requires `#[returning("...")]` on `T`'s `#[derive(Insertable)]`.
    async fn insert_many_returning<'p, T, R>(&self, entities: &'p [T]) -> ParsqlResult<Vec<R>>
    where
        T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        R: FromRow<Row, Error = ParsqlError> + Send;

    /// Updates records and returns the number of affected rows.
    async fn update<'p, T>(&self, entity: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync;

    /// Updates records with `RETURNING` and decodes the returned row, returning
    /// [`ParsqlError::NotFound`] if zero rows matched.
    async fn update_returning<'p, T>(&self, entity: &'p T) -> ParsqlResult<T::Result>
    where
        T: SqlQuery<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
        T::Result: FromRow<Row, Error = ParsqlError> + Send;

    /// Updates records with `RETURNING` and decodes an optional returned row (`Ok(None)` if zero
    /// rows matched).
    async fn update_returning_opt<'p, T>(&self, entity: &'p T) -> ParsqlResult<Option<T::Result>>
    where
        T: SqlQuery<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
        T::Result: FromRow<Row, Error = ParsqlError> + Send;

    /// Updates records and returns [`ParsqlError::Conflict`] when zero rows matched (optimistic lock).
    async fn update_optimistic<'p, T>(&self, entity: &'p T) -> ParsqlResult<()>
    where
        T: SqlCommand<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync;

    /// Deletes records and returns the number of affected rows.
    async fn delete<'p, T>(&self, entity: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync;

    /// Executes any static SQL command (`sql_exec!`, `INSERT`, `UPDATE`, `DELETE`) and returns
    /// the number of affected rows.
    async fn exec<'p, T>(&self, command: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync;

    /// Fetches a single record, returning [`ParsqlError::NotFound`] if none matched.
    async fn fetch<'p, P>(&self, params: &'p P) -> ParsqlResult<P::Result>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        P::Result: FromRow<Row, Error = ParsqlError> + Send;

    /// Fetches an optional single record (`Ok(None)` if no row matched).
    async fn fetch_optional<'p, P>(&self, params: &'p P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        P::Result: FromRow<Row, Error = ParsqlError> + Send;

    /// Alias for [`CrudOps::fetch_optional`], matching [`CrudOps::fetch_scalar_opt`].
    async fn fetch_one_opt<'p, P>(&self, params: &'p P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        P::Result: FromRow<Row, Error = ParsqlError> + Send;

    /// Fetches all matching records.
    async fn fetch_all<'p, P>(&self, params: &'p P) -> ParsqlResult<Vec<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        P::Result: FromRow<Row, Error = ParsqlError> + Send;

    /// Executes a static query and decodes the first column of the first row as `P::Result`.
    async fn fetch_scalar<'p, P>(&self, params: &'p P) -> ParsqlResult<P::Result>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        P::Result: for<'a> FromSql<'a> + Send;

    /// Executes a static query and decodes an optional scalar (`Ok(None)` if no row matched).
    async fn fetch_scalar_opt<'p, P>(&self, params: &'p P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        P::Result: for<'a> FromSql<'a> + Send;

    /// Executes a static query and decodes the first column of all matching rows into `Vec<P::Result>`.
    async fn fetch_scalars<'p, P>(&self, params: &'p P) -> ParsqlResult<Vec<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        P::Result: for<'a> FromSql<'a> + Send;

    /// Executes a static query and returns `true` if at least one row matched.
    async fn fetch_exists<'p, P>(&self, params: &'p P) -> ParsqlResult<bool>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync;

    /// Executes a runtime dynamic [`DynamicQuery`] (`#[derive(Filterable)]`).
    async fn filter<'p, Q>(&self, query: &'p Q) -> ParsqlResult<Vec<Q::Result>>
    where
        Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
        Q::Result: FromRow<Row, Error = ParsqlError> + Send;

    /// Executes a `SELECT COUNT(*)` query derived from [`DynamicQuery`] (ignoring sort/pagination).
    async fn count<'p, Q>(&self, query: &'p Q) -> ParsqlResult<i64>
    where
        Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync;

    /// Executes a `SELECT 1 ... LIMIT 1` existence check derived from [`DynamicQuery`].
    async fn exists<'p, Q>(&self, query: &'p Q) -> ParsqlResult<bool>
    where
        Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync;

    /// Executes a static query and maps a single row with `to_model`.
    async fn select<'p, P, F, R>(&self, params: &'p P, to_model: F) -> ParsqlResult<R>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        F: FnMut(&Row) -> ParsqlResult<R> + Send,
        R: Send;

    /// Executes a static query and maps all rows with `to_model`.
    async fn select_all<'p, P, F, R>(&self, params: &'p P, to_model: F) -> ParsqlResult<Vec<R>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        F: FnMut(&Row) -> ParsqlResult<R> + Send,
        R: Send;
}
