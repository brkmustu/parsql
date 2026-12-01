// `'p` is required in `where T: SqlParams<dyn ToSql + 'p>` so borrowed `<'a>` entities compile.
#![allow(clippy::needless_lifetimes)]

use parsql_core::dialect::Sqlite;
use parsql_core::error::{DbErrorKind, ParsqlError, ParsqlResult};
use parsql_core::query::{build_insert_many_returning_sql, build_insert_many_sql};
use parsql_core::trace_sql;
use parsql_core::traits::{
    DynamicQuery, FromRow, ParamBatch, SqlCommand, SqlInsert, SqlParams, SqlQuery, UpdateParams,
};
use rusqlite::{types::FromSql, Connection, Row, ToSql};

use crate::traits::CrudOps;

const SQLITE_MAX_BATCH_PARAMS: usize = 32_000;

pub(crate) fn map_sqlite_err(err: rusqlite::Error) -> ParsqlError {
    match &err {
        rusqlite::Error::QueryReturnedNoRows => ParsqlError::NotFound,
        rusqlite::Error::SqliteFailure(ffi_err, msg) => {
            use rusqlite::ErrorCode;
            let code_str = ffi_err.extended_code.to_string();
            let detail = msg.clone().unwrap_or_else(|| err.to_string());
            let kind = match (ffi_err.code, ffi_err.extended_code) {
                (_, 1555 | 2067) => Some(DbErrorKind::UniqueViolation),
                (_, 787) => Some(DbErrorKind::ForeignKeyViolation),
                (_, 1299) => Some(DbErrorKind::NotNullViolation),
                (_, 275) => Some(DbErrorKind::CheckViolation),
                (ErrorCode::ConstraintViolation, _) => Some(DbErrorKind::Other),
                (ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked, _) => Some(DbErrorKind::Busy),
                _ => None,
            };
            if let Some(kind) = kind {
                ParsqlError::Constraint {
                    kind,
                    sqlstate: Some(code_str),
                    constraint: None,
                    message: detail,
                }
            } else {
                ParsqlError::Database(err.to_string())
            }
        }
        _ => ParsqlError::Database(err.to_string()),
    }
}

fn usize_to_u64(val: usize) -> ParsqlResult<u64> {
    u64::try_from(val).map_err(|e| ParsqlError::Other(e.to_string()))
}

fn decode_first_col<S: FromSql>(row: &Row<'_>) -> ParsqlResult<S> {
    let val = row.get_ref(0).map_err(map_sqlite_err)?;
    S::column_result(val).map_err(|e| ParsqlError::ColumnDecode {
        column: "0".to_string(),
        message: e.to_string(),
    })
}

impl CrudOps for Connection {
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
        fetch_optional(self, params)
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

/// Inserts a record and returns the number of affected rows.
pub fn insert<'p, T>(conn: &Connection, entity: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Sqlite> + SqlParams<dyn ToSql + 'p>,
{
    exec(conn, entity)
}

/// Executes any static SQL command (`sql_exec!`, `INSERT`, `UPDATE`, `DELETE`) and returns
/// the number of affected rows.
pub fn exec<'p, T>(conn: &Connection, command: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Sqlite> + SqlParams<dyn ToSql + 'p>,
{
    let sql = T::SQL;
    trace_sql!(sql, dialect = "sqlite");
    let params = command.params()?;
    let refs = params.as_refs();
    let mut stmt = conn.prepare_cached(sql).map_err(map_sqlite_err)?;
    let affected = stmt.execute(refs.as_slice()).map_err(map_sqlite_err)?;
    usize_to_u64(affected)
}

/// Inserts a record and returns the `RETURNING` column (or `last_insert_rowid()` if no `RETURNING` clause).
pub fn insert_returning<'p, T, P>(conn: &Connection, entity: &'p T) -> ParsqlResult<P>
where
    T: SqlCommand<Sqlite> + SqlParams<dyn ToSql + 'p>,
    P: FromSql + Send + Sync,
{
    let sql = T::SQL;
    trace_sql!(sql, dialect = "sqlite");
    let params = entity.params()?;
    let refs = params.as_refs();
    let mut stmt = conn.prepare_cached(sql).map_err(map_sqlite_err)?;

    if sql.contains(" RETURNING ") {
        let mut rows = stmt.query(refs.as_slice()).map_err(map_sqlite_err)?;
        let row = rows
            .next()
            .map_err(map_sqlite_err)?
            .ok_or(ParsqlError::NotFound)?;
        decode_first_col(row)
    } else {
        stmt.execute(refs.as_slice()).map_err(map_sqlite_err)?;
        let last_id = conn.last_insert_rowid();
        P::column_result(rusqlite::types::ValueRef::Integer(last_id)).map_err(|e| {
            ParsqlError::ColumnDecode {
                column: "last_insert_rowid".to_string(),
                message: e.to_string(),
            }
        })
    }
}

