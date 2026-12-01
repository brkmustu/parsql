// `'p` is required in `where T: SqlParams<dyn ToSql + Sync + 'p>` so borrowed `<'a>` entities compile.
#![allow(clippy::needless_lifetimes)]

use parsql_core::dialect::Postgres;
use parsql_core::error::{ParsqlError, ParsqlResult};
use parsql_core::traits::{
    DynamicQuery, FromRow, SqlCommand, SqlInsert, SqlParams, SqlQuery, UpdateParams,
};
use tokio_postgres::{
    types::{FromSql, ToSql},
    Client, Row,
};

use crate::traits::CrudOps;

pub(crate) const PG_MAX_BATCH_PARAMS: usize = 65_000;

pub(crate) fn map_pg_err(err: tokio_postgres::Error) -> ParsqlError {
    if let Some(db) = err.as_db_error() {
        ParsqlError::from_pg_sqlstate(db.code().code(), db.constraint(), err.to_string())
    } else {
        ParsqlError::Database(err.to_string())
    }
}

pub(crate) fn decode_first_col<S: for<'a> FromSql<'a>>(row: &Row) -> ParsqlResult<S> {
    row.try_get::<_, S>(0)
        .map_err(|e| ParsqlError::ColumnDecode {
            column: "0".to_string(),
            message: e.to_string(),
        })
}

pub(crate) fn collect_pg_batch_params<'p, T>(
    chunk: &'p [T],
    col_count: usize,
) -> ParsqlResult<parsql_core::traits::ParamBatch<'p, dyn ToSql + Sync + 'p>>
where
    T: SqlParams<dyn ToSql + Sync + 'p>,
{
    let mut params = parsql_core::traits::ParamBatch::with_capacity(chunk.len() * col_count);
    for entity in chunk {
        entity.write_params(&mut params)?;
    }
    Ok(params)
}

pub(crate) fn require_returning_sql<T: SqlInsert<Postgres>>() -> ParsqlResult<&'static str> {
    T::RETURNING_SQL.ok_or_else(|| {
        ParsqlError::InvalidQuery(
            "insert_many_returning requires #[returning(\"...\")] on #[derive(Insertable)]"
                .to_string(),
        )
    })
}

