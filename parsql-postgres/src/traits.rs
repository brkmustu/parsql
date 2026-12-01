// `'p` is required in `where T: SqlParams<dyn ToSql + Sync + 'p>` so borrowed `<'a>` entities compile.
#![allow(clippy::needless_lifetimes)]

pub use parsql_core::dialect::Postgres;
pub use parsql_core::error::{DbErrorKind, ParsqlError, ParsqlResult, Result};
pub use parsql_core::traits::{
    DynamicQuery, FromRow, ParamBatch, ParamRefs, Params, SqlCommand, SqlInsert, SqlParams,
    SqlQuery, UpdateParams,
};
use postgres::{
    types::{FromSql, ToSql},
    Row,
};

/// Synchronous CRUD operations on a PostgreSQL client or transaction.
pub trait CrudOps {
    /// Inserts a record and returns the number of affected rows.
    fn insert<'p, T>(&mut self, entity: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p>;

    /// Inserts a record with `RETURNING` and decodes the first returned column.
    fn insert_returning<'p, T, P>(&mut self, entity: &'p T) -> ParsqlResult<P>
    where
        T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
        P: for<'a> FromSql<'a> + Send + Sync;

    /// Inserts multiple records in chunked multi-row `INSERT` batches.
    fn insert_many<'p, T>(&mut self, entities: &'p [T]) -> ParsqlResult<u64>
    where
        T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p>;

    /// Inserts multiple records in chunked multi-row `INSERT ... RETURNING` batches and decodes
    /// all returned rows.
    ///
    /// Requires `#[returning("...")]` on `T`'s `#[derive(Insertable)]`.
    fn insert_many_returning<'p, T, R>(&mut self, entities: &'p [T]) -> ParsqlResult<Vec<R>>
    where
        T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
        R: FromRow<Row, Error = ParsqlError>;

    /// Updates records and returns the number of affected rows.
    fn update<'p, T>(&mut self, entity: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Postgres> + UpdateParams<dyn ToSql + Sync + 'p>;

    /// Updates records with `RETURNING` and decodes the returned row, returning
    /// [`ParsqlError::NotFound`] if zero rows matched.
    fn update_returning<'p, T>(&mut self, entity: &'p T) -> ParsqlResult<T::Result>
    where
        T: SqlQuery<Postgres> + UpdateParams<dyn ToSql + Sync + 'p>,
        T::Result: FromRow<Row, Error = ParsqlError>;

    /// Updates records with `RETURNING` and decodes an optional returned row (`Ok(None)` if zero
    /// rows matched).
    fn update_returning_opt<'p, T>(&mut self, entity: &'p T) -> ParsqlResult<Option<T::Result>>
    where
        T: SqlQuery<Postgres> + UpdateParams<dyn ToSql + Sync + 'p>,
        T::Result: FromRow<Row, Error = ParsqlError>;

    /// Updates records and returns [`ParsqlError::Conflict`] when zero rows matched (optimistic lock).
    fn update_optimistic<'p, T>(&mut self, entity: &'p T) -> ParsqlResult<()>
    where
        T: SqlCommand<Postgres> + UpdateParams<dyn ToSql + Sync + 'p>,
    {
        let affected = self.update(entity)?;
        ParsqlError::require_affected(
            affected,
            "optimistic lock conflict: row version mismatch or row not found",
        )
    }

    /// Deletes records and returns the number of affected rows.
    fn delete<'p, T>(&mut self, entity: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p>;

    /// Executes any static SQL command (`sql_exec!`, `INSERT`, `UPDATE`, `DELETE`) and returns
    /// the number of affected rows.
    fn exec<'p, T>(&mut self, command: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p>;

    /// Fetches a single record, returning [`ParsqlError::NotFound`] if none matched.
    fn fetch<'p, P>(&mut self, params: &'p P) -> ParsqlResult<P::Result>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
        P::Result: FromRow<Row, Error = ParsqlError>;

    /// Fetches an optional single record (`Ok(None)` if no row matched).
    fn fetch_optional<'p, P>(&mut self, params: &'p P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
        P::Result: FromRow<Row, Error = ParsqlError>;

    /// Alias for [`CrudOps::fetch_optional`], matching [`CrudOps::fetch_scalar_opt`].
    fn fetch_one_opt<'p, P>(&mut self, params: &'p P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
        P::Result: FromRow<Row, Error = ParsqlError>;

    /// Fetches all matching records.
    fn fetch_all<'p, P>(&mut self, params: &'p P) -> ParsqlResult<Vec<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
        P::Result: FromRow<Row, Error = ParsqlError>;

    /// Executes a static query and decodes the first column of the first row as `P::Result`.
    fn fetch_scalar<'p, P>(&mut self, params: &'p P) -> ParsqlResult<P::Result>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
        P::Result: for<'a> FromSql<'a>;

    /// Executes a static query and decodes an optional scalar (`Ok(None)` if no row matched).
    fn fetch_scalar_opt<'p, P>(&mut self, params: &'p P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
        P::Result: for<'a> FromSql<'a>;

    /// Executes a static query and decodes the first column of all matching rows into `Vec<P::Result>`.
    fn fetch_scalars<'p, P>(&mut self, params: &'p P) -> ParsqlResult<Vec<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
        P::Result: for<'a> FromSql<'a>;

    /// Executes a static query and returns `true` if at least one row matched.
    fn fetch_exists<'p, P>(&mut self, params: &'p P) -> ParsqlResult<bool>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>;

    /// Executes a runtime dynamic [`DynamicQuery`] (`#[derive(Filterable)]`).
    fn filter<'p, Q>(&mut self, query: &'p Q) -> ParsqlResult<Vec<Q::Result>>
    where
        Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p>,
        Q::Result: FromRow<Row, Error = ParsqlError>;

    /// Executes a `SELECT COUNT(*)` query derived from [`DynamicQuery`] (ignoring sort/pagination).
    fn count<'p, Q>(&mut self, query: &'p Q) -> ParsqlResult<i64>
    where
        Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p>;

    /// Executes a `SELECT 1 ... LIMIT 1` existence check derived from [`DynamicQuery`].
    fn exists<'p, Q>(&mut self, query: &'p Q) -> ParsqlResult<bool>
    where
        Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p>;

    /// Executes a static query and maps a single row with `to_model`.
    fn select<'p, P, F, R>(&mut self, params: &'p P, to_model: F) -> ParsqlResult<R>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
        F: FnMut(&Row) -> ParsqlResult<R>;

    /// Executes a static query and maps all rows with `to_model`.
    fn select_all<'p, P, F, R>(&mut self, params: &'p P, to_model: F) -> ParsqlResult<Vec<R>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
        F: FnMut(&Row) -> ParsqlResult<R>;
}
