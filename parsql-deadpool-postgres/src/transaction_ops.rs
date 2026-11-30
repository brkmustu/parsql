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

use crate::crud_ops::{
    client_count, client_delete, client_execute, client_exists, client_fetch_all,
    client_fetch_exists, client_fetch_optional, client_fetch_scalar, client_fetch_scalar_opt,
    client_filter, client_insert, client_insert_many, client_insert_returning, client_select,
    client_select_all, client_update, client_update_returning_opt, map_pg_err,
};
use crate::traits::CrudOps;

#[async_trait::async_trait]
impl CrudOps for Transaction<'_> {
    async fn insert<'p, T>(&self, entity: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    {
        client_insert(self, entity).await
    }

    async fn exec<'p, T>(&self, command: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    {
        client_execute(self, command).await
    }

    async fn insert_returning<'p, T, P>(&self, entity: &'p T) -> ParsqlResult<P>
    where
        T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        P: for<'a> FromSql<'a> + Send + Sync,
    {
        client_insert_returning(self, entity).await
    }

    async fn insert_many<'p, T>(&self, entities: &'p [T]) -> ParsqlResult<u64>
    where
        T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    {
        client_insert_many(self, entities).await
    }

    async fn update<'p, T>(&self, entity: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
    {
        client_update(self, entity).await
    }

    async fn update_returning<'p, T>(&self, entity: &'p T) -> ParsqlResult<T::Result>
    where
        T: SqlQuery<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
        T::Result: FromRow<Row, Error = ParsqlError> + Send,
    {
        self.update_returning_opt(entity)
            .await?
            .ok_or(ParsqlError::NotFound)
    }

    async fn update_returning_opt<'p, T>(&self, entity: &'p T) -> ParsqlResult<Option<T::Result>>
    where
        T: SqlQuery<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
        T::Result: FromRow<Row, Error = ParsqlError> + Send,
    {
        client_update_returning_opt(self, entity).await
    }

    async fn update_optimistic<'p, T>(&self, entity: &'p T) -> ParsqlResult<()>
    where
        T: SqlCommand<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
    {
        let affected = self.update(entity).await?;
        ParsqlError::require_affected(
            affected,
            "optimistic lock conflict: row version mismatch or row not found",
        )
    }

    async fn delete<'p, T>(&self, entity: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    {
        client_delete(self, entity).await
    }

    async fn fetch<'p, P>(&self, params: &'p P) -> ParsqlResult<P::Result>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        P::Result: FromRow<Row, Error = ParsqlError> + Send,
    {
        self.fetch_optional(params)
            .await?
            .ok_or(ParsqlError::NotFound)
    }

    async fn fetch_optional<'p, P>(&self, params: &'p P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        P::Result: FromRow<Row, Error = ParsqlError> + Send,
    {
        client_fetch_optional(self, params).await
    }

    async fn fetch_one_opt<'p, P>(&self, params: &'p P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        P::Result: FromRow<Row, Error = ParsqlError> + Send,
    {
        client_fetch_optional(self, params).await
    }

    async fn fetch_all<'p, P>(&self, params: &'p P) -> ParsqlResult<Vec<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        P::Result: FromRow<Row, Error = ParsqlError> + Send,
    {
        client_fetch_all(self, params).await
    }

    async fn fetch_scalar<'p, P>(&self, params: &'p P) -> ParsqlResult<P::Result>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        P::Result: for<'a> FromSql<'a> + Send,
    {
        client_fetch_scalar(self, params).await
    }

    async fn fetch_scalar_opt<'p, P>(&self, params: &'p P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        P::Result: for<'a> FromSql<'a> + Send,
    {
        client_fetch_scalar_opt(self, params).await
    }

    async fn fetch_exists<'p, P>(&self, params: &'p P) -> ParsqlResult<bool>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    {
        client_fetch_exists(self, params).await
    }

    async fn filter<'p, Q>(&self, query: &'p Q) -> ParsqlResult<Vec<Q::Result>>
    where
        Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
        Q::Result: FromRow<Row, Error = ParsqlError> + Send,
    {
        client_filter(self, query).await
    }

    async fn count<'p, Q>(&self, query: &'p Q) -> ParsqlResult<i64>
    where
        Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
    {
        client_count(self, query).await
    }

    async fn exists<'p, Q>(&self, query: &'p Q) -> ParsqlResult<bool>
    where
        Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
    {
        client_exists(self, query).await
    }

    async fn select<'p, P, F, R>(&self, params: &'p P, to_model: F) -> ParsqlResult<R>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        F: FnMut(&Row) -> ParsqlResult<R> + Send,
        R: Send,
    {
        client_select(self, params, to_model).await
    }

    async fn select_all<'p, P, F, R>(&self, params: &'p P, to_model: F) -> ParsqlResult<Vec<R>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        F: FnMut(&Row) -> ParsqlResult<R> + Send,
        R: Send,
    {
        client_select_all(self, params, to_model).await
    }
}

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