#[macro_export]
#[doc(hidden)]
macro_rules! __impl_tokio_pg_crud_ops {
    ($target:ty) => {
        #[async_trait::async_trait]
        impl CrudOps for $target {
            async fn insert<'p, T>(&self, entity: &'p T) -> ParsqlResult<u64>
            where
                T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
            {
                <Self as CrudOps>::exec(self, entity).await
            }

            async fn exec<'p, T>(&self, command: &'p T) -> ParsqlResult<u64>
            where
                T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
            {
                let sql = T::SQL;
                parsql_core::trace_sql!(sql, dialect = "postgres");
                let params = command.params()?;
                let refs = params.as_refs();
                tokio_postgres::GenericClient::execute(self, sql, refs.as_slice())
                    .await
                    .map_err($crate::crud_ops::map_pg_err)
            }

            async fn insert_returning<'p, T, P>(&self, entity: &'p T) -> ParsqlResult<P>
            where
                T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
                P: for<'a> FromSql<'a> + Send + Sync,
            {
                let sql = T::SQL;
                parsql_core::trace_sql!(sql, dialect = "postgres");
                let params = entity.params()?;
                let refs = params.as_refs();
                let row = tokio_postgres::GenericClient::query_opt(self, sql, refs.as_slice())
                    .await
                    .map_err($crate::crud_ops::map_pg_err)?
                    .ok_or(ParsqlError::NotFound)?;
                $crate::crud_ops::decode_first_col(&row)
            }

            async fn insert_many<'p, T>(&self, entities: &'p [T]) -> ParsqlResult<u64>
            where
                T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
            {
                if entities.is_empty() {
                    return Ok(0);
                }
                if entities.len() == 1 {
                    return CrudOps::insert(self, &entities[0]).await;
                }

                let col_count = T::COLUMNS.len().max(1);
                let chunk_size = ($crate::crud_ops::PG_MAX_BATCH_PARAMS / col_count).max(1);
                let mut total_affected = 0u64;

                for chunk in entities.chunks(chunk_size) {
                    let sql = parsql_core::query::build_insert_many_sql::<Postgres>(
                        T::TABLE_SQL,
                        T::COLUMNS,
                        chunk.len(),
                        T::ON_CONFLICT_SQL,
                    )?;
                    parsql_core::trace_sql!(&sql, dialect = "postgres", batch_rows = chunk.len());

                    let params = $crate::crud_ops::collect_pg_batch_params(chunk, col_count)?;
                    let refs = params.as_refs();

                    let affected = tokio_postgres::GenericClient::execute(self, &sql, refs.as_slice())
                        .await
                        .map_err($crate::crud_ops::map_pg_err)?;
                    total_affected = total_affected.saturating_add(affected);
                }

                Ok(total_affected)
            }

            async fn insert_many_returning<'p, T, R>(&self, entities: &'p [T]) -> ParsqlResult<Vec<R>>
            where
                T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
                R: FromRow<Row, Error = ParsqlError> + Send,
            {
                let returning_sql = $crate::crud_ops::require_returning_sql::<T>()?;
                if entities.is_empty() {
                    return Ok(Vec::new());
                }

                let col_count = T::COLUMNS.len().max(1);
                let chunk_size = ($crate::crud_ops::PG_MAX_BATCH_PARAMS / col_count).max(1);
                let mut results = Vec::with_capacity(entities.len());

                for chunk in entities.chunks(chunk_size) {
                    let sql = parsql_core::query::build_insert_many_returning_sql::<Postgres>(
                        T::TABLE_SQL,
                        T::COLUMNS,
                        chunk.len(),
                        T::ON_CONFLICT_SQL,
                        returning_sql,
                    )?;
                    parsql_core::trace_sql!(&sql, dialect = "postgres", batch_rows = chunk.len());

                    let params = $crate::crud_ops::collect_pg_batch_params(chunk, col_count)?;
                    let refs = params.as_refs();

                    let rows = tokio_postgres::GenericClient::query(self, &sql, refs.as_slice())
                        .await
                        .map_err($crate::crud_ops::map_pg_err)?;
                    for row in &rows {
                        results.push(R::from_row(row)?);
                    }
                }

                Ok(results)
            }

            async fn update<'p, T>(&self, entity: &'p T) -> ParsqlResult<u64>
            where
                T: SqlCommand<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
            {
                let sql = T::SQL;
                parsql_core::trace_sql!(sql, dialect = "postgres");
                let params = entity.params()?;
                let refs = params.as_refs();
                tokio_postgres::GenericClient::execute(self, sql, refs.as_slice())
                    .await
                    .map_err($crate::crud_ops::map_pg_err)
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
                let sql = T::SQL;
                parsql_core::trace_sql!(sql, dialect = "postgres");
                let params = entity.params()?;
                let refs = params.as_refs();
                let row = tokio_postgres::GenericClient::query_opt(self, sql, refs.as_slice())
                    .await
                    .map_err($crate::crud_ops::map_pg_err)?;
                row.map(|r| T::Result::from_row(&r)).transpose()
            }

            async fn update_optimistic<'p, T>(&self, entity: &'p T) -> ParsqlResult<()>
            where
                T: SqlCommand<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
            {
                let affected = <Self as CrudOps>::update(self, entity).await?;
                ParsqlError::require_affected(
                    affected,
                    "optimistic lock conflict: row version mismatch or row not found",
                )
            }

            async fn delete<'p, T>(&self, entity: &'p T) -> ParsqlResult<u64>
            where
                T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
            {
                <Self as CrudOps>::exec(self, entity).await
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
                let sql = P::SQL;
                parsql_core::trace_sql!(sql, dialect = "postgres");
                let query_params = params.params()?;
                let refs = query_params.as_refs();
                let row = tokio_postgres::GenericClient::query_opt(self, sql, refs.as_slice())
                    .await
                    .map_err($crate::crud_ops::map_pg_err)?;
                row.map(|r| P::Result::from_row(&r)).transpose()
            }

            async fn fetch_one_opt<'p, P>(&self, params: &'p P) -> ParsqlResult<Option<P::Result>>
            where
                P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
                P::Result: FromRow<Row, Error = ParsqlError> + Send,
            {
                self.fetch_optional(params).await
            }

            async fn fetch_all<'p, P>(&self, params: &'p P) -> ParsqlResult<Vec<P::Result>>
            where
                P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
                P::Result: FromRow<Row, Error = ParsqlError> + Send,
            {
                let sql = P::SQL;
                parsql_core::trace_sql!(sql, dialect = "postgres");
                let query_params = params.params()?;
                let refs = query_params.as_refs();
                let rows = tokio_postgres::GenericClient::query(self, sql, refs.as_slice())
                    .await
                    .map_err($crate::crud_ops::map_pg_err)?;
                rows.iter().map(P::Result::from_row).collect()
            }

            async fn fetch_scalar<'p, P>(&self, params: &'p P) -> ParsqlResult<P::Result>
            where
                P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
                P::Result: for<'a> FromSql<'a> + Send,
            {
                self.fetch_scalar_opt(params)
                    .await?
                    .ok_or(ParsqlError::NotFound)
            }

            async fn fetch_scalar_opt<'p, P>(&self, params: &'p P) -> ParsqlResult<Option<P::Result>>
            where
                P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
                P::Result: for<'a> FromSql<'a> + Send,
            {
                let sql = P::SQL;
                parsql_core::trace_sql!(sql, dialect = "postgres");
                let query_params = params.params()?;
                let refs = query_params.as_refs();
                let row = tokio_postgres::GenericClient::query_opt(self, sql, refs.as_slice())
                    .await
                    .map_err($crate::crud_ops::map_pg_err)?;
                row.as_ref().map($crate::crud_ops::decode_first_col).transpose()
            }

            async fn fetch_scalars<'p, P>(&self, params: &'p P) -> ParsqlResult<Vec<P::Result>>
            where
                P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
                P::Result: for<'a> FromSql<'a> + Send,
            {
                let sql = P::SQL;
                parsql_core::trace_sql!(sql, dialect = "postgres");
                let query_params = params.params()?;
                let refs = query_params.as_refs();
                let rows = tokio_postgres::GenericClient::query(self, sql, refs.as_slice())
                    .await
                    .map_err($crate::crud_ops::map_pg_err)?;
                rows.iter().map($crate::crud_ops::decode_first_col).collect()
            }

            async fn fetch_exists<'p, P>(&self, params: &'p P) -> ParsqlResult<bool>
            where
                P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
            {
                let sql = P::SQL;
                parsql_core::trace_sql!(sql, dialect = "postgres");
                let query_params = params.params()?;
                let refs = query_params.as_refs();
                let row = tokio_postgres::GenericClient::query_opt(self, sql, refs.as_slice())
                    .await
                    .map_err($crate::crud_ops::map_pg_err)?;
                Ok(row.is_some())
            }

            async fn filter<'p, Q>(&self, query: &'p Q) -> ParsqlResult<Vec<Q::Result>>
            where
                Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
                Q::Result: FromRow<Row, Error = ParsqlError> + Send,
            {
                let (sql, params) = query.build_query()?;
                parsql_core::trace_sql!(&sql, dialect = "postgres");
                let rows = tokio_postgres::GenericClient::query(self, &sql, &params)
                    .await
                    .map_err($crate::crud_ops::map_pg_err)?;
                rows.iter().map(Q::Result::from_row).collect()
            }

            async fn count<'p, Q>(&self, query: &'p Q) -> ParsqlResult<i64>
            where
                Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
            {
                let (sql, params) = query.build_count_query()?;
                parsql_core::trace_sql!(&sql, dialect = "postgres");
                let row = tokio_postgres::GenericClient::query_opt(self, &sql, &params)
                    .await
                    .map_err($crate::crud_ops::map_pg_err)?
                    .ok_or(ParsqlError::NotFound)?;
                $crate::crud_ops::decode_first_col(&row)
            }

            async fn exists<'p, Q>(&self, query: &'p Q) -> ParsqlResult<bool>
            where
                Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
            {
                let (sql, params) = query.build_exists_query()?;
                parsql_core::trace_sql!(&sql, dialect = "postgres");
                let row = tokio_postgres::GenericClient::query_opt(self, &sql, &params)
                    .await
                    .map_err($crate::crud_ops::map_pg_err)?;
                Ok(row.is_some())
            }

            async fn select<'p, P, F, R>(&self, params: &'p P, mut to_model: F) -> ParsqlResult<R>
            where
                P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
                F: FnMut(&Row) -> ParsqlResult<R> + Send,
                R: Send,
            {
                let sql = P::SQL;
                parsql_core::trace_sql!(sql, dialect = "postgres");
                let query_params = params.params()?;
                let refs = query_params.as_refs();
                let row = tokio_postgres::GenericClient::query_opt(self, sql, refs.as_slice())
                    .await
                    .map_err($crate::crud_ops::map_pg_err)?
                    .ok_or(ParsqlError::NotFound)?;
                to_model(&row)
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
                let sql = P::SQL;
                parsql_core::trace_sql!(sql, dialect = "postgres");
                let query_params = params.params()?;
                let refs = query_params.as_refs();
                let rows = tokio_postgres::GenericClient::query(self, sql, refs.as_slice())
                    .await
                    .map_err($crate::crud_ops::map_pg_err)?;
                rows.iter().map(to_model).collect()
            }
        }
    };
}

