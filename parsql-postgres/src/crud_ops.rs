// `'p` is required in `where T: SqlParams<dyn ToSql + Sync + 'p>` so borrowed `<'a>` entities compile.
#![allow(clippy::needless_lifetimes)]

use parsql_core::dialect::Postgres;
use parsql_core::error::{ParsqlError, ParsqlResult};
use parsql_core::query::{build_insert_many_returning_sql, build_insert_many_sql};
use parsql_core::trace_sql;
use parsql_core::traits::{
    DynamicQuery, FromRow, ParamBatch, SqlCommand, SqlInsert, SqlParams, SqlQuery, UpdateParams,
};
use postgres::{
    types::{FromSql, ToSql},
    Client, GenericClient, Row,
};

use crate::traits::CrudOps;

const PG_MAX_BATCH_PARAMS: usize = 65_000;

pub(crate) fn map_pg_err(err: postgres::Error) -> ParsqlError {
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

pub(crate) fn exec_insert<'p, C: GenericClient, T>(
    conn: &mut C,
    entity: &'p T,
) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
{
    exec_execute(conn, entity)
}

pub(crate) fn exec_execute<'p, C: GenericClient, T>(
    conn: &mut C,
    command: &'p T,
) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
{
    let sql = T::SQL;
    trace_sql!(sql, dialect = "postgres");
    let params = command.params()?;
    let refs = params.as_refs();
    conn.execute(sql, refs.as_slice()).map_err(map_pg_err)
}

pub(crate) fn exec_insert_returning<'p, C: GenericClient, T, P>(
    conn: &mut C,
    entity: &'p T,
) -> ParsqlResult<P>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    P: for<'a> FromSql<'a> + Send + Sync,
{
    let sql = T::SQL;
    trace_sql!(sql, dialect = "postgres");
    let params = entity.params()?;
    let refs = params.as_refs();
    let row = conn
        .query_opt(sql, refs.as_slice())
        .map_err(map_pg_err)?
        .ok_or(ParsqlError::NotFound)?;
    decode_first_col(&row)
}

pub(crate) fn collect_pg_batch_params<'p, T>(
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

pub(crate) fn exec_insert_many<'p, C: GenericClient, T>(
    conn: &mut C,
    entities: &'p [T],
) -> ParsqlResult<u64>
where
    T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
{
    if entities.is_empty() {
        return Ok(0);
    }
    if entities.len() == 1 {
        return exec_insert(conn, &entities[0]);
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

        let affected = conn.execute(&sql, refs.as_slice()).map_err(map_pg_err)?;
        total_affected = total_affected.saturating_add(affected);
    }

    Ok(total_affected)
}

pub(crate) fn exec_insert_many_returning<'p, C: GenericClient, T, R>(
    conn: &mut C,
    entities: &'p [T],
) -> ParsqlResult<Vec<R>>
where
    T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    R: FromRow<Row, Error = ParsqlError>,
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

        let rows = conn.query(&sql, refs.as_slice()).map_err(map_pg_err)?;
        for row in &rows {
            results.push(R::from_row(row)?);
        }
    }

    Ok(results)
}

pub(crate) fn exec_update<'p, C: GenericClient, T>(
    conn: &mut C,
    entity: &'p T,
) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + UpdateParams<dyn ToSql + Sync + 'p>,
{
    let sql = T::SQL;
    trace_sql!(sql, dialect = "postgres");
    let params = entity.params()?;
    let refs = params.as_refs();
    conn.execute(sql, refs.as_slice()).map_err(map_pg_err)
}

pub(crate) fn exec_update_returning_opt<'p, C: GenericClient, T>(
    conn: &mut C,
    entity: &'p T,
) -> ParsqlResult<Option<T::Result>>
where
    T: SqlQuery<Postgres> + UpdateParams<dyn ToSql + Sync + 'p>,
    T::Result: FromRow<Row, Error = ParsqlError>,
{
    let sql = T::SQL;
    trace_sql!(sql, dialect = "postgres");
    let params = entity.params()?;
    let refs = params.as_refs();
    let row = conn
        .query_opt(sql, refs.as_slice())
        .map_err(map_pg_err)?;
    row.map(|r| T::Result::from_row(&r)).transpose()
}

pub(crate) fn exec_delete<'p, C: GenericClient, T>(
    conn: &mut C,
    entity: &'p T,
) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
{
    exec_execute(conn, entity)
}