fn collect_batch_params<'p, T>(
    chunk: &'p [T],
    col_count: usize,
) -> ParsqlResult<ParamBatch<'p, dyn ToSql + 'p>>
where
    T: SqlParams<dyn ToSql + 'p>,
{
    let mut params = ParamBatch::with_capacity(chunk.len() * col_count);
    for entity in chunk {
        entity.write_params(&mut params)?;
    }
    Ok(params)
}

/// Inserts multiple records in chunked multi-row `INSERT` batches.
pub fn insert_many<'p, T>(conn: &Connection, entities: &'p [T]) -> ParsqlResult<u64>
where
    T: SqlInsert<Sqlite> + SqlParams<dyn ToSql + 'p>,
{
    if entities.is_empty() {
        return Ok(0);
    }
    if entities.len() == 1 {
        return insert(conn, &entities[0]);
    }

    let col_count = T::COLUMNS.len().max(1);
    let chunk_size = (SQLITE_MAX_BATCH_PARAMS / col_count).max(1);
    let mut total_affected = 0u64;

    for chunk in entities.chunks(chunk_size) {
        let sql = build_insert_many_sql::<Sqlite>(
            T::TABLE_SQL,
            T::COLUMNS,
            chunk.len(),
            T::ON_CONFLICT_SQL,
        )?;
        trace_sql!(&sql, dialect = "sqlite", batch_rows = chunk.len());

        let params = collect_batch_params(chunk, col_count)?;
        let refs = params.as_refs();

        let mut stmt = conn.prepare(&sql).map_err(map_sqlite_err)?;
        let affected = stmt.execute(refs.as_slice()).map_err(map_sqlite_err)?;
        total_affected = total_affected.saturating_add(usize_to_u64(affected)?);
    }

    Ok(total_affected)
}

/// Inserts multiple records in chunked multi-row `INSERT ... RETURNING` batches and decodes all
/// returned rows.
///
/// Requires `#[returning("...")]` on `T`'s `#[derive(Insertable)]`.
pub fn insert_many_returning<'p, T, R>(conn: &Connection, entities: &'p [T]) -> ParsqlResult<Vec<R>>
where
    T: SqlInsert<Sqlite> + SqlParams<dyn ToSql + 'p>,
    R: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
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
    let chunk_size = (SQLITE_MAX_BATCH_PARAMS / col_count).max(1);
    let mut results = Vec::with_capacity(entities.len());

    for chunk in entities.chunks(chunk_size) {
        let sql = build_insert_many_returning_sql::<Sqlite>(
            T::TABLE_SQL,
            T::COLUMNS,
            chunk.len(),
            T::ON_CONFLICT_SQL,
            returning_sql,
        )?;
        trace_sql!(&sql, dialect = "sqlite", batch_rows = chunk.len());

        let params = collect_batch_params(chunk, col_count)?;
        let refs = params.as_refs();

        let mut stmt = conn.prepare(&sql).map_err(map_sqlite_err)?;
        let mut rows = stmt.query(refs.as_slice()).map_err(map_sqlite_err)?;
        while let Some(row) = rows.next().map_err(map_sqlite_err)? {
            results.push(R::from_row(row)?);
        }
    }

    Ok(results)
}