__impl_tokio_pg_crud_ops!(Client);

/// Inserts a record and returns the number of affected rows.
pub async fn insert<'p, T>(client: &Client, entity: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::insert(client, entity).await
}

/// Executes any static SQL command (`sql_exec!`, `INSERT`, `UPDATE`, `DELETE`) and returns
/// the number of affected rows.
pub async fn exec<'p, T>(client: &Client, command: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::exec(client, command).await
}

/// Inserts a record with `RETURNING` and decodes the first returned column.
pub async fn insert_returning<'p, T, P>(client: &Client, entity: &'p T) -> ParsqlResult<P>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P: for<'a> FromSql<'a> + Send + Sync,
{
    CrudOps::insert_returning(client, entity).await
}

/// Inserts multiple records in chunked multi-row `INSERT` batches.
pub async fn insert_many<'p, T>(client: &Client, entities: &'p [T]) -> ParsqlResult<u64>
where
    T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::insert_many(client, entities).await
}

/// Inserts multiple records in chunked multi-row `INSERT ... RETURNING` batches and decodes all
/// returned rows.
///
/// Requires `#[returning("...")]` on `T`'s `#[derive(Insertable)]`.
pub async fn insert_many_returning<'p, T, R>(
    client: &Client,
    entities: &'p [T],
) -> ParsqlResult<Vec<R>>
where
    T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    R: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::insert_many_returning(client, entities).await
}