pub(crate) fn exec_fetch_optional<'p, C: GenericClient, P>(
    conn: &mut C,
    params: &'p P,
) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    P::Result: FromRow<Row, Error = ParsqlError>,
{
    let sql = P::SQL;
    trace_sql!(sql, dialect = "postgres");
    let query_params = params.params()?;
    let refs = query_params.as_refs();
    let row = conn
        .query_opt(sql, refs.as_slice())
        .map_err(map_pg_err)?;
    row.map(|r| P::Result::from_row(&r)).transpose()
}

pub(crate) fn exec_fetch_all<'p, C: GenericClient, P>(
    conn: &mut C,
    params: &'p P,
) -> ParsqlResult<Vec<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    P::Result: FromRow<Row, Error = ParsqlError>,
{
    let sql = P::SQL;
    trace_sql!(sql, dialect = "postgres");
    let query_params = params.params()?;
    let refs = query_params.as_refs();
    let rows = conn.query(sql, refs.as_slice()).map_err(map_pg_err)?;
    rows.iter().map(P::Result::from_row).collect()
}

pub(crate) fn exec_fetch_scalar<'p, C: GenericClient, P>(
    conn: &mut C,
    params: &'p P,
) -> ParsqlResult<P::Result>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    P::Result: for<'a> FromSql<'a>,
{
    exec_fetch_scalar_opt(conn, params)?.ok_or(ParsqlError::NotFound)
}

pub(crate) fn exec_fetch_scalar_opt<'p, C: GenericClient, P>(
    conn: &mut C,
    params: &'p P,
) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    P::Result: for<'a> FromSql<'a>,
{
    let sql = P::SQL;
    trace_sql!(sql, dialect = "postgres");
    let query_params = params.params()?;
    let refs = query_params.as_refs();
    let row = conn
        .query_opt(sql, refs.as_slice())
        .map_err(map_pg_err)?;
    row.as_ref().map(decode_first_col).transpose()
}

pub(crate) fn exec_fetch_scalars<'p, C: GenericClient, P>(
    conn: &mut C,
    params: &'p P,
) -> ParsqlResult<Vec<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    P::Result: for<'a> FromSql<'a>,
{
    let sql = P::SQL;
    trace_sql!(sql, dialect = "postgres");
    let query_params = params.params()?;
    let refs = query_params.as_refs();
    let rows = conn.query(sql, refs.as_slice()).map_err(map_pg_err)?;
    rows.iter().map(decode_first_col).collect()
}

pub(crate) fn exec_fetch_exists<'p, C: GenericClient, P>(
    conn: &mut C,
    params: &'p P,
) -> ParsqlResult<bool>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
{
    let sql = P::SQL;
    trace_sql!(sql, dialect = "postgres");
    let query_params = params.params()?;
    let refs = query_params.as_refs();
    let row = conn
        .query_opt(sql, refs.as_slice())
        .map_err(map_pg_err)?;
    Ok(row.is_some())
}

pub(crate) fn exec_filter<'p, C: GenericClient, Q>(
    conn: &mut C,
    query: &'p Q,
) -> ParsqlResult<Vec<Q::Result>>
where
    Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p>,
    Q::Result: FromRow<Row, Error = ParsqlError>,
{
    let (sql, params) = query.build_query()?;
    trace_sql!(&sql, dialect = "postgres");
    let rows = conn.query(&sql, &params).map_err(map_pg_err)?;
    rows.iter().map(Q::Result::from_row).collect()
}

pub(crate) fn exec_count<'p, C: GenericClient, Q>(conn: &mut C, query: &'p Q) -> ParsqlResult<i64>
where
    Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p>,
{
    let (sql, params) = query.build_count_query()?;
    trace_sql!(&sql, dialect = "postgres");
    let row = conn
        .query_opt(&sql, &params)
        .map_err(map_pg_err)?
        .ok_or(ParsqlError::NotFound)?;
    decode_first_col(&row)
}

pub(crate) fn exec_exists<'p, C: GenericClient, Q>(
    conn: &mut C,
    query: &'p Q,
) -> ParsqlResult<bool>
where
    Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p>,
{
    let (sql, params) = query.build_exists_query()?;
    trace_sql!(&sql, dialect = "postgres");
    let row = conn.query_opt(&sql, &params).map_err(map_pg_err)?;
    Ok(row.is_some())
}

