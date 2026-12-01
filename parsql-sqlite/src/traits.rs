// `'p` is required in `where T: SqlParams<dyn ToSql + 'p>` so borrowed `<'a>` entities compile.
#![allow(clippy::needless_lifetimes)]

pub use parsql_core::dialect::Sqlite;
pub use parsql_core::error::{DbErrorKind, ParsqlError, ParsqlResult, Result};
pub use parsql_core::traits::{
    DynamicQuery, FromRow, ParamBatch, ParamRefs, Params, SqlCommand, SqlInsert, SqlParams,
    SqlQuery, UpdateParams,
};
use rusqlite::{types::FromSql, Row, ToSql};

/// Synchronous CRUD operations on a SQLite connection or transaction.
pub trait CrudOps {
    /// Inserts a record and returns the number of affected rows.
    fn insert<'p, T>(&self, entity: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Sqlite> + SqlParams<dyn ToSql + 'p>;

    /// Inserts a record and returns the `RETURNING` column (or `last_insert_rowid()` if omitted).
    fn insert_returning<'p, T, P>(&self, entity: &'p T) -> ParsqlResult<P>
    where
        T: SqlCommand<Sqlite> + SqlParams<dyn ToSql + 'p>,
        P: FromSql + Send + Sync;

    /// Inserts multiple records in chunked multi-row `INSERT` batches.
    fn insert_many<'p, T>(&self, entities: &'p [T]) -> ParsqlResult<u64>
    where
        T: SqlInsert<Sqlite> + SqlParams<dyn ToSql + 'p>;

    /// Inserts multiple records in chunked multi-row `INSERT ... RETURNING` batches and decodes
    /// all returned rows.
    ///
    /// Requires `#[returning("...")]` on `T`'s `#[derive(Insertable)]`.
    fn insert_many_returning<'p, T, R>(&self, entities: &'p [T]) -> ParsqlResult<Vec<R>>
    where
        T: SqlInsert<Sqlite> + SqlParams<dyn ToSql + 'p>,
        R: for<'a> FromRow<Row<'a>, Error = ParsqlError>;

    /// Updates records and returns the number of affected rows.
    fn update<'p, T>(&self, entity: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Sqlite> + UpdateParams<dyn ToSql + 'p>;

    /// Updates records with `RETURNING` and decodes the returned row, returning
    /// [`ParsqlError::NotFound`] if zero rows matched.
    fn update_returning<'p, T>(&self, entity: &'p T) -> ParsqlResult<T::Result>
    where
        T: SqlQuery<Sqlite> + UpdateParams<dyn ToSql + 'p>,
        T::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>;

    /// Updates records with `RETURNING` and decodes an optional returned row (`Ok(None)` if zero
    /// rows matched).
    fn update_returning_opt<'p, T>(&self, entity: &'p T) -> ParsqlResult<Option<T::Result>>
    where
        T: SqlQuery<Sqlite> + UpdateParams<dyn ToSql + 'p>,
        T::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>;

    /// Updates records and returns [`ParsqlError::Conflict`] when zero rows matched (optimistic lock).
    fn update_optimistic<'p, T>(&self, entity: &'p T) -> ParsqlResult<()>
    where
        T: SqlCommand<Sqlite> + UpdateParams<dyn ToSql + 'p>,
    {
        let affected = self.update(entity)?;
        ParsqlError::require_affected(
            affected,
            "optimistic lock conflict: row version mismatch or row not found",
        )
    }

    /// Deletes records and returns the number of affected rows.
    fn delete<'p, T>(&self, entity: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Sqlite> + SqlParams<dyn ToSql + 'p>;

    /// Executes any static SQL command (`sql_exec!`, `INSERT`, `UPDATE`, `DELETE`) and returns
    /// the number of affected rows.
    fn exec<'p, T>(&self, command: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Sqlite> + SqlParams<dyn ToSql + 'p>;

    /// Fetches a single record, returning [`ParsqlError::NotFound`] if none matched.
    fn fetch<'p, P>(&self, params: &'p P) -> ParsqlResult<P::Result>
    where
        P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
        P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>;

    /// Fetches an optional single record (`Ok(None)` if no row matched).
    fn fetch_optional<'p, P>(&self, params: &'p P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
        P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>;

    /// Alias for [`CrudOps::fetch_optional`], matching [`CrudOps::fetch_scalar_opt`].
    fn fetch_one_opt<'p, P>(&self, params: &'p P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
        P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>;

    /// Fetches all matching records.
    fn fetch_all<'p, P>(&self, params: &'p P) -> ParsqlResult<Vec<P::Result>>
    where
        P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
        P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>;

    /// Executes a static query and decodes the first column of the first row as `P::Result`.
    fn fetch_scalar<'p, P>(&self, params: &'p P) -> ParsqlResult<P::Result>
    where
        P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
        P::Result: FromSql;

    /// Executes a static query and decodes an optional scalar (`P::Result`) from the first column
    /// of the first row.
    fn fetch_scalar_opt<'p, P>(&self, params: &'p P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
        P::Result: FromSql;

    /// Executes a static query and decodes the first column of all matching rows into `Vec<P::Result>`.
    fn fetch_scalars<'p, P>(&self, params: &'p P) -> ParsqlResult<Vec<P::Result>>
    where
        P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
        P::Result: FromSql;

    /// Executes a static query and returns `true` if at least one row matched.
    fn fetch_exists<'p, P>(&self, params: &'p P) -> ParsqlResult<bool>
    where
        P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>;

    /// Executes a runtime dynamic [`DynamicQuery`] (`#[derive(Filterable)]`).
    fn filter<'p, Q>(&self, query: &'p Q) -> ParsqlResult<Vec<Q::Result>>
    where
        Q: DynamicQuery<Sqlite, dyn ToSql + 'p>,
        Q::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>;

    /// Executes a `SELECT COUNT(*)` query derived from [`DynamicQuery`] (ignoring sort/pagination).
    fn count<'p, Q>(&self, query: &'p Q) -> ParsqlResult<i64>
    where
        Q: DynamicQuery<Sqlite, dyn ToSql + 'p>;

    /// Executes a `SELECT 1 ... LIMIT 1` existence check derived from [`DynamicQuery`].
    fn exists<'p, Q>(&self, query: &'p Q) -> ParsqlResult<bool>
    where
        Q: DynamicQuery<Sqlite, dyn ToSql + 'p>;

    /// Executes a static query and maps a single row with `to_model`.
    fn select<'p, P, F, R>(&self, params: &'p P, to_model: F) -> ParsqlResult<R>
    where
        P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
        F: FnMut(&Row<'_>) -> ParsqlResult<R>;

    /// Executes a static query and maps all rows with `to_model`.
    fn select_all<'p, P, F, R>(&self, params: &'p P, to_model: F) -> ParsqlResult<Vec<R>>
    where
        P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
        F: FnMut(&Row<'_>) -> ParsqlResult<R>;
}