/// Updates records and returns the number of affected rows.
pub async fn update<'p, T>(client: &Client, entity: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::update(client, entity).await
}

/// Updates records with `RETURNING` and decodes the returned row, returning
/// [`ParsqlError::NotFound`] if zero rows matched.
pub async fn update_returning<'p, T>(client: &Client, entity: &'p T) -> ParsqlResult<T::Result>
where
    T: SqlQuery<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
    T::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::update_returning(client, entity).await
}

/// Updates records with `RETURNING` and decodes an optional returned row (`Ok(None)` if zero rows
/// matched).
pub async fn update_returning_opt<'p, T>(
    client: &Client,
    entity: &'p T,
) -> ParsqlResult<Option<T::Result>>
where
    T: SqlQuery<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
    T::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::update_returning_opt(client, entity).await
}

/// Updates records and returns [`ParsqlError::Conflict`] when zero rows matched (optimistic lock).
pub async fn update_optimistic<'p, T>(client: &Client, entity: &'p T) -> ParsqlResult<()>
where
    T: SqlCommand<Postgres> + UpdateParams<dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::update_optimistic(client, entity).await
}

/// Deletes records and returns the number of affected rows.
pub async fn delete<'p, T>(client: &Client, entity: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::delete(client, entity).await
}

/// Fetches a single record, returning [`ParsqlError::NotFound`] if none matched.
pub async fn fetch<'p, P>(client: &Client, params: &'p P) -> ParsqlResult<P::Result>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::fetch(client, params).await
}