pub(crate) fn exec_select<'p, C: GenericClient, P, F, R>(
    conn: &mut C,
    params: &'p P,
    mut to_model: F,
) -> ParsqlResult<R>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    F: FnMut(&Row) -> ParsqlResult<R>,
{
    let sql = P::SQL;
    trace_sql!(sql, dialect = "postgres");
    let query_params = params.params()?;
    let refs = query_params.as_refs();
    let row = conn
        .query_opt(sql, refs.as_slice())
        .map_err(map_pg_err)?
        .ok_or(ParsqlError::NotFound)?;
    to_model(&row)
}

pub(crate) fn exec_select_all<'p, C: GenericClient, P, F, R>(
    conn: &mut C,
    params: &'p P,
    to_model: F,
) -> ParsqlResult<Vec<R>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    F: FnMut(&Row) -> ParsqlResult<R>,
{
    let sql = P::SQL;
    trace_sql!(sql, dialect = "postgres");
    let query_params = params.params()?;
    let refs = query_params.as_refs();
    let rows = conn.query(sql, refs.as_slice()).map_err(map_pg_err)?;
    rows.iter().map(to_model).collect()
}

impl CrudOps for Client {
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

/// Inserts a record and returns the number of affected rows.
pub fn insert<'p, T>(client: &mut Client, entity: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
{
    exec_insert(client, entity)
}

/// Executes any static SQL command (`sql_exec!`, `INSERT`, `UPDATE`, `DELETE`) and returns
/// the number of affected rows.
pub fn exec<'p, T>(client: &mut Client, command: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
{
    exec_execute(client, command)
}

/// Inserts a record with `RETURNING` and decodes the first returned column.
pub fn insert_returning<'p, T, P>(client: &mut Client, entity: &'p T) -> ParsqlResult<P>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    P: for<'a> FromSql<'a> + Send + Sync,
{
    exec_insert_returning(client, entity)
}

/// Inserts multiple records in chunked multi-row `INSERT` batches.
pub fn insert_many<'p, T>(client: &mut Client, entities: &'p [T]) -> ParsqlResult<u64>
where
    T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
{
    exec_insert_many(client, entities)
}

/// Inserts multiple records in chunked multi-row `INSERT ... RETURNING` batches and decodes all
/// returned rows.
///
/// Requires `#[returning("...")]` on `T`'s `#[derive(Insertable)]`.
pub fn insert_many_returning<'p, T, R>(
    client: &mut Client,
    entities: &'p [T],
) -> ParsqlResult<Vec<R>>
where
    T: SqlInsert<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    R: FromRow<Row, Error = ParsqlError>,
{
    exec_insert_many_returning(client, entities)
}

/// Updates records and returns the number of affected rows.
pub fn update<'p, T>(client: &mut Client, entity: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + UpdateParams<dyn ToSql + Sync + 'p>,
{
    exec_update(client, entity)
}

/// Updates records with `RETURNING` and decodes the returned row, returning
/// [`ParsqlError::NotFound`] if zero rows matched.
pub fn update_returning<'p, T>(client: &mut Client, entity: &'p T) -> ParsqlResult<T::Result>
where
    T: SqlQuery<Postgres> + UpdateParams<dyn ToSql + Sync + 'p>,
    T::Result: FromRow<Row, Error = ParsqlError>,
{
    exec_update_returning_opt(client, entity)?.ok_or(ParsqlError::NotFound)
}

/// Updates records with `RETURNING` and decodes an optional returned row (`Ok(None)` if zero rows
/// matched).
pub fn update_returning_opt<'p, T>(
    client: &mut Client,
    entity: &'p T,
) -> ParsqlResult<Option<T::Result>>
where
    T: SqlQuery<Postgres> + UpdateParams<dyn ToSql + Sync + 'p>,
    T::Result: FromRow<Row, Error = ParsqlError>,
{
    exec_update_returning_opt(client, entity)
}

/// Updates records and returns [`ParsqlError::Conflict`] when zero rows matched (optimistic lock).
pub fn update_optimistic<'p, T>(client: &mut Client, entity: &'p T) -> ParsqlResult<()>
where
    T: SqlCommand<Postgres> + UpdateParams<dyn ToSql + Sync + 'p>,
{
    let affected = update(client, entity)?;
    ParsqlError::require_affected(
        affected,
        "optimistic lock conflict: row version mismatch or row not found",
    )
}

/// Deletes records and returns the number of affected rows.
pub fn delete<'p, T>(client: &mut Client, entity: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
{
    exec_delete(client, entity)
}

