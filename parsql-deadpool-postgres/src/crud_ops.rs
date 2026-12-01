// `'p` is required in `where T: SqlParams<dyn ToSql + Sync + 'p>` so borrowed `<'a>` entities compile.
#![allow(clippy::needless_lifetimes)]

use deadpool_postgres::{Client as PoolClient, GenericClient, Pool, PoolError};
use parsql_core::dialect::Postgres;
use parsql_core::error::{ParsqlError, ParsqlResult};
use parsql_core::query::{build_insert_many_returning_sql, build_insert_many_sql};
use parsql_core::trace_sql;
use parsql_core::traits::{
    DynamicQuery, FromRow, ParamBatch, SqlCommand, SqlInsert, SqlParams, SqlQuery, UpdateParams,
};
use tokio_postgres::{
    types::{FromSql, ToSql},
    Row,
};

use crate::traits::CrudOps;

const PG_MAX_BATCH_PARAMS: usize = 65_000;

pub(crate) fn map_pool_err(err: PoolError) -> ParsqlError {
    ParsqlError::ConnectionPool(err.to_string())
}

pub(crate) fn map_pg_err(err: tokio_postgres::Error) -> ParsqlError {
    if let Some(db) = err.as_db_error() {
        ParsqlError::from_pg_sqlstate(db.code().code(), db.constraint(), err.to_string())
    } else {
        ParsqlError::Database(err.to_string())
    }
}

fn decode_first_col<S: for<'a> FromSql<'a>>(row: &Row) -> ParsqlResult<S> {
    row.try_get::<_, S>(0)
        .map_err(|e| ParsqlError::ColumnDecode {
            column: "0".to_string(),
            message: e.to_string(),
        })
}

pub(crate) async fn client_insert<'p, C: GenericClient + Sync, T>(
    client: &C,
    entity: &'p T,
) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
{
    client_execute(client, entity).await
}

pub(crate) async fn client_execute<'p, C: GenericClient + Sync, T>(
    client: &C,
    command: &'p T,
) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
{
    let sql = T::SQL;
    trace_sql!(sql, dialect = "postgres");
    let stmt = client.prepare_cached(sql).await.map_err(map_pg_err)?;
    let params = command.params()?;
    let refs = params.as_refs();
    client.execute(&stmt, refs.as_slice()).await.map_err(map_pg_err)
}

pub(crate) async fn client_insert_returning<'p, C: GenericClient + Sync, T, P>(
    client: &C,
    entity: &'p T,
) -> ParsqlResult<P>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P: for<'a> FromSql<'a> + Send + Sync,
{
    let sql = T::SQL;
    trace_sql!(sql, dialect = "postgres");
    let stmt = client.prepare_cached(sql).await.map_err(map_pg_err)?;
    let params = entity.params()?;
    let refs = params.as_refs();
    let row = client
        .query_opt(&stmt, refs.as_slice())
        .await
        .map_err(map_pg_err)?
        .ok_or(ParsqlError::NotFound)?;
    decode_first_col(&row)
}

fn collect_pg_batch_params<'p, T>(
    chunk: &'p [T],
    col_count: usize,
) -> ParsqlResult<ParamBatch<'p, dyn ToSql + Sync + 'p>>
where
    T: SqlParams<dyn ToSql + Sync + 'p>,
{
    let mut params = ParamBatch::with_capacity(chunk.len() * col_count);
    for entity in chunk {
        entity.write_params(&mut params)?;
    }
    Ok(params)
}

pub(crate) async fn client_insert_many<'p, C: GenericClient + Sync, T>(
    client: &C,
    entities: &'p [T],
) -> ParsqlResult<u64>
where
    T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
{
    if entities.is_empty() {
        return Ok(0);
    }
    if entities.len() == 1 {
        return client_insert(client, &entities[0]).await;
    }

    let col_count = T::COLUMNS.len().max(1);
    let chunk_size = (PG_MAX_BATCH_PARAMS / col_count).max(1);
    let mut total_affected = 0u64;

    for chunk in entities.chunks(chunk_size) {
        let sql = build_insert_many_sql::<Postgres>(
            T::TABLE_SQL,
            T::COLUMNS,
            chunk.len(),
            T::ON_CONFLICT_SQL,
        )?;
        trace_sql!(&sql, dialect = "postgres", batch_rows = chunk.len());

        let params = collect_pg_batch_params(chunk, col_count)?;
        let refs = params.as_refs();

        let affected = client
            .execute(&sql, refs.as_slice())
            .await
            .map_err(map_pg_err)?;
        total_affected = total_affected.saturating_add(affected);
    }

    Ok(total_affected)
}