/// Fetches an optional single record (`Ok(None)` if no row matched).
pub async fn fetch_optional<'p, P>(
    client: &Client,
    params: &'p P,
) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::fetch_optional(client, params).await
}

/// Alias for [`fetch_optional`], matching [`fetch_scalar_opt`].
pub async fn fetch_one_opt<'p, P>(
    client: &Client,
    params: &'p P,
) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::fetch_one_opt(client, params).await
}

/// Fetches all matching records.
pub async fn fetch_all<'p, P>(client: &Client, params: &'p P) -> ParsqlResult<Vec<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::fetch_all(client, params).await
}

/// Executes a static query and decodes the first column of the first row as `P::Result`.
pub async fn fetch_scalar<'p, P>(client: &Client, params: &'p P) -> ParsqlResult<P::Result>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: for<'a> FromSql<'a> + Send,
{
    CrudOps::fetch_scalar(client, params).await
}

/// Executes a static query and decodes an optional scalar (`Ok(None)` if no row matched).
pub async fn fetch_scalar_opt<'p, P>(
    client: &Client,
    params: &'p P,
) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: for<'a> FromSql<'a> + Send,
{
    CrudOps::fetch_scalar_opt(client, params).await
}

/// Executes a static query and decodes the first column of all matching rows into `Vec<P::Result>`.
pub async fn fetch_scalars<'p, P>(client: &Client, params: &'p P) -> ParsqlResult<Vec<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    P::Result: for<'a> FromSql<'a> + Send,
{
    CrudOps::fetch_scalars(client, params).await
}

/// Executes a static query and returns `true` if at least one row matched.
pub async fn fetch_exists<'p, P>(client: &Client, params: &'p P) -> ParsqlResult<bool>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::fetch_exists(client, params).await
}

/// Executes a runtime dynamic [`DynamicQuery`] (`#[derive(Filterable)]`).
pub async fn filter<'p, Q>(client: &Client, query: &'p Q) -> ParsqlResult<Vec<Q::Result>>
where
    Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
    Q::Result: FromRow<Row, Error = ParsqlError> + Send,
{
    CrudOps::filter(client, query).await
}

/// Executes a `SELECT COUNT(*)` query derived from [`DynamicQuery`].
pub async fn count<'p, Q>(client: &Client, query: &'p Q) -> ParsqlResult<i64>
where
    Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::count(client, query).await
}

/// Executes a `SELECT 1 ... LIMIT 1` existence check derived from [`DynamicQuery`].
pub async fn exists<'p, Q>(client: &Client, query: &'p Q) -> ParsqlResult<bool>
where
    Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
{
    CrudOps::exists(client, query).await
}

/// Executes a static query and maps a single row with `to_model`.
pub async fn select<'p, P, F, R>(client: &Client, params: &'p P, to_model: F) -> ParsqlResult<R>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    F: FnMut(&Row) -> ParsqlResult<R> + Send,
    R: Send,
{
    CrudOps::select(client, params, to_model).await
}

/// Executes a static query and maps all rows with `to_model`.
pub async fn select_all<'p, P, F, R>(
    client: &Client,
    params: &'p P,
    to_model: F,
) -> ParsqlResult<Vec<R>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    F: FnMut(&Row) -> ParsqlResult<R> + Send,
    R: Send,
{
    CrudOps::select_all(client, params, to_model).await
}