/// Updates records and returns the number of affected rows.
pub fn update<'p, T>(conn: &Connection, entity: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Sqlite> + UpdateParams<dyn ToSql + 'p>,
{
    let sql = T::SQL;
    trace_sql!(sql, dialect = "sqlite");
    let params = entity.params()?;
    let refs = params.as_refs();
    let mut stmt = conn.prepare_cached(sql).map_err(map_sqlite_err)?;
    let affected = stmt.execute(refs.as_slice()).map_err(map_sqlite_err)?;
    usize_to_u64(affected)
}

/// Updates records with `RETURNING` and decodes the returned row, returning
/// [`ParsqlError::NotFound`] if zero rows matched.
pub fn update_returning<'p, T>(conn: &Connection, entity: &'p T) -> ParsqlResult<T::Result>
where
    T: SqlQuery<Sqlite> + UpdateParams<dyn ToSql + 'p>,
    T::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
{
    update_returning_opt(conn, entity)?.ok_or(ParsqlError::NotFound)
}

/// Updates records with `RETURNING` and decodes an optional returned row (`Ok(None)` if zero rows
/// matched).
pub fn update_returning_opt<'p, T>(
    conn: &Connection,
    entity: &'p T,
) -> ParsqlResult<Option<T::Result>>
where
    T: SqlQuery<Sqlite> + UpdateParams<dyn ToSql + 'p>,
    T::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
{
    let sql = T::SQL;
    trace_sql!(sql, dialect = "sqlite");
    let params = entity.params()?;
    let refs = params.as_refs();
    let mut stmt = conn.prepare_cached(sql).map_err(map_sqlite_err)?;
    let mut rows = stmt.query(refs.as_slice()).map_err(map_sqlite_err)?;
    if let Some(row) = rows.next().map_err(map_sqlite_err)? {
        Ok(Some(T::Result::from_row(row)?))
    } else {
        Ok(None)
    }
}

/// Updates records and returns [`ParsqlError::Conflict`] when zero rows matched (optimistic lock).
pub fn update_optimistic<'p, T>(conn: &Connection, entity: &'p T) -> ParsqlResult<()>
where
    T: SqlCommand<Sqlite> + UpdateParams<dyn ToSql + 'p>,
{
    let affected = update(conn, entity)?;
    ParsqlError::require_affected(
        affected,
        "optimistic lock conflict: row version mismatch or row not found",
    )
}

/// Deletes records and returns the number of affected rows.
pub fn delete<'p, T>(conn: &Connection, entity: &'p T) -> ParsqlResult<u64>
where
    T: SqlCommand<Sqlite> + SqlParams<dyn ToSql + 'p>,
{
    exec(conn, entity)
}

/// Fetches a single record, returning [`ParsqlError::NotFound`] if none matched.
pub fn fetch<'p, P>(conn: &Connection, params: &'p P) -> ParsqlResult<P::Result>
where
    P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
    P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
{
    fetch_optional(conn, params)?.ok_or(ParsqlError::NotFound)
}

/// Fetches an optional single record (`Ok(None)` if no row matched).
pub fn fetch_optional<'p, P>(conn: &Connection, params: &'p P) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
    P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
{
    let sql = P::SQL;
    trace_sql!(sql, dialect = "sqlite");
    let query_params = params.params()?;
    let refs = query_params.as_refs();
    let mut stmt = conn.prepare_cached(sql).map_err(map_sqlite_err)?;
    let mut rows = stmt.query(refs.as_slice()).map_err(map_sqlite_err)?;
    if let Some(row) = rows.next().map_err(map_sqlite_err)? {
        Ok(Some(P::Result::from_row(row)?))
    } else {
        Ok(None)
    }
}

