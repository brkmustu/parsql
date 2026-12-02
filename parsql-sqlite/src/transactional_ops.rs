//! Transaction operations for SQLite.

// `'p` is required in `where T: SqlParams<dyn ToSql + 'p>` so borrowed `<'a>` entities compile.
#![allow(clippy::needless_lifetimes)]

use parsql_core::dialect::Sqlite;
use parsql_core::error::{ParsqlError, ParsqlResult};
use parsql_core::traits::{
    DynamicQuery, FromRow, SqlCommand, SqlInsert, SqlParams, SqlQuery, UpdateParams,
};
use rusqlite::{types::FromSql, Connection, Row, ToSql, Transaction};

use crate::crud_ops::{
    count, delete, exec, exists, fetch, fetch_all, fetch_exists, fetch_one_opt, fetch_optional,
    fetch_scalar, fetch_scalar_opt, fetch_scalars, filter, insert, insert_many,
    insert_many_returning, insert_returning, map_sqlite_err, select, select_all, update,
    update_returning, update_returning_opt,
};
use crate::traits::CrudOps;

impl CrudOps for Transaction<'_> {
    fn insert<'p, T>(&self, entity: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Sqlite> + SqlParams<dyn ToSql + 'p>,
    {
        insert(self, entity)
    }

    fn insert_returning<'p, T, P>(&self, entity: &'p T) -> ParsqlResult<P>
    where
        T: SqlCommand<Sqlite> + SqlParams<dyn ToSql + 'p>,
        P: FromSql + Send + Sync,
    {
        insert_returning(self, entity)
    }

    fn insert_many<'p, T>(&self, entities: &'p [T]) -> ParsqlResult<u64>
    where
        T: SqlInsert<Sqlite> + SqlParams<dyn ToSql + 'p>,
    {
        insert_many(self, entities)
    }

    fn insert_many_returning<'p, T, R>(&self, entities: &'p [T]) -> ParsqlResult<Vec<R>>
    where
        T: SqlInsert<Sqlite> + SqlParams<dyn ToSql + 'p>,
        R: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
    {
        insert_many_returning(self, entities)
    }

    fn update<'p, T>(&self, entity: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Sqlite> + UpdateParams<dyn ToSql + 'p>,
    {
        update(self, entity)
    }

    fn update_returning<'p, T>(&self, entity: &'p T) -> ParsqlResult<T::Result>
    where
        T: SqlQuery<Sqlite> + UpdateParams<dyn ToSql + 'p>,
        T::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
    {
        update_returning(self, entity)
    }

    fn update_returning_opt<'p, T>(&self, entity: &'p T) -> ParsqlResult<Option<T::Result>>
    where
        T: SqlQuery<Sqlite> + UpdateParams<dyn ToSql + 'p>,
        T::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
    {
        update_returning_opt(self, entity)
    }

    fn delete<'p, T>(&self, entity: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Sqlite> + SqlParams<dyn ToSql + 'p>,
    {
        delete(self, entity)
    }

    fn exec<'p, T>(&self, command: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Sqlite> + SqlParams<dyn ToSql + 'p>,
    {
        exec(self, command)
    }

    fn fetch<'p, P>(&self, params: &'p P) -> ParsqlResult<P::Result>
    where
        P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
        P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
    {
        fetch(self, params)
    }

    fn fetch_optional<'p, P>(&self, params: &'p P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
        P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
    {
        fetch_optional(self, params)
    }

    fn fetch_one_opt<'p, P>(&self, params: &'p P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
        P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
    {
        fetch_one_opt(self, params)
    }

    fn fetch_all<'p, P>(&self, params: &'p P) -> ParsqlResult<Vec<P::Result>>
    where
        P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
        P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
    {
        fetch_all(self, params)
    }

    fn fetch_scalar<'p, P>(&self, params: &'p P) -> ParsqlResult<P::Result>
    where
        P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
        P::Result: FromSql,
    {
        fetch_scalar(self, params)
    }

    fn fetch_scalar_opt<'p, P>(&self, params: &'p P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
        P::Result: FromSql,
    {
        fetch_scalar_opt(self, params)
    }

    fn fetch_scalars<'p, P>(&self, params: &'p P) -> ParsqlResult<Vec<P::Result>>
    where
        P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
        P::Result: FromSql,
    {
        fetch_scalars(self, params)
    }

    fn fetch_exists<'p, P>(&self, params: &'p P) -> ParsqlResult<bool>
    where
        P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
    {
        fetch_exists(self, params)
    }

    fn filter<'p, Q>(&self, query: &'p Q) -> ParsqlResult<Vec<Q::Result>>
    where
        Q: DynamicQuery<Sqlite, dyn ToSql + 'p>,
        Q::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
    {
        filter(self, query)
    }

    fn count<'p, Q>(&self, query: &'p Q) -> ParsqlResult<i64>
    where
        Q: DynamicQuery<Sqlite, dyn ToSql + 'p>,
    {
        count(self, query)
    }

    fn exists<'p, Q>(&self, query: &'p Q) -> ParsqlResult<bool>
    where
        Q: DynamicQuery<Sqlite, dyn ToSql + 'p>,
    {
        exists(self, query)
    }

    fn select<'p, P, F, R>(&self, params: &'p P, to_model: F) -> ParsqlResult<R>
    where
        P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
        F: FnMut(&Row<'_>) -> ParsqlResult<R>,
    {
        select(self, params, to_model)
    }

    fn select_all<'p, P, F, R>(&self, params: &'p P, to_model: F) -> ParsqlResult<Vec<R>>
    where
        P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
        F: FnMut(&Row<'_>) -> ParsqlResult<R>,
    {
        select_all(self, params, to_model)
    }
}