pub(crate) async fn client_insert_many_returning<'p, C: GenericClient + Sync, T, R>(
    client: &C,
    entities: &'p [T],
) -> ParsqlResult<Vec<R>>
where
    T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    R: FromRow<Row, Error = ParsqlError> + Send,
{
    let returning_sql = T::RETURNING_SQL.ok_or_else(|| {
        ParsqlError::InvalidQuery(
            "insert_many_returning requires #[returning(\"...\")] on #[derive(Insertable)]"
                .to_string(),
        )
    })?;
    if entities.is_empty() {
        return Ok(Vec::new());
    }

    let col_count = T::COLUMNS.len().max(1);
    let chunk_size = (PG_MAX_BATCH_PARAMS / col_count).max(1);
    let mut results = Vec::with_capacity(entities.len());

    for chunk in entities.chunks(chunk_size) {
        let sql = build_insert_many_returning_sql::<Postgres>(
            T::TABLE_SQL,
            T::COLUMNS,
            chunk.len(),
            T::ON_CONFLICT_SQL,
            returning_sql,
        )?;
        trace_sql!(&sql, dialect = "postgres", batch_rows = chunk.len());

        let params = collect_pg_batch_params(chunk, col_count)?;
        let refs = params.as_refs();

        let rows = client
            .query(&sql, refs.as_slice())
            .await
            .map_err(map_pg_err)?;
        for row in &rows {
            results.push(R::from_row(row)?);
        }
    }

    Ok(results)
}

pub(crate) async fn client_update<'p, C: GenericClient + Sync, T>(
    client: &C,
    entity: &'p T,
) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
{
    let sql = T::SQL;
    trace_sql!(sql, dialect = "postgres");
    let stmt = client.prepare_cached(sql).await.map_err(map_pg_err)?;
    let params = entity.params()?;
    let refs = params.as_refs();
    client.execute(&stmt, refs.as_slice()).await.map_err(map_pg_err)
}

pub(crate) async fn client_update_returning_opt<'p, C: GenericClient + Sync, T>(
    client: &C,
    entity: &'p T,
) -> ParsqlResult<Option<T::Result>>
where
    T: SqlQuery<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
    T::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    let sql = T::SQL;
    trace_sql!(sql, dialect = "postgres");
    let stmt = client.prepare_cached(sql).await.map_err(map_pg_err)?;
    let params = entity.params()?;
    let refs = params.as_refs();
    let row = client
        .query_opt(&stmt, refs.as_slice())
        .await
        .map_err(map_pg_err)?;
    row.map(|r| T::Result::from_row(&r)).transpose()
}

pub(crate) async fn client_delete<'p, C: GenericClient + Sync, T>(
    client: &C,
    entity: &'p T,
) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
{
    client_execute(client, entity).await
}

pub(crate) async fn client_fetch_optional<'p, C: GenericClient + Sync, P>(
    client: &C,
    params: &'p P,
) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    let sql = P::SQL;
    trace_sql!(sql, dialect = "postgres");
    let stmt = client.prepare_cached(sql).await.map_err(map_pg_err)?;
    let query_params = params.params()?;
    let refs = query_params.as_refs();
    let row = client
        .query_opt(&stmt, refs.as_slice())
        .await
        .map_err(map_pg_err)?;
    row.map(|r| P::Result::from_row(&r)).transpose()
}

pub(crate) async fn client_fetch_all<'p, C: GenericClient + Sync, P>(
    client: &C,
    params: &'p P,
) -> ParsqlResult<Vec<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    let sql = P::SQL;
    trace_sql!(sql, dialect = "postgres");
    let stmt = client.prepare_cached(sql).await.map_err(map_pg_err)?;
    let query_params = params.params()?;
    let refs = query_params.as_refs();
    let rows = client
        .query(&stmt, refs.as_slice())
        .await
        .map_err(map_pg_err)?;
    rows.iter().map(P::Result::from_row).collect()
}