/// Fetches all matching records.
pub fn fetch_all<'p, P>(conn: &Connection, params: &'p P) -> ParsqlResult<Vec<P::Result>>
where
    P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
    P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
{
    let sql = P::SQL;
    trace_sql!(sql, dialect = "sqlite");
    let query_params = params.params()?;
    let refs = query_params.as_refs();
    let mut stmt = conn.prepare_cached(sql).map_err(map_sqlite_err)?;
    let mut rows = stmt.query(refs.as_slice()).map_err(map_sqlite_err)?;
    let mut results = Vec::new();
    while let Some(row) = rows.next().map_err(map_sqlite_err)? {
        results.push(P::Result::from_row(row)?);
    }
    Ok(results)
}

/// Executes a static query and decodes the first column of the first row as `P::Result`.
pub fn fetch_scalar<'p, P>(conn: &Connection, params: &'p P) -> ParsqlResult<P::Result>
where
    P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
    P::Result: FromSql,
{
    fetch_scalar_opt(conn, params)?.ok_or(ParsqlError::NotFound)
}

/// Alias for [`fetch_optional`], matching [`fetch_scalar_opt`].
pub fn fetch_one_opt<'p, P>(conn: &Connection, params: &'p P) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
    P::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
{
    fetch_optional(conn, params)
}

/// Executes a static query and decodes an optional scalar (`P::Result`) from the first column of
/// the first row (`Ok(None)` if no rows matched).
pub fn fetch_scalar_opt<'p, P>(conn: &Connection, params: &'p P) -> ParsqlResult<Option<P::Result>>
where
    P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
    P::Result: FromSql,
{
    let sql = P::SQL;
    trace_sql!(sql, dialect = "sqlite");
    let query_params = params.params()?;
    let refs = query_params.as_refs();
    let mut stmt = conn.prepare_cached(sql).map_err(map_sqlite_err)?;
    let mut rows = stmt.query(refs.as_slice()).map_err(map_sqlite_err)?;
    if let Some(row) = rows.next().map_err(map_sqlite_err)? {
        decode_first_col(row).map(Some)
    } else {
        Ok(None)
    }
}

/// Executes a static query and decodes the first column of all matching rows into `Vec<P::Result>`.
pub fn fetch_scalars<'p, P>(conn: &Connection, params: &'p P) -> ParsqlResult<Vec<P::Result>>
where
    P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
    P::Result: FromSql,
{
    let sql = P::SQL;
    trace_sql!(sql, dialect = "sqlite");
    let query_params = params.params()?;
    let refs = query_params.as_refs();
    let mut stmt = conn.prepare_cached(sql).map_err(map_sqlite_err)?;
    let mut rows = stmt.query(refs.as_slice()).map_err(map_sqlite_err)?;
    let mut results = Vec::new();
    while let Some(row) = rows.next().map_err(map_sqlite_err)? {
        results.push(decode_first_col(row)?);
    }
    Ok(results)
}

/// Executes a static query and returns `true` if at least one row matched.
pub fn fetch_exists<'p, P>(conn: &Connection, params: &'p P) -> ParsqlResult<bool>
where
    P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
{
    let sql = P::SQL;
    trace_sql!(sql, dialect = "sqlite");
    let query_params = params.params()?;
    let refs = query_params.as_refs();
    let mut stmt = conn.prepare_cached(sql).map_err(map_sqlite_err)?;
    let mut rows = stmt.query(refs.as_slice()).map_err(map_sqlite_err)?;
    Ok(rows.next().map_err(map_sqlite_err)?.is_some())
}

