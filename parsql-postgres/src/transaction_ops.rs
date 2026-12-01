// `'p` is required in `where T: SqlParams<dyn ToSql + Sync + 'p>` so borrowed `<'a>` entities compile.
#![allow(clippy::needless_lifetimes)]

use parsql_core::dialect::Postgres;
use parsql_core::error::{ParsqlError, ParsqlResult};
use parsql_core::traits::{
    DynamicQuery, FromRow, SqlCommand, SqlInsert, SqlParams, SqlQuery, UpdateParams,
};
use postgres::{
    types::{FromSql, ToSql},
    Client, Row, Transaction,
};

use crate::crud_ops::{
    exec_count, exec_delete, exec_execute, exec_exists, exec_fetch_all, exec_fetch_exists,
    exec_fetch_optional, exec_fetch_scalar, exec_fetch_scalar_opt, exec_fetch_scalars, exec_filter,
    exec_insert, exec_insert_many, exec_insert_many_returning, exec_insert_returning, exec_select,
    exec_select_all, exec_update, exec_update_returning_opt, map_pg_err,
};
use crate::traits::CrudOps;

impl CrudOps for Transaction<'_> {
    fn insert<'p, T>(&mut self, entity: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    {
        exec_insert(self, entity)
    }

    fn insert_returning<'p, T, P>(&mut self, entity: &'p T) -> ParsqlResult<P>
    where
        T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
        P: for<'a> FromSql<'a> + Send + Sync,
    {
        exec_insert_returning(self, entity)
    }

    fn insert_many<'p, T>(&mut self, entities: &'p [T]) -> ParsqlResult<u64>
    where
        T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    {
        exec_insert_many(self, entities)
    }

    fn insert_many_returning<'p, T, R>(&mut self, entities: &'p [T]) -> ParsqlResult<Vec<R>>
    where
        T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
        R: FromRow<Row, Error = ParsqlError>,
    {
        exec_insert_many_returning(self, entities)
    }

    fn update<'p, T>(&mut self, entity: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Postgres> + UpdateParams<dyn ToSql + Sync + 'p>,
    {
        exec_update(self, entity)
    }

    fn update_returning<'p, T>(&mut self, entity: &'p T) -> ParsqlResult<T::Result>
    where
        T: SqlQuery<Postgres> + UpdateParams<dyn ToSql + Sync + 'p>,
        T::Result: FromRow<Row, Error = ParsqlError>,
    {
        exec_update_returning_opt(self, entity)?.ok_or(ParsqlError::NotFound)
    }

    fn update_returning_opt<'p, T>(&mut self, entity: &'p T) -> ParsqlResult<Option<T::Result>>
    where
        T: SqlQuery<Postgres> + UpdateParams<dyn ToSql + Sync + 'p>,
        T::Result: FromRow<Row, Error = ParsqlError>,
    {
        exec_update_returning_opt(self, entity)
    }

    fn delete<'p, T>(&mut self, entity: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    {
        exec_delete(self, entity)
    }

    fn exec<'p, T>(&mut self, command: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    {
        exec_execute(self, command)
    }

    fn fetch<'p, P>(&mut self, params: &'p P) -> ParsqlResult<P::Result>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
        P::Result: FromRow<Row, Error = ParsqlError>,
    {
        exec_fetch_optional(self, params)?.ok_or(ParsqlError::NotFound)
    }

    fn fetch_optional<'p, P>(&mut self, params: &'p P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
        P::Result: FromRow<Row, Error = ParsqlError>,
    {
        exec_fetch_optional(self, params)
    }

    fn fetch_one_opt<'p, P>(&mut self, params: &'p P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
        P::Result: FromRow<Row, Error = ParsqlError>,
    {
        exec_fetch_optional(self, params)
    }

    fn fetch_all<'p, P>(&mut self, params: &'p P) -> ParsqlResult<Vec<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
        P::Result: FromRow<Row, Error = ParsqlError>,
    {
        exec_fetch_all(self, params)
    }

    fn fetch_scalar<'p, P>(&mut self, params: &'p P) -> ParsqlResult<P::Result>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
        P::Result: for<'a> FromSql<'a>,
    {
        exec_fetch_scalar(self, params)
    }

    fn fetch_scalar_opt<'p, P>(&mut self, params: &'p P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
        P::Result: for<'a> FromSql<'a>,
    {
        exec_fetch_scalar_opt(self, params)
    }

    fn fetch_scalars<'p, P>(&mut self, params: &'p P) -> ParsqlResult<Vec<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
        P::Result: for<'a> FromSql<'a>,
    {
        exec_fetch_scalars(self, params)
    }

    fn fetch_exists<'p, P>(&mut self, params: &'p P) -> ParsqlResult<bool>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    {
        exec_fetch_exists(self, params)
    }

    fn filter<'p, Q>(&mut self, query: &'p Q) -> ParsqlResult<Vec<Q::Result>>
    where
        Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p>,
        Q::Result: FromRow<Row, Error = ParsqlError>,
    {
        exec_filter(self, query)
    }

    fn count<'p, Q>(&mut self, query: &'p Q) -> ParsqlResult<i64>
    where
        Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p>,
    {
        exec_count(self, query)
    }

    fn exists<'p, Q>(&mut self, query: &'p Q) -> ParsqlResult<bool>
    where
        Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p>,
    {
        exec_exists(self, query)
    }

    fn select<'p, P, F, R>(&mut self, params: &'p P, to_model: F) -> ParsqlResult<R>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
        F: FnMut(&Row) -> ParsqlResult<R>,
    {
        exec_select(self, params, to_model)
    }

    fn select_all<'p, P, F, R>(&mut self, params: &'p P, to_model: F) -> ParsqlResult<Vec<R>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
        F: FnMut(&Row) -> ParsqlResult<R>,
    {
        exec_select_all(self, params, to_model)
    }
}