pub(crate) async fn client_fetch_scalar<'p, C: GenericClient + Sync, P>(
    client: &C,
    params: &'p P,
) -> ParsqlResult<P::Result>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: for<'a> FromSql<'a> + Send,
{
    client_fetch_scalar_opt(client, params)
        .await?
        .ok_or(ParsqlError::NotFound)
}

pub(crate) async fn client_fetch_scalar_opt<'p, C: GenericClient + Sync, P>(
    client: &C,
    params: &'p P,
) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: for<'a> FromSql<'a> + Send,
{
    let sql = P::SQL;
    trace_sql!(sql, dialect = "postgres");
    let stmt = client.prepare_cached(sql).await.map_err(map_pg_err)?;
    let query_params = params.params()?;
    let refs = query_params.as_refs();
    let row = client
        .query_opt(&stmt, refs.as_slice())
        .await
        .map_err(map_pg_err)?;
    row.as_ref().map(decode_first_col).transpose()
}

pub(crate) async fn client_fetch_scalars<'p, C: GenericClient + Sync, P>(
    client: &C,
    params: &'p P,
) -> ParsqlResult<Vec<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: for<'a> FromSql<'a> + Send,
{
    let sql = P::SQL;
    trace_sql!(sql, dialect = "postgres");
    let stmt = client.prepare_cached(sql).await.map_err(map_pg_err)?;
    let query_params = params.params()?;
    let refs = query_params.as_refs();
    let rows = client
        .query(&stmt, refs.as_slice())
        .await
        .map_err(map_pg_err)?;
    rows.iter().map(decode_first_col).collect()
}

pub(crate) async fn client_fetch_exists<'p, C: GenericClient + Sync, P>(
    client: &C,
    params: &'p P,
) -> ParsqlResult<bool>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
{
    let sql = P::SQL;
    trace_sql!(sql, dialect = "postgres");
    let stmt = client.prepare_cached(sql).await.map_err(map_pg_err)?;
    let query_params = params.params()?;
    let refs = query_params.as_refs();
    let row = client
        .query_opt(&stmt, refs.as_slice())
        .await
        .map_err(map_pg_err)?;
    Ok(row.is_some())
}

pub(crate) async fn client_filter<'p, C: GenericClient + Sync, Q>(
    client: &C,
    query: &'p Q,
) -> ParsqlResult<Vec<Q::Result>>
where
    Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
    Q::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    let (sql, params) = query.build_query()?;
    trace_sql!(&sql, dialect = "postgres");
    let rows = client.query(&sql, &params).await.map_err(map_pg_err)?;
    rows.iter().map(Q::Result::from_row).collect()
}

pub(crate) async fn client_count<'p, C: GenericClient + Sync, Q>(
    client: &C,
    query: &'p Q,
) -> ParsqlResult<i64>
where
    Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
{
    let (sql, params) = query.build_count_query()?;
    trace_sql!(&sql, dialect = "postgres");
    let row = client
        .query_opt(&sql, &params)
        .await
        .map_err(map_pg_err)?
        .ok_or(ParsqlError::NotFound)?;
    decode_first_col(&row)
}

pub(crate) async fn client_exists<'p, C: GenericClient + Sync, Q>(
    client: &C,
    query: &'p Q,
) -> ParsqlResult<bool>
where
    Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
{
    let (sql, params) = query.build_exists_query()?;
    trace_sql!(&sql, dialect = "postgres");
    let row = client
        .query_opt(&sql, &params)
        .await
        .map_err(map_pg_err)?;
    Ok(row.is_some())
}

pub(crate) async fn client_select<'p, C: GenericClient + Sync, P, F, R>(
    client: &C,
    params: &'p P,
    mut to_model: F,
) -> ParsqlResult<R>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    F: FnMut(&Row) -> ParsqlResult<R> + Send,
    R: Send,
{
    let sql = P::SQL;
    trace_sql!(sql, dialect = "postgres");
    let stmt = client.prepare_cached(sql).await.map_err(map_pg_err)?;
    let query_params = params.params()?;
    let refs = query_params.as_refs();
    let row = client
        .query_opt(&stmt, refs.as_slice())
        .await
        .map_err(map_pg_err)?
        .ok_or(ParsqlError::NotFound)?;
    to_model(&row)
}