/// Executes a runtime dynamic [`DynamicQuery`] (`#[derive(Filterable)]`).
pub fn filter<'p, Q>(conn: &Connection, query: &'p Q) -> ParsqlResult<Vec<Q::Result>>
where
    Q: DynamicQuery<Sqlite, dyn ToSql + 'p>,
    Q::Result: for<'a> FromRow<Row<'a>, Error = ParsqlError>,
{
    let (sql, params) = query.build_query()?;
    trace_sql!(&sql, dialect = "sqlite");
    let mut stmt = conn.prepare(&sql).map_err(map_sqlite_err)?;
    let mut rows = stmt.query(params.as_slice()).map_err(map_sqlite_err)?;
    let mut results = Vec::new();
    while let Some(row) = rows.next().map_err(map_sqlite_err)? {
        results.push(Q::Result::from_row(row)?);
    }
    Ok(results)
}

/// Executes a `SELECT COUNT(*)` query derived from [`DynamicQuery`].
pub fn count<'p, Q>(conn: &Connection, query: &'p Q) -> ParsqlResult<i64>
where
    Q: DynamicQuery<Sqlite, dyn ToSql + 'p>,
{
    let (sql, params) = query.build_count_query()?;
    trace_sql!(&sql, dialect = "sqlite");
    let mut stmt = conn.prepare(&sql).map_err(map_sqlite_err)?;
    let mut rows = stmt.query(params.as_slice()).map_err(map_sqlite_err)?;
    let row = rows
        .next()
        .map_err(map_sqlite_err)?
        .ok_or(ParsqlError::NotFound)?;
    decode_first_col(row)
}

/// Executes a `SELECT 1 ... LIMIT 1` existence check derived from [`DynamicQuery`].
pub fn exists<'p, Q>(conn: &Connection, query: &'p Q) -> ParsqlResult<bool>
where
    Q: DynamicQuery<Sqlite, dyn ToSql + 'p>,
{
    let (sql, params) = query.build_exists_query()?;
    trace_sql!(&sql, dialect = "sqlite");
    let mut stmt = conn.prepare(&sql).map_err(map_sqlite_err)?;
    let mut rows = stmt.query(params.as_slice()).map_err(map_sqlite_err)?;
    Ok(rows.next().map_err(map_sqlite_err)?.is_some())
}

/// Executes a static query and maps a single row with `to_model`.
pub fn select<'p, P, F, R>(conn: &Connection, params: &'p P, mut to_model: F) -> ParsqlResult<R>
where
    P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
    F: FnMut(&Row<'_>) -> ParsqlResult<R>,
{
    let sql = P::SQL;
    trace_sql!(sql, dialect = "sqlite");
    let query_params = params.params()?;
    let refs = query_params.as_refs();
    let mut stmt = conn.prepare_cached(sql).map_err(map_sqlite_err)?;
    let mut rows = stmt.query(refs.as_slice()).map_err(map_sqlite_err)?;
    let row = rows
        .next()
        .map_err(map_sqlite_err)?
        .ok_or(ParsqlError::NotFound)?;
    to_model(row)
}

/// Executes a static query and maps all rows with `to_model`.
pub fn select_all<'p, P, F, R>(
    conn: &Connection,
    params: &'p P,
    mut to_model: F,
) -> ParsqlResult<Vec<R>>
where
    P: SqlQuery<Sqlite> + SqlParams<dyn ToSql + 'p>,
    F: FnMut(&Row<'_>) -> ParsqlResult<R>,
{
    let sql = P::SQL;
    trace_sql!(sql, dialect = "sqlite");
    let query_params = params.params()?;
    let refs = query_params.as_refs();
    let mut stmt = conn.prepare_cached(sql).map_err(map_sqlite_err)?;
    let mut rows = stmt.query(refs.as_slice()).map_err(map_sqlite_err)?;
    let mut results = Vec::new();
    while let Some(row) = rows.next().map_err(map_sqlite_err)? {
        results.push(to_model(row)?);
    }
    Ok(results)
}