/// Begins a new SQLite transaction.
pub fn begin(conn: &mut Connection) -> ParsqlResult<Transaction<'_>> {
    conn.transaction().map_err(map_sqlite_err)
}

/// Executes a synchronous closure inside an automatic SQLite transaction with a custom
/// domain error type `E: From<ParsqlError>` (commit on `Ok`, rollback on `Err`).
pub fn with_transaction_err<T, E, F>(conn: &mut Connection, f: F) -> Result<T, E>
where
    E: From<ParsqlError>,
    F: FnOnce(&Transaction<'_>) -> Result<T, E>,
{
    let tx = conn.transaction().map_err(map_sqlite_err)?;
    match f(&tx) {
        Ok(value) => {
            tx.commit().map_err(map_sqlite_err)?;
            Ok(value)
        }
        Err(err) => {
            let _ = tx.rollback();
            Err(err)
        }
    }
}

/// Inserts a record within a transaction.
pub fn tx_insert<'p, T>(tx: &Transaction<'_>, entity: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Sqlite> + SqlParams<dyn ToSql + 'p>,
{
    insert(tx, entity)
}

/// Executes any static SQL command within a transaction.
pub fn tx_exec<'p, T>(tx: &Transaction<'_>, command: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Sqlite> + SqlParams<dyn ToSql + 'p>,
{
    exec(tx, command)
}

/// Inserts a record within a transaction and returns the `RETURNING` column or `last_insert_rowid()`.
pub fn tx_insert_returning<'p, T, P>(tx: &Transaction<'_>, entity: &'p T) -> ParsqlResult<P>
where
    T: SqlCommand<Sqlite> + SqlParams<dyn ToSql + 'p>,
    P: FromSql + Send + Sync,
{
    insert_returning(tx, entity)
}

/// Inserts multiple records within a transaction.
pub fn tx_insert_many<'p, T>(tx: &Transaction<'_>, entities: &'p [T]) -> ParsqlResult<u64>
where
    T: SqlInsert<Sqlite> + SqlParams<dyn ToSql + 'p>,
{
    insert_many(tx, entities)
}

/// Inserts multiple records with `RETURNING` within a transaction and decodes all returned rows.
pub fn tx_insert_many_returning<'p, T, R>(
    tx: &Transaction<'_>,
    entities: &'p [T],
) -> ParsqlResult<Vec<R>>
where
    T: SqlInsert<Sqlite> + SqlParams<dyn ToSql + 'p>,
    R: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
{
    insert_many_returning(tx, entities)
}

/// Updates records within a transaction.
pub fn tx_update<'p, T>(tx: &Transaction<'_>, entity: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Sqlite> + UpdateParams<dyn ToSql + 'p>,
{
    update(tx, entity)
}

/// Updates records with `RETURNING` within a transaction, returning [`ParsqlError::NotFound`] when
/// zero rows matched.
pub fn tx_update_returning<'p, T>(
    tx: &Transaction<'_>,
    entity: &'p T,
) -> ParsqlResult<T::Result>
where
    T: SqlQuery<Sqlite> + UpdateParams<dyn ToSql + 'p>,
    T::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
{
    update_returning(tx, entity)
}

/// Updates records with `RETURNING` within a transaction (`Ok(None)` when zero rows matched).
pub fn tx_update_returning_opt<'p, T>(
    tx: &Transaction<'_>,
    entity: &'p T,
) -> ParsqlResult<Option<T::Result>>
where
    T: SqlQuery<Sqlite> + UpdateParams<dyn ToSql + 'p>,
    T::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
{
    update_returning_opt(tx, entity)
}