pub(crate) async fn client_select_all<'p, C: GenericClient + Sync, P, F, R>(
    client: &C,
    params: &'p P,
    to_model: F,
) -> ParsqlResult<Vec<R>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    F: FnMut(&Row) -> ParsqlResult<R> + Send,
    R: Send,
{
    let sql = P::SQL;
    trace_sql!(sql, dialect = "postgres");
    let stmt = client.prepare_cached(sql).await.map_err(map_pg_err)?;
    let query_params = params.params()?;
    let refs = query_params.as_refs();
    let rows = client
        .query(&stmt, refs.as_slice())
        .await
        .map_err(map_pg_err)?;
    rows.iter().map(to_model).collect()
}

macro_rules! impl_generic_client_crud_ops {
    ($target:ty) => {
        #[async_trait::async_trait]
        impl CrudOps for $target {
            async fn insert<'p, T>(&self, entity: &'p T) -> ParsqlResult<u64>
            where
                T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
            {
                $crate::crud_ops::client_insert(self, entity).await
            }

            async fn exec<'p, T>(&self, command: &'p T) -> ParsqlResult<u64>
            where
                T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
            {
                $crate::crud_ops::client_execute(self, command).await
            }

            async fn insert_returning<'p, T, P>(&self, entity: &'p T) -> ParsqlResult<P>
            where
                T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
                P: for<'a> FromSql<'a> + Send + Sync,
            {
                $crate::crud_ops::client_insert_returning(self, entity).await
            }

            async fn insert_many<'p, T>(&self, entities: &'p [T]) -> ParsqlResult<u64>
            where
                T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
            {
                $crate::crud_ops::client_insert_many(self, entities).await
            }

            async fn insert_many_returning<'p, T, R>(&self, entities: &'p [T]) -> ParsqlResult<Vec<R>>
            where
                T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
                R: FromRow<Row, Error = ParsqlError> + Send,
            {
                $crate::crud_ops::client_insert_many_returning(self, entities).await
            }

            async fn update<'p, T>(&self, entity: &'p T) -> ParsqlResult<u64>
            where
                T: SqlCommand<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
            {
                $crate::crud_ops::client_update(self, entity).await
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

            async fn update_returning_opt<'p, T>(
                &self,
                entity: &'p T,
            ) -> ParsqlResult<Option<T::Result>>
            where
                T: SqlQuery<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
                T::Result: FromRow<Row, Error = ParsqlError> + Send,
            {
                $crate::crud_ops::client_update_returning_opt(self, entity).await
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
                $crate::crud_ops::client_delete(self, entity).await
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
                $crate::crud_ops::client_fetch_optional(self, params).await
            }

            async fn fetch_one_opt<'p, P>(&self, params: &'p P) -> ParsqlResult<Option<P::Result>>
            where
                P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
                P::Result: FromRow<Row, Error = ParsqlError> + Send,
            {
                $crate::crud_ops::client_fetch_optional(self, params).await
            }

            async fn fetch_all<'p, P>(&self, params: &'p P) -> ParsqlResult<Vec<P::Result>>
            where
                P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
                P::Result: FromRow<Row, Error = ParsqlError> + Send,
            {
                $crate::crud_ops::client_fetch_all(self, params).await
            }

            async fn fetch_scalar<'p, P>(&self, params: &'p P) -> ParsqlResult<P::Result>
            where
                P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
                P::Result: for<'a> FromSql<'a> + Send,
            {
                $crate::crud_ops::client_fetch_scalar(self, params).await
            }

            async fn fetch_scalar_opt<'p, P>(&self, params: &'p P) -> ParsqlResult<Option<P::Result>>
            where
                P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
                P::Result: for<'a> FromSql<'a> + Send,
            {
                $crate::crud_ops::client_fetch_scalar_opt(self, params).await
            }

            async fn fetch_scalars<'p, P>(&self, params: &'p P) -> ParsqlResult<Vec<P::Result>>
            where
                P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
                P::Result: for<'a> FromSql<'a> + Send,
            {
                $crate::crud_ops::client_fetch_scalars(self, params).await
            }

            async fn fetch_exists<'p, P>(&self, params: &'p P) -> ParsqlResult<bool>
            where
                P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
            {
                $crate::crud_ops::client_fetch_exists(self, params).await
            }

            async fn filter<'p, Q>(&self, query: &'p Q) -> ParsqlResult<Vec<Q::Result>>
            where
                Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
                Q::Result: FromRow<Row, Error = ParsqlError> + Send,
            {
                $crate::crud_ops::client_filter(self, query).await
            }

            async fn count<'p, Q>(&self, query: &'p Q) -> ParsqlResult<i64>
            where
                Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
            {
                $crate::crud_ops::client_count(self, query).await
            }

            async fn exists<'p, Q>(&self, query: &'p Q) -> ParsqlResult<bool>
            where
                Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
            {
                $crate::crud_ops::client_exists(self, query).await
            }

            async fn select<'p, P, F, R>(&self, params: &'p P, to_model: F) -> ParsqlResult<R>
            where
                P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
                F: FnMut(&Row) -> ParsqlResult<R> + Send,
                R: Send,
            {
                $crate::crud_ops::client_select(self, params, to_model).await
            }

            async fn select_all<'p, P, F, R>(
                &self,
                params: &'p P,
                to_model: F,
            ) -> ParsqlResult<Vec<R>>
            where
                P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
                F: FnMut(&Row) -> ParsqlResult<R> + Send,
                R: Send,
            {
                $crate::crud_ops::client_select_all(self, params, to_model).await
            }
        }
    };
}

