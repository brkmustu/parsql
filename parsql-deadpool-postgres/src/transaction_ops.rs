// `'p` is required in `where T: SqlParams<dyn ToSql + Sync + 'p>` so borrowed `<'a>` entities compile.
#![allow(clippy::needless_lifetimes)]

use deadpool_postgres::{Client, Transaction};
use parsql_core::dialect::Postgres;
use parsql_core::error::{ParsqlError, ParsqlResult};
use parsql_core::traits::{
    DynamicQuery, FromRow, SqlCommand, SqlInsert, SqlParams, SqlQuery, UpdateParams,
};
use tokio_postgres::{
    types::{FromSql, ToSql},
    Row,
};

use crate::crud_ops::{impl_generic_client_crud_ops, map_pg_err};
use crate::traits::CrudOps;

impl_generic_client_crud_ops!(Transaction<'_>);

/// Begins a new `deadpool-postgres` transaction.
pub async fn begin(client: &mut Client) -> ParsqlResult<Transaction<'_>> {
    client.transaction().await.map_err(map_pg_err)
}

/// Inserts a record within a transaction.
pub async fn tx_insert<'p, T>(tx: &Transaction<'_>, entity: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::insert(tx, entity).await
}

/// Executes any static SQL command within a transaction.
pub async fn tx_exec<'p, T>(tx: &Transaction<'_>, command: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::exec(tx, command).await
}

/// Inserts a record with `RETURNING` within a transaction.
pub async fn tx_insert_returning<'p, T, P>(tx: &Transaction<'_>, entity: &'p T) -> ParsqlResult<P>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P: for<'a> FromSql<'a> + Send + Sync,
{
    CrudOps::insert_returning(tx, entity).await
}

/// Inserts multiple records within a transaction.
pub async fn tx_insert_many<'p, T>(tx: &Transaction<'_>, entities: &'p [T]) -> ParsqlResult<u64>
where
    T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::insert_many(tx, entities).await
}

/// Inserts multiple records with `RETURNING` within a transaction and decodes all returned rows.
pub async fn tx_insert_many_returning<'p, T, R>(
    tx: &Transaction<'_>,
    entities: &'p [T],
) -> ParsqlResult<Vec<R>>
where
    T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    R: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::insert_many_returning(tx, entities).await
}

/// Updates records within a transaction.
pub async fn tx_update<'p, T>(tx: &Transaction<'_>, entity: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::update(tx, entity).await
}

/// Updates records with `RETURNING` within a transaction, returning [`ParsqlError::NotFound`] when
/// zero rows matched.
pub async fn tx_update_returning<'p, T>(
    tx: &Transaction<'_>,
    entity: &'p T,
) -> ParsqlResult<T::Result>
where
    T: SqlQuery<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
    T::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::update_returning(tx, entity).await
}

/// Updates records with `RETURNING` within a transaction (`Ok(None)` when zero rows matched).
pub async fn tx_update_returning_opt<'p, T>(
    tx: &Transaction<'_>,
    entity: &'p T,
) -> ParsqlResult<Option<T::Result>>
where
    T: SqlQuery<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
    T::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::update_returning_opt(tx, entity).await
}

/// Updates records within a transaction, returning [`ParsqlError::Conflict`] when zero rows matched.
pub async fn tx_update_optimistic<'p, T>(tx: &Transaction<'_>, entity: &'p T) -> ParsqlResult<()>
where
    T: SqlCommand<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::update_optimistic(tx, entity).await
}

/// Deletes records within a transaction.
pub async fn tx_delete<'p, T>(tx: &Transaction<'_>, entity: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::delete(tx, entity).await
}

/// Fetches a single record within a transaction.
pub async fn tx_fetch<'p, P>(tx: &Transaction<'_>, params: &'p P) -> ParsqlResult<P::Result>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::fetch(tx, params).await
}

/// Fetches an optional single record within a transaction.
pub async fn tx_fetch_optional<'p, P>(
    tx: &Transaction<'_>,
    params: &'p P,
) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::fetch_optional(tx, params).await
}

/// Alias for [`tx_fetch_optional`], matching [`tx_fetch_scalar_opt`].
pub async fn tx_fetch_one_opt<'p, P>(
    tx: &Transaction<'_>,
    params: &'p P,
) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::fetch_one_opt(tx, params).await
}

/// Fetches all matching records within a transaction.
pub async fn tx_fetch_all<'p, P>(
    tx: &Transaction<'_>,
    params: &'p P,
) -> ParsqlResult<Vec<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::fetch_all(tx, params).await
}

/// Fetches a scalar value from the first column of the first row within a transaction.
pub async fn tx_fetch_scalar<'p, P>(
    tx: &Transaction<'_>,
    params: &'p P,
) -> ParsqlResult<P::Result>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: for<'a> FromSql<'a> + Send,
{
    CrudOps::fetch_scalar(tx, params).await
}

/// Fetches an optional scalar value within a transaction (`Ok(None)` if no row matched).
pub async fn tx_fetch_scalar_opt<'p, P>(
    tx: &Transaction<'_>,
    params: &'p P,
) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: for<'a> FromSql<'a> + Send,
{
    CrudOps::fetch_scalar_opt(tx, params).await
}

/// Fetches the first column of all matching rows into `Vec<P::Result>` within a transaction.
pub async fn tx_fetch_scalars<'p, P>(
    tx: &Transaction<'_>,
    params: &'p P,
) -> ParsqlResult<Vec<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: for<'a> FromSql<'a> + Send,
{
    CrudOps::fetch_scalars(tx, params).await
}

/// Returns `true` if a static query yields at least one row within a transaction.
pub async fn tx_fetch_exists<'p, P>(tx: &Transaction<'_>, params: &'p P) -> ParsqlResult<bool>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::fetch_exists(tx, params).await
}

/// Executes a dynamic [`DynamicQuery`] within a transaction.
pub async fn tx_filter<'p, Q>(tx: &Transaction<'_>, query: &'p Q) -> ParsqlResult<Vec<Q::Result>>
where
    Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
    Q::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::filter(tx, query).await
}

/// Executes a `SELECT COUNT(*)` query derived from [`DynamicQuery`] within a transaction.
pub async fn tx_count<'p, Q>(tx: &Transaction<'_>, query: &'p Q) -> ParsqlResult<i64>
where
    Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::count(tx, query).await
}

/// Executes a `SELECT 1 ... LIMIT 1` existence check derived from [`DynamicQuery`] within a transaction.
pub async fn tx_exists<'p, Q>(tx: &Transaction<'_>, query: &'p Q) -> ParsqlResult<bool>
where
    Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::exists(tx, query).await
}

/// Executes a static query and maps a single row within a transaction.
pub async fn tx_select<'p, P, F, R>(
    tx: &Transaction<'_>,
    params: &'p P,
    to_model: F,
) -> ParsqlResult<R>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    F: FnMut(&Row) -> ParsqlResult<R> + Send,
    R: Send,
{
    CrudOps::select(tx, params, to_model).await
}

/// Executes a static query and maps all rows within a transaction.
pub async fn tx_select_all<'p, P, F, R>(
    tx: &Transaction<'_>,
    params: &'p P,
    to_model: F,
) -> ParsqlResult<Vec<R>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    F: FnMut(&Row) -> ParsqlResult<R> + Send,
    R: Send,
{
    CrudOps::select_all(tx, params, to_model).await
}