/// Updates records within a transaction, returning [`ParsqlError::Conflict`] when zero rows matched.
pub fn tx_update_optimistic<'p, T>(tx: &Transaction<'_>, entity: &'p T) -> ParsqlResult<()>
where
    T: SqlCommand<Sqlite> + UpdateParams<dyn ToSql + 'p>,
{
    let affected = tx_update(tx, entity)?;
    ParsqlError::require_affected(
        affected,
        "optimistic lock conflict: row version mismatch or row not found",
    )
}

/// Deletes records within a transaction.
pub fn tx_delete<'p, T>(tx: &Transaction<'_>, entity: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Sqlite> + SqlParams<dyn ToSql + 'p>,
{
    delete(tx, entity)
}

/// Fetches a single record within a transaction.
pub fn tx_fetch<'p, P>(tx: &Transaction<'_>, params: &'p P) -> ParsqlResult<P::Result>
where
    P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
    P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
{
    fetch(tx, params)
}

/// Fetches an optional single record within a transaction.
pub fn tx_fetch_optional<'p, P>(
    tx: &Transaction<'_>,
    params: &'p P,
) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
    P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
{
    fetch_optional(tx, params)
}

/// Alias for [`tx_fetch_optional`], matching [`tx_fetch_scalar_opt`].
pub fn tx_fetch_one_opt<'p, P>(
    tx: &Transaction<'_>,
    params: &'p P,
) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
    P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
{
    fetch_one_opt(tx, params)
}

/// Fetches all matching records within a transaction.
pub fn tx_fetch_all<'p, P>(tx: &Transaction<'_>, params: &'p P) -> ParsqlResult<Vec<P::Result>>
where
    P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
    P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
{
    fetch_all(tx, params)
}

/// Fetches a scalar value from the first column of the first row within a transaction.
pub fn tx_fetch_scalar<'p, P>(tx: &Transaction<'_>, params: &'p P) -> ParsqlResult<P::Result>
where
    P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
    P::Result: FromSql,
{
    fetch_scalar(tx, params)
}

/// Fetches an optional scalar value within a transaction (`Ok(None)` if no row matched).
pub fn tx_fetch_scalar_opt<'p, P>(
    tx: &Transaction<'_>,
    params: &'p P,
) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
    P::Result: FromSql,
{
    fetch_scalar_opt(tx, params)
}

/// Fetches the first column of all matching rows into `Vec<P::Result>` within a transaction.
pub fn tx_fetch_scalars<'p, P>(
    tx: &Transaction<'_>,
    params: &'p P,
) -> ParsqlResult<Vec<P::Result>>
where
    P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
    P::Result: FromSql,
{
    fetch_scalars(tx, params)
}

/// Returns `true` if a static query yields at least one row within a transaction.
pub fn tx_fetch_exists<'p, P>(tx: &Transaction<'_>, params: &'p P) -> ParsqlResult<bool>
where
    P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
{
    fetch_exists(tx, params)
}

/// Executes a dynamic [`DynamicQuery`] within a transaction.
pub fn tx_filter<'p, Q>(tx: &Transaction<'_>, query: &'p Q) -> ParsqlResult<Vec<Q::Result>>
where
    Q: DynamicQuery<Sqlite, dyn ToSql + 'p>,
    Q::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
{
    filter(tx, query)
}

/// Executes a `SELECT COUNT(*)` query derived from [`DynamicQuery`] within a transaction.
pub fn tx_count<'p, Q>(tx: &Transaction<'_>, query: &'p Q) -> ParsqlResult<i64>
where
    Q: DynamicQuery<Sqlite, dyn ToSql + 'p>,
{
    count(tx, query)
}

/// Executes a `SELECT 1 ... LIMIT 1` existence check derived from [`DynamicQuery`] within a transaction.
pub fn tx_exists<'p, Q>(tx: &Transaction<'_>, query: &'p Q) -> ParsqlResult<bool>
where
    Q: DynamicQuery<Sqlite, dyn ToSql + 'p>,
{
    exists(tx, query)
}

/// Executes a static query and maps a single row within a transaction.
pub fn tx_select<'p, P, F, R>(
    tx: &Transaction<'_>,
    params: &'p P,
    to_model: F,
) -> ParsqlResult<R>
where
    P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
    F: FnMut(&Row<'_>) -> ParsqlResult<R>,
{
    select(tx, params, to_model)
}

/// Executes a static query and maps all rows within a transaction.
pub fn tx_select_all<'p, P, F, R>(
    tx: &Transaction<'_>,
    params: &'p P,
    to_model: F,
) -> ParsqlResult<Vec<R>>
where
    P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
    F: FnMut(&Row<'_>) -> ParsqlResult<R>,
{
    select_all(tx, params, to_model)
}