pub(crate) use impl_generic_client_crud_ops;

impl_generic_client_crud_ops!(PoolClient);

#[async_trait::async_trait]
impl CrudOps for Pool {
    async fn insert<'p, T>(&self, entity: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    {
        let client = self.get().await.map_err(map_pool_err)?;
        client_insert(&client, entity).await
    }

    async fn exec<'p, T>(&self, command: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    {
        let client = self.get().await.map_err(map_pool_err)?;
        client_execute(&client, command).await
    }

    async fn insert_returning<'p, T, P>(&self, entity: &'p T) -> ParsqlResult<P>
    where
        T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        P: for<'a> FromSql<'a> + Send + Sync,
    {
        let client = self.get().await.map_err(map_pool_err)?;
        client_insert_returning(&client, entity).await
    }

    async fn insert_many<'p, T>(&self, entities: &'p [T]) -> ParsqlResult<u64>
    where
        T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    {
        let client = self.get().await.map_err(map_pool_err)?;
        client_insert_many(&client, entities).await
    }

    async fn insert_many_returning<'p, T, R>(&self, entities: &'p [T]) -> ParsqlResult<Vec<R>>
    where
        T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        R: FromRow<Row, Error = ParsqlError> + Send,
    {
        let client = self.get().await.map_err(map_pool_err)?;
        client_insert_many_returning(&client, entities).await
    }

    async fn update<'p, T>(&self, entity: &'p T) -> ParsqlResult<u64>
    where
        T: SqlCommand<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
    {
        let client = self.get().await.map_err(map_pool_err)?;
        client_update(&client, entity).await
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
        let client = self.get().await.map_err(map_pool_err)?;
        client_update_returning_opt(&client, entity).await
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
        let client = self.get().await.map_err(map_pool_err)?;
        client_delete(&client, entity).await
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
        let client = self.get().await.map_err(map_pool_err)?;
        client_fetch_optional(&client, params).await
    }

    async fn fetch_one_opt<'p, P>(&self, params: &'p P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        P::Result: FromRow<Row, Error = ParsqlError> + Send,
    {
        let client = self.get().await.map_err(map_pool_err)?;
        client_fetch_optional(&client, params).await
    }

    async fn fetch_all<'p, P>(&self, params: &'p P) -> ParsqlResult<Vec<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        P::Result: FromRow<Row, Error = ParsqlError> + Send,
    {
        let client = self.get().await.map_err(map_pool_err)?;
        client_fetch_all(&client, params).await
    }

    async fn fetch_scalar<'p, P>(&self, params: &'p P) -> ParsqlResult<P::Result>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        P::Result: for<'a> FromSql<'a> + Send,
    {
        let client = self.get().await.map_err(map_pool_err)?;
        client_fetch_scalar(&client, params).await
    }

    async fn fetch_scalar_opt<'p, P>(&self, params: &'p P) -> ParsqlResult<Option<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        P::Result: for<'a> FromSql<'a> + Send,
    {
        let client = self.get().await.map_err(map_pool_err)?;
        client_fetch_scalar_opt(&client, params).await
    }

    async fn fetch_scalars<'p, P>(&self, params: &'p P) -> ParsqlResult<Vec<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        P::Result: for<'a> FromSql<'a> + Send,
    {
        let client = self.get().await.map_err(map_pool_err)?;
        client_fetch_scalars(&client, params).await
    }

    async fn fetch_exists<'p, P>(&self, params: &'p P) -> ParsqlResult<bool>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    {
        let client = self.get().await.map_err(map_pool_err)?;
        client_fetch_exists(&client, params).await
    }

    async fn filter<'p, Q>(&self, query: &'p Q) -> ParsqlResult<Vec<Q::Result>>
    where
        Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
        Q::Result: FromRow<Row, Error = ParsqlError> + Send,
    {
        let client = self.get().await.map_err(map_pool_err)?;
        client_filter(&client, query).await
    }

    async fn count<'p, Q>(&self, query: &'p Q) -> ParsqlResult<i64>
    where
        Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
    {
        let client = self.get().await.map_err(map_pool_err)?;
        client_count(&client, query).await
    }

    async fn exists<'p, Q>(&self, query: &'p Q) -> ParsqlResult<bool>
    where
        Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
    {
        let client = self.get().await.map_err(map_pool_err)?;
        client_exists(&client, query).await
    }

    async fn select<'p, P, F, R>(&self, params: &'p P, to_model: F) -> ParsqlResult<R>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        F: FnMut(&Row) -> ParsqlResult<R> + Send,
        R: Send,
    {
        let client = self.get().await.map_err(map_pool_err)?;
        client_select(&client, params, to_model).await
    }

    async fn select_all<'p, P, F, R>(&self, params: &'p P, to_model: F) -> ParsqlResult<Vec<R>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        F: FnMut(&Row) -> ParsqlResult<R> + Send,
        R: Send,
    {
        let client = self.get().await.map_err(map_pool_err)?;
        client_select_all(&client, params, to_model).await
    }
}