/// Fetches a single record, returning [`ParsqlError::NotFound`] if none matched.
pub fn fetch<'p, P>(client: &mut Client, params: &'p P) -> ParsqlResult<P::Result>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    P::Result: FromRow<Row, Error = ParsqlError>,
{
    exec_fetch_optional(client, params)?.ok_or(ParsqlError::NotFound)
}

/// Fetches an optional single record (`Ok(None)` if no row matched).
pub fn fetch_optional<'p, P>(client: &mut Client, params: &'p P) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    P::Result: FromRow<Row, Error = ParsqlError>,
{
    exec_fetch_optional(client, params)
}

/// Alias for [`fetch_optional`], matching [`fetch_scalar_opt`].
pub fn fetch_one_opt<'p, P>(client: &mut Client, params: &'p P) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    P::Result: FromRow<Row, Error = ParsqlError>,
{
    exec_fetch_optional(client, params)
}

/// Fetches all matching records.
pub fn fetch_all<'p, P>(client: &mut Client, params: &'p P) -> ParsqlResult<Vec<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    P::Result: FromRow<Row, Error = ParsqlError>,
{
    exec_fetch_all(client, params)
}

/// Executes a static query and decodes the first column of the first row as `P::Result`.
pub fn fetch_scalar<'p, P>(client: &mut Client, params: &'p P) -> ParsqlResult<P::Result>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    P::Result: for<'a> FromSql<'a>,
{
    exec_fetch_scalar(client, params)
}

/// Executes a static query and decodes an optional scalar (`Ok(None)` if no row matched).
pub fn fetch_scalar_opt<'p, P>(
    client: &mut Client,
    params: &'p P,
) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    P::Result: for<'a> FromSql<'a>,
{
    exec_fetch_scalar_opt(client, params)
}

/// Executes a static query and decodes the first column of all matching rows into `Vec<P::Result>`.
pub fn fetch_scalars<'p, P>(client: &mut Client, params: &'p P) -> ParsqlResult<Vec<P::Result>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    P::Result: for<'a> FromSql<'a>,
{
    exec_fetch_scalars(client, params)
}

/// Executes a static query and returns `true` if at least one row matched.
pub fn fetch_exists<'p, P>(client: &mut Client, params: &'p P) -> ParsqlResult<bool>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
{
    exec_fetch_exists(client, params)
}

/// Executes a runtime dynamic [`DynamicQuery`] (`#[derive(Filterable)]`).
pub fn filter<'p, Q>(client: &mut Client, query: &'p Q) -> ParsqlResult<Vec<Q::Result>>
where
    Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p>,
    Q::Result: FromRow<Row, Error = ParsqlError>,
{
    exec_filter(client, query)
}

/// Executes a `SELECT COUNT(*)` query derived from [`DynamicQuery`].
pub fn count<'p, Q>(client: &mut Client, query: &'p Q) -> ParsqlResult<i64>
where
    Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p>,
{
    exec_count(client, query)
}

/// Executes a `SELECT 1 ... LIMIT 1` existence check derived from [`DynamicQuery`].
pub fn exists<'p, Q>(client: &mut Client, query: &'p Q) -> ParsqlResult<bool>
where
    Q: DynamicQuery<Postgres, dyn ToSql + Sync + 'p>,
{
    exec_exists(client, query)
}

/// Executes a static query and maps a single row with `to_model`.
pub fn select<'p, P, F, R>(client: &mut Client, params: &'p P, to_model: F) -> ParsqlResult<R>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    F: FnMut(&Row) -> ParsqlResult<R>,
{
    exec_select(client, params, to_model)
}

/// Executes a static query and maps all rows with `to_model`.
pub fn select_all<'p, P, F, R>(
    client: &mut Client,
    params: &'p P,
    to_model: F,
) -> ParsqlResult<Vec<R>>
where
    P: SqlQuery<Postgres> + SqlParams<dyn ToSql + Sync + 'p>,
    F: FnMut(&Row) -> ParsqlResult<R>,
{
    exec_select_all(client, params, to_model)
}

/// Executes a custom raw SQL query and maps each returned row via `FromRow`.
pub fn get_by_query<T>(
    client: &mut Client,
    query: &str,
    params: &[&(dyn ToSql + Sync)],
) -> ParsqlResult<Vec<T>>
where
    T: FromRow<Row, Error = ParsqlError>,
{
    trace_sql!(query, dialect = "postgres");
    let rows = client.query(query, params).map_err(map_pg_err)?;
    rows.iter().map(T::from_row).collect()
}
