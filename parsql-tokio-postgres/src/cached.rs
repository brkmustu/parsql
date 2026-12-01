// `'p` is required in `where T: SqlParams<dyn ToSql + Sync + 'p>` so borrowed `<'a>` entities compile.
#![allow(clippy::needless_lifetimes)]

use std::collections::HashMap;
use std::fmt;
use std::sync::{Mutex, PoisonError};

use parsql_core::dialect::Postgres;
use parsql_core::error::{ParsqlError, ParsqlResult};
use parsql_core::traits::{
    DynamicQuery, FromRow, SqlCommand, SqlInsert, SqlParams, SqlQuery, UpdateParams,
};
use tokio_postgres::{
    types::{FromSql, ToSql},
    Client, Row, Statement, Transaction,
};

use crate::crud_ops::{
    collect_pg_batch_params, decode_first_col, map_pg_err, require_returning_sql,
    PG_MAX_BATCH_PARAMS,
};
use crate::traits::CrudOps;

/// Wrapper around [`tokio_postgres::Client`] that caches prepared [`Statement`]s keyed by
/// static SQL string (`&'static str`).
///
/// Static query and command operations (`SqlQuery`, `SqlCommand`, `SqlInsert`) prepare each
/// distinct SQL string at most once per `CachedClient` (until [`CachedClient::clear_cache`])
/// and reuse the cached [`Statement`] across subsequent executions. Dynamic queries
/// (`Filterable`, multi-row `insert_many`) and [`CachedClient::transaction`] delegate cleanly
/// to the inner [`Client`].
pub struct CachedClient {
    client: Client,
    statements: Mutex<HashMap<&'static str, Statement>>,
}

impl fmt::Debug for CachedClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CachedClient")
            .field("cached_statements", &self.cache_len())
            .finish_non_exhaustive()
    }
}

impl From<Client> for CachedClient {
    fn from(client: Client) -> Self {
        Self::new(client)
    }
}

impl CachedClient {
    /// Creates a new [`CachedClient`] wrapping `client` with an empty prepared statement cache.
    #[must_use]
    pub fn new(client: Client) -> Self {
        Self {
            client,
            statements: Mutex::new(HashMap::new()),
        }
    }

    /// Returns a shared reference to the underlying [`tokio_postgres::Client`].
    #[must_use]
    pub fn client(&self) -> &Client {
        &self.client
    }

    /// Returns a mutable reference to the underlying [`tokio_postgres::Client`].
    #[must_use]
    pub fn client_mut(&mut self) -> &mut Client {
        &mut self.client
    }

    /// Consumes the [`CachedClient`] and returns the inner [`tokio_postgres::Client`].
    #[must_use]
    pub fn into_inner(self) -> Client {
        self.client
    }

    /// Begins a new `tokio-postgres` transaction on the underlying [`Client`].
    pub async fn transaction(&mut self) -> ParsqlResult<Transaction<'_>> {
        self.client.transaction().await.map_err(map_pg_err)
    }

    /// Returns the number of prepared statements currently stored in the cache.
    #[must_use]
    pub fn cache_len(&self) -> usize {
        let guard = self.statements.lock().unwrap_or_else(PoisonError::into_inner);
        guard.len()
    }

    /// Returns `true` if no prepared statements are currently cached.
    #[must_use]
    pub fn is_cache_empty(&self) -> bool {
        self.cache_len() == 0
    }

    /// Returns `true` if `sql` has a cached prepared statement.
    #[must_use]
    pub fn contains_cached(&self, sql: &str) -> bool {
        let guard = self.statements.lock().unwrap_or_else(PoisonError::into_inner);
        guard.contains_key(sql)
    }

    /// Clears all cached prepared statements.
    pub fn clear_cache(&self) {
        let mut guard = self.statements.lock().unwrap_or_else(PoisonError::into_inner);
        guard.clear();
    }

    /// Returns a cached [`Statement`] for `sql`, preparing and caching it on first use.
    ///
    /// The internal mutex is never held across `.await` points.
    pub async fn prepare_cached(&self, sql: &'static str) -> ParsqlResult<Statement> {
        {
            let guard = self.statements.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(stmt) = guard.get(sql) {
                return Ok(stmt.clone());
            }
        }

        let stmt = self.client.prepare(sql).await.map_err(map_pg_err)?;

        {
            let mut guard = self.statements.lock().unwrap_or_else(PoisonError::into_inner);
            guard.insert(sql, stmt.clone());
        }

        Ok(stmt)
    }
}