/// Inserts a record via the connection pool and returns the number of affected rows.
pub async fn insert<'p, T>(pool: &Pool, entity: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::insert(pool, entity).await
}

/// Executes any static SQL command via the connection pool and returns affected rows.
pub async fn exec<'p, T>(pool: &Pool, command: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::exec(pool, command).await
}

/// Inserts a record with `RETURNING` via the connection pool.
pub async fn insert_returning<'p, T, P>(pool: &Pool, entity: &'p T) -> ParsqlResult<P>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P: for<'a> FromSql<'a> + Send + Sync,
{
    CrudOps::insert_returning(pool, entity).await
}

/// Inserts multiple records via the connection pool in chunked multi-row `INSERT` batches.
pub async fn insert_many<'p, T>(pool: &Pool, entities: &'p [T]) -> ParsqlResult<u64>
where
    T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::insert_many(pool, entities).await
}

/// Inserts multiple records via the connection pool in chunked multi-row `INSERT ... RETURNING`
/// batches and decodes all returned rows.
///
/// Requires `#[returning("...")]` on `T`'s `#[derive(Insertable)]`.
pub async fn insert_many_returning<'p, T, R>(pool: &Pool, entities: &'p [T]) -> ParsqlResult<Vec<R>>
where
    T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    R: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::insert_many_returning(pool, entities).await
}

/// Updates records via the connection pool and returns the number of affected rows.
pub async fn update<'p, T>(pool: &Pool, entity: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::update(pool, entity).await
}

/// Updates records with `RETURNING` via the connection pool, returning [`ParsqlError::NotFound`]
/// when zero rows matched.
pub async fn update_returning<'p, T>(pool: &Pool, entity: &'p T) -> ParsqlResult<T::Result>
where
    T: SqlQuery<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
    T::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::update_returning(pool, entity).await
}

/// Updates records with `RETURNING` via the connection pool (`Ok(None)` when zero rows matched).
pub async fn update_returning_opt<'p, T>(
    pool: &Pool,
    entity: &'p T,
) -> ParsqlResult<Option<T::Result>>
where
    T: SqlQuery<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
    T::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::update_returning_opt(pool, entity).await
}