/// Begins a new PostgreSQL transaction.
pub fn begin<'a>(client: &'a mut Client) -> ParsqlResult<Transaction<'a>> {
    client.transaction().map_err(map_pg_err)
}

/// Inserts a record within a transaction.
pub fn tx_insert<'p, T>(tx: &mut Transaction<'_>, entity: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
{
    exec_insert(tx, entity)
}

/// Executes any static SQL command within a transaction.
pub fn tx_exec<'p, T>(tx: &mut Transaction<'_>, command: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
{
    exec_execute(tx, command)
}

/// Inserts a record with `RETURNING` within a transaction.
pub fn tx_insert_returning<'p, T, P>(tx: &mut Transaction<'_>, entity: &'p T) -> ParsqlResult<P>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    P: for<'a> FromSql<'a> + Send + Sync,
{
    exec_insert_returning(tx, entity)
}

/// Inserts multiple records within a transaction.
pub fn tx_insert_many<'p, T>(tx: &mut Transaction<'_>, entities: &'p [T]) -> ParsqlResult<u64>
where
    T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
{
    exec_insert_many(tx, entities)
}

/// Inserts multiple records with `RETURNING` within a transaction and decodes all returned rows.
pub fn tx_insert_many_returning<'p, T, R>(
    tx: &mut Transaction<'_>,
    entities: &'p [T],
) -> ParsqlResult<Vec<R>>
where
    T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    R: FromRow<Row, Error = ParsqlError>,
{
    exec_insert_many_returning(tx, entities)
}

/// Updates records within a transaction.
pub fn tx_update<'p, T>(tx: &mut Transaction<'_>, entity: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + UpdateParams<dyn ToSql + Sync + 'p>,
{
    exec_update(tx, entity)
}

/// Updates records with `RETURNING` within a transaction, returning [`ParsqlError::NotFound`] when
/// zero rows matched.
pub fn tx_update_returning<'p, T>(
    tx: &mut Transaction<'_>,
    entity: &'p T,
) -> ParsqlResult<T::Result>
where
    T: SqlQuery<Postgres> + UpdateParams<dyn ToSql + Sync + 'p>,
    T::Result: FromRow<Row, Error = ParsqlError>,
{
    exec_update_returning_opt(tx, entity)?.ok_or(ParsqlError::NotFound)
}

/// Updates records with `RETURNING` within a transaction (`Ok(None)` when zero rows matched).
pub fn tx_update_returning_opt<'p, T>(
    tx: &mut Transaction<'_>,
    entity: &'p T,
) -> ParsqlResult<Option<T::Result>>
where
    T: SqlQuery<Postgres> + UpdateParams<dyn ToSql + Sync + 'p>,
    T::Result: FromRow<Row, Error = ParsqlError>,
{
    exec_update_returning_opt(tx, entity)
}

/// Updates records within a transaction, returning [`ParsqlError::Conflict`] when zero rows matched.
pub fn tx_update_optimistic<'p, T>(tx: &mut Transaction<'_>, entity: &'p T) -> ParsqlResult<()>
where
    T: SqlCommand<Postgres> + UpdateParams<dyn ToSql + Sync + 'p>,
{
    let affected = tx_update(tx, entity)?;
    ParsqlError::require_affected(
        affected,
        "optimistic lock conflict: row version mismatch or row not found",
    )
}