#[async_trait::async_trait]
impl CrudOps for CachedClient {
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
        let stmt = self.prepare_cached(sql).await?;
        let params = command.params()?;
        let refs = params.as_refs();
        self.client
            .execute(&stmt, refs.as_slice())
            .await
            .map_err(map_pg_err)
    }

    async fn insert_returning<'p, T, P>(&self, entity: &'p T) -> ParsqlResult<P>
    where
        T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        P: for<'a> FromSql<'a> + Send + Sync,
    {
        let sql = T::SQL;
        parsql_core::trace_sql!(sql, dialect = "postgres");
        let stmt = self.prepare_cached(sql).await?;
        let params = entity.params()?;
        let refs = params.as_refs();
        let row = self
            .client
            .query_opt(&stmt, refs.as_slice())
            .await
            .map_err(map_pg_err)?
            .ok_or(ParsqlError::NotFound)?;
        decode_first_col(&row)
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
        let chunk_size = (PG_MAX_BATCH_PARAMS / col_count).max(1);
        let mut total_affected = 0u64;

        for chunk in entities.chunks(chunk_size) {
            let sql = parsql_core::query::build_insert_many_sql::<Postgres>(
                T::TABLE_SQL,
                T::COLUMNS,
                chunk.len(),
                T::ON_CONFLICT_SQL,
            )?;
            parsql_core::trace_sql!(&sql, dialect = "postgres", batch_rows = chunk.len());

            let params = collect_pg_batch_params(chunk, col_count)?;
            let refs = params.as_refs();

            let affected = self
                .client
                .execute(&sql, refs.as_slice())
                .await
                .map_err(map_pg_err)?;
            total_affected = total_affected.saturating_add(affected);
        }

        Ok(total_affected)
    }

    async fn insert_many_returning<'p, T, R>(&self, entities: &'p [T]) -> ParsqlResult<Vec<R>>
    where
        T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        R: FromRow<Row, Error = ParsqlError> + Send,
    {
        let returning_sql = require_returning_sql::<T>()?;
        if entities.is_empty() {
            return Ok(Vec::new());
        }

        let col_count = T::COLUMNS.len().max(1);
        let chunk_size = (PG_MAX_BATCH_PARAMS / col_count).max(1);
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

            let params = collect_pg_batch_params(chunk, col_count)?;
            let refs = params.as_refs();

            let rows = self
                .client
                .query(&sql, refs.as_slice())
                .await
                .map_err(map_pg_err)?;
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
        let stmt = self.prepare_cached(sql).await?;
        let params = entity.params()?;
        let refs = params.as_refs();
        self.client
            .execute(&stmt, refs.as_slice())
            .await
            .map_err(map_pg_err)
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
        let stmt = self.prepare_cached(sql).await?;
        let params = entity.params()?;
        let refs = params.as_refs();
        let row = self
            .client
            .query_opt(&stmt, refs.as_slice())
            .await
            .map_err(map_pg_err)?;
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
        let stmt = self.prepare_cached(sql).await?;
        let query_params = params.params()?;
        let refs = query_params.as_refs();
        let row = self
            .client
            .query_opt(&stmt, refs.as_slice())
            .await
            .map_err(map_pg_err)?;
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
        let stmt = self.prepare_cached(sql).await?;
        let query_params = params.params()?;
        let refs = query_params.as_refs();
        let rows = self
            .client
            .query(&stmt, refs.as_slice())
            .await
            .map_err(map_pg_err)?;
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
        let stmt = self.prepare_cached(sql).await?;
        let query_params = params.params()?;
        let refs = query_params.as_refs();
        let row = self
            .client
            .query_opt(&stmt, refs.as_slice())
            .await
            .map_err(map_pg_err)?;
        row.as_ref().map(decode_first_col).transpose()
    }

    async fn fetch_scalars<'p, P>(&self, params: &'p P) -> ParsqlResult<Vec<P::Result>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        P::Result: for<'a> FromSql<'a> + Send,
    {
        let sql = P::SQL;
        parsql_core::trace_sql!(sql, dialect = "postgres");
        let stmt = self.prepare_cached(sql).await?;
        let query_params = params.params()?;
        let refs = query_params.as_refs();
        let rows = self
            .client
            .query(&stmt, refs.as_slice())
            .await
            .map_err(map_pg_err)?;
        rows.iter().map(decode_first_col).collect()
    }

    async fn fetch_exists<'p, P>(&self, params: &'p P) -> ParsqlResult<bool>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
    {
        let sql = P::SQL;
        parsql_core::trace_sql!(sql, dialect = "postgres");
        let stmt = self.prepare_cached(sql).await?;
        let query_params = params.params()?;
        let refs = query_params.as_refs();
        let row = self
            .client
            .query_opt(&stmt, refs.as_slice())
            .await
            .map_err(map_pg_err)?;
        Ok(row.is_some())
    }

    async fn filter<'p, Q>(&self, query: &'p Q) -> ParsqlResult<Vec<Q::Result>>
    where
        Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
        Q::Result: FromRow<Row, Error = ParsqlError> + Send,
    {
        CrudOps::filter(&self.client, query).await
    }

    async fn count<'p, Q>(&self, query: &'p Q) -> ParsqlResult<i64>
    where
        Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
    {
        CrudOps::count(&self.client, query).await
    }

    async fn exists<'p, Q>(&self, query: &'p Q) -> ParsqlResult<bool>
    where
        Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p> + Sync,
    {
        CrudOps::exists(&self.client, query).await
    }

    async fn select<'p, P, F, R>(&self, params: &'p P, mut to_model: F) -> ParsqlResult<R>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        F: FnMut(&Row) -> ParsqlResult<R> + Send,
        R: Send,
    {
        let sql = P::SQL;
        parsql_core::trace_sql!(sql, dialect = "postgres");
        let stmt = self.prepare_cached(sql).await?;
        let query_params = params.params()?;
        let refs = query_params.as_refs();
        let row = self
            .client
            .query_opt(&stmt, refs.as_slice())
            .await
            .map_err(map_pg_err)?
            .ok_or(ParsqlError::NotFound)?;
        to_model(&row)
    }

    async fn select_all<'p, P, F, R>(&self, params: &'p P, to_model: F) -> ParsqlResult<Vec<R>>
    where
        P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p> + Sync,
        F: FnMut(&Row) -> ParsqlResult<R> + Send,
        R: Send,
    {
        let sql = P::SQL;
        parsql_core::trace_sql!(sql, dialect = "postgres");
        let stmt = self.prepare_cached(sql).await?;
        let query_params = params.params()?;
        let refs = query_params.as_refs();
        let rows = self
            .client
            .query(&stmt, refs.as_slice())
            .await
            .map_err(map_pg_err)?;
        rows.iter().map(to_model).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_postgres::{Config, NoTls};

    use super::*;
    use crate::prelude::*;

    #[test]
    fn test_cached_client_implements_crud_ops_send_sync() {
        fn assert_crud_send_sync<T: CrudOps + Send + Sync>() {}
        fn assert_send<F: std::future::Future + Send>(_: F) {}

        assert_crud_send_sync::<CachedClient>();

        async fn check_ops(cached: &mut CachedClient) -> ParsqlResult<()> {
            let _: &Client = cached.client();
            let _: i64 = cached
                .fetch_scalar(&sql_query!("SELECT 1" => i64))
                .await?;
            let _: u64 = cached
                .exec(&sql_exec!("DELETE FROM users WHERE id = :id", id = 1i64))
                .await?;
            let _tx = cached.transaction().await?;
            Ok(())
        }

        let _check = |cached: &mut CachedClient| {
            assert_send(check_ops(cached));
        };
    }

    #[tokio::test]
    async fn test_cached_client_prepare_cache_hit_and_clear() {
        let parse_count = Arc::new(AtomicUsize::new(0));
        let parse_count_srv = Arc::clone(&parse_count);

        let (client_io, mut server_io) = tokio::io::duplex(4096);

        let server_task = tokio::spawn(async move {
            // 1. Read startup message: 4-byte length + body
            let Ok(startup_len) = server_io.read_i32().await else {
                return;
            };
            let body_len = usize::try_from(startup_len.saturating_sub(4)).unwrap_or(0);
            let mut startup_body = vec![0u8; body_len];
            if server_io.read_exact(&mut startup_body).await.is_err() {
                return;
            }

            // Send AuthenticationOk ('R', len=8, 0) + ReadyForQuery ('Z', len=5, 'I')
            let mut hello = Vec::new();
            hello.extend_from_slice(&[b'R', 0, 0, 0, 8, 0, 0, 0, 0]);
            hello.extend_from_slice(&[b'Z', 0, 0, 0, 5, b'I']);
            if server_io.write_all(&hello).await.is_err() {
                return;
            }

            // 2. Extended query / close loop
            while let Ok(tag) = server_io.read_u8().await {
                if tag == b'X' {
                    break;
                }
                let Ok(msg_len) = server_io.read_i32().await else {
                    break;
                };
                let payload_len = usize::try_from(msg_len.saturating_sub(4)).unwrap_or(0);
                let mut payload = vec![0u8; payload_len];
                if server_io.read_exact(&mut payload).await.is_err() {
                    break;
                }

                match tag {
                    b'P' => {
                        parse_count_srv.fetch_add(1, Ordering::SeqCst);
                        // ParseComplete ('1', len=4)
                        let _ = server_io.write_all(&[b'1', 0, 0, 0, 4]).await;
                    }
                    b'D' => {
                        // ParameterDescription ('t', len=6, count=0) + NoData ('n', len=4)
                        let _ = server_io
                            .write_all(&[b't', 0, 0, 0, 6, 0, 0, b'n', 0, 0, 0, 4])
                            .await;
                    }
                    b'C' => {
                        // CloseComplete ('3', len=4)
                        let _ = server_io.write_all(&[b'3', 0, 0, 0, 4]).await;
                    }
                    b'S' => {
                        // ReadyForQuery ('Z', len=5, 'I')
                        let _ = server_io.write_all(&[b'Z', 0, 0, 0, 5, b'I']).await;
                    }
                    _ => {}
                }
            }
        });

        let (client, connection) = Config::new()
            .user("postgres")
            .connect_raw(client_io, NoTls)
            .await
            .expect("connect_raw");
        let conn_task = tokio::spawn(async move {
            let _ = connection.await;
        });

        let cached = CachedClient::new(client);
        assert!(cached.is_cache_empty());
        assert_eq!(cached.cache_len(), 0);

        // First prepare -> cache miss (Parse #1)
        let _s1 = cached.prepare_cached("SELECT 1").await.unwrap();
        assert_eq!(parse_count.load(Ordering::SeqCst), 1);
        assert_eq!(cached.cache_len(), 1);
        assert!(!cached.is_cache_empty());
        assert!(cached.contains_cached("SELECT 1"));

        // Second prepare of same SQL -> cache hit (Parse stays 1)
        let _s1_again = cached.prepare_cached("SELECT 1").await.unwrap();
        assert_eq!(parse_count.load(Ordering::SeqCst), 1);
        assert_eq!(cached.cache_len(), 1);

        // Different SQL -> cache miss (Parse #2)
        let _s2 = cached.prepare_cached("SELECT 2").await.unwrap();
        assert_eq!(parse_count.load(Ordering::SeqCst), 2);
        assert_eq!(cached.cache_len(), 2);

        // Clear cache and re-prepare -> cache miss (Parse #3)
        cached.clear_cache();
        assert!(cached.is_cache_empty());
        assert_eq!(cached.cache_len(), 0);
        assert!(!cached.contains_cached("SELECT 1"));

        let _s1_after_clear = cached.prepare_cached("SELECT 1").await.unwrap();
        assert_eq!(parse_count.load(Ordering::SeqCst), 3);
        assert_eq!(cached.cache_len(), 1);

        let inner = cached.into_inner();
        drop(inner);
        let _ = conn_task.await;
        let _ = server_task.await;
    }
}