/// Updates records via the connection pool, returning [`ParsqlError::Conflict`] when zero rows matched.
pub async fn update_optimistic<'p, T>(pool: &Pool, entity: &'p T) -> ParsqlResult<()>
where
    T: SqlCommand<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::update_optimistic(pool, entity).await
}

/// Deletes records via the connection pool and returns the number of affected rows.
pub async fn delete<'p, T>(pool: &Pool, entity: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::delete(pool, entity).await
}

/// Fetches a single record via the connection pool, returning [`ParsqlError::NotFound`] if none matched.
pub async fn fetch<'p, P>(pool: &Pool, params: &'p P) -> ParsqlResult<P::Result>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::fetch(pool, params).await
}

/// Fetches an optional single record via the connection pool.
pub async fn fetch_optional<'p, P>(
    pool: &Pool,
    params: &'p P,
) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::fetch_optional(pool, params).await
}

/// Alias for [`fetch_optional`], matching [`fetch_scalar_opt`].
pub async fn fetch_one_opt<'p, P>(
    pool: &Pool,
    params: &'p P,
) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::fetch_one_opt(pool, params).await
}

/// Fetches all matching records via the connection pool.
pub async fn fetch_all<'p, P>(pool: &Pool, params: &'p P) -> ParsqlResult<Vec<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::fetch_all(pool, params).await
}

/// Executes a static query via the connection pool and decodes the first column of the first row
/// as `P::Result`.
pub async fn fetch_scalar<'p, P>(pool: &Pool, params: &'p P) -> ParsqlResult<P::Result>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: for<'a> FromSql<'a> + Send,
{
    CrudOps::fetch_scalar(pool, params).await
}

/// Executes a static query via the connection pool and decodes an optional scalar (`Ok(None)` if no
/// row matched).
pub async fn fetch_scalar_opt<'p, P>(pool: &Pool, params: &'p P) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: for<'a> FromSql<'a> + Send,
{
    CrudOps::fetch_scalar_opt(pool, params).await
}

/// Executes a static query via the connection pool and decodes the first column of all matching rows
/// into `Vec<P::Result>`.
pub async fn fetch_scalars<'p, P>(pool: &Pool, params: &'p P) -> ParsqlResult<Vec<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: for<'a> FromSql<'a> + Send,
{
    CrudOps::fetch_scalars(pool, params).await
}

/// Executes a static query via the connection pool and returns `true` if at least one row matched.
pub async fn fetch_exists<'p, P>(pool: &Pool, params: &'p P) -> ParsqlResult<bool>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::fetch_exists(pool, params).await
}

/// Executes a runtime dynamic [`DynamicQuery`] via the connection pool.
pub async fn filter<'p, Q>(pool: &Pool, query: &'p Q) -> ParsqlResult<Vec<Q::Result>>
where
    Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
    Q::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::filter(pool, query).await
}

/// Executes a `SELECT COUNT(*)` query derived from [`DynamicQuery`] via the connection pool.
pub async fn count<'p, Q>(pool: &Pool, query: &'p Q) -> ParsqlResult<i64>
where
    Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::count(pool, query).await
}

/// Executes a `SELECT 1 ... LIMIT 1` existence check derived from [`DynamicQuery`] via the connection pool.
pub async fn exists<'p, Q>(pool: &Pool, query: &'p Q) -> ParsqlResult<bool>
where
    Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::exists(pool, query).await
}

/// Executes a static query via the connection pool and maps a single row with `to_model`.
pub async fn select<'p, P, F, R>(pool: &Pool, params: &'p P, to_model: F) -> ParsqlResult<R>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    F: FnMut(&Row) -> ParsqlResult<R> + Send,
    R: Send,
{
    CrudOps::select(pool, params, to_model).await
}

/// Executes a static query via the connection pool and maps all rows with `to_model`.
pub async fn select_all<'p, P, F, R>(
    pool: &Pool,
    params: &'p P,
    to_model: F,
) -> ParsqlResult<Vec<R>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    F: FnMut(&Row) -> ParsqlResult<R> + Send,
    R: Send,
{
    CrudOps::select_all(pool, params, to_model).await
}