/// Deletes records within a transaction.
pub fn tx_delete<'p, T>(tx: &mut Transaction<'_>, entity: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
{
    exec_delete(tx, entity)
}

/// Fetches a single record within a transaction.
pub fn tx_fetch<'p, P>(tx: &mut Transaction<'_>, params: &'p P) -> ParsqlResult<P::Result>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    P::Result: FromRow<Row, Error = ParsqlError>,
{
    exec_fetch_optional(tx, params)?.ok_or(ParsqlError::NotFound)
}

/// Fetches an optional single record within a transaction.
pub fn tx_fetch_optional<'p, P>(
    tx: &mut Transaction<'_>,
    params: &'p P,
) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    P::Result: FromRow<Row, Error = ParsqlError>,
{
    exec_fetch_optional(tx, params)
}

/// Alias for [`tx_fetch_optional`], matching [`tx_fetch_scalar_opt`].
pub fn tx_fetch_one_opt<'p, P>(
    tx: &mut Transaction<'_>,
    params: &'p P,
) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    P::Result: FromRow<Row, Error = ParsqlError>,
{
    exec_fetch_optional(tx, params)
}

/// Fetches all matching records within a transaction.
pub fn tx_fetch_all<'p, P>(tx: &mut Transaction<'_>, params: &'p P) -> ParsqlResult<Vec<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    P::Result: FromRow<Row, Error = ParsqlError>,
{
    exec_fetch_all(tx, params)
}

/// Fetches a scalar value from the first column of the first row within a transaction.
pub fn tx_fetch_scalar<'p, P>(tx: &mut Transaction<'_>, params: &'p P) -> ParsqlResult<P::Result>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    P::Result: for<'a> FromSql<'a>,
{
    exec_fetch_scalar(tx, params)
}

/// Fetches an optional scalar value within a transaction (`Ok(None)` if no row matched).
pub fn tx_fetch_scalar_opt<'p, P>(
    tx: &mut Transaction<'_>,
    params: &'p P,
) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    P::Result: for<'a> FromSql<'a>,
{
    exec_fetch_scalar_opt(tx, params)
}

/// Fetches the first column of all matching rows into `Vec<P::Result>` within a transaction.
pub fn tx_fetch_scalars<'p, P>(
    tx: &mut Transaction<'_>,
    params: &'p P,
) -> ParsqlResult<Vec<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    P::Result: for<'a> FromSql<'a>,
{
    exec_fetch_scalars(tx, params)
}

/// Returns `true` if a static query yields at least one row within a transaction.
pub fn tx_fetch_exists<'p, P>(tx: &mut Transaction<'_>, params: &'p P) -> ParsqlResult<bool>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
{
    exec_fetch_exists(tx, params)
}

/// Executes a dynamic [`DynamicQuery`] within a transaction.
pub fn tx_filter<'p, Q>(tx: &mut Transaction<'_>, query: &'p Q) -> ParsqlResult<Vec<Q::Result>>
where
    Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p>,
    Q::Result: FromRow<Row, Error = ParsqlError>,
{
    exec_filter(tx, query)
}

/// Executes a `SELECT COUNT(*)` query derived from [`DynamicQuery`] within a transaction.
pub fn tx_count<'p, Q>(tx: &mut Transaction<'_>, query: &'p Q) -> ParsqlResult<i64>
where
    Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p>,
{
    exec_count(tx, query)
}

/// Executes a `SELECT 1 ... LIMIT 1` existence check derived from [`DynamicQuery`] within a transaction.
pub fn tx_exists<'p, Q>(tx: &mut Transaction<'_>, query: &'p Q) -> ParsqlResult<bool>
where
    Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p>,
{
    exec_exists(tx, query)
}

/// Executes a static query and maps a single row within a transaction.
pub fn tx_select<'p, P, F, R>(
    tx: &mut Transaction<'_>,
    params: &'p P,
    to_model: F,
) -> ParsqlResult<R>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    F: FnMut(&Row) -> ParsqlResult<R>,
{
    exec_select(tx, params, to_model)
}

/// Executes a static query and maps all rows within a transaction.
pub fn tx_select_all<'p, P, F, R>(
    tx: &mut Transaction<'_>,
    params: &'p P,
    to_model: F,
) -> ParsqlResult<Vec<R>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    F: FnMut(&Row) -> ParsqlResult<R>,
{
    exec_select_all(tx, params, to_model)
}
