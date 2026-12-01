#[cfg(any(feature = "schema-check-sqlite", feature = "schema-check-postgres"))]
use std::collections::HashMap;
use std::sync::Arc;
#[cfg(any(feature = "schema-check-sqlite", feature = "schema-check-postgres"))]
use std::sync::{Mutex, OnceLock};

use proc_macro2::Span;

use super::snapshot::SnapshotSchema;
#[cfg(any(feature = "schema-check-sqlite", feature = "schema-check-postgres"))]
use super::snapshot::{SnapshotColumn, SnapshotTable};

#[cfg(feature = "schema-check-sqlite")]
struct LiveSqliteConn {
    conn: rusqlite::Connection,
    schema: Arc<SnapshotSchema>,
}

#[cfg(feature = "schema-check-sqlite")]
static LIVE_SQLITE_CACHE: OnceLock<Mutex<HashMap<String, LiveSqliteConn>>> = OnceLock::new();

#[cfg(feature = "schema-check-postgres")]
struct LivePgConn {
    client: postgres::Client,
    schema: Arc<SnapshotSchema>,
}

#[cfg(feature = "schema-check-postgres")]
static LIVE_PG_CACHE: OnceLock<Mutex<HashMap<String, LivePgConn>>> = OnceLock::new();

pub(super) fn resolve_live_url(span: Span) -> syn::Result<String> {
    if let Ok(url) = std::env::var("PARSQL_DATABASE_URL") {
        let trimmed = url.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    if let Ok(url) = std::env::var("DATABASE_URL") {
        let trimmed = url.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    Err(syn::Error::new(
        span,
        "PARSQL_SCHEMA_CHECK=live requires DATABASE_URL (or PARSQL_DATABASE_URL) to be set",
    ))
}

pub(super) fn is_postgres_url(url: &str) -> bool {
    url.starts_with("postgres://")
        || url.starts_with("postgresql://")
        || url.starts_with("scramdb://")
}

#[cfg(feature = "schema-check-sqlite")]
fn sqlite_file_path(url: &str) -> String {
    let stripped = url
        .strip_prefix("sqlite://")
        .or_else(|| url.strip_prefix("sqlite:"))
        .unwrap_or(url);
    stripped.split('?').next().unwrap_or(stripped).to_string()
}

#[cfg(feature = "schema-check-sqlite")]
pub(super) fn introspect_sqlite_conn(
    conn: &rusqlite::Connection,
) -> Result<SnapshotSchema, String> {
    let mut table_stmt = conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )
        .map_err(|e| e.to_string())?;
    let table_names: Vec<String> = table_stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;

    let mut tables = Vec::with_capacity(table_names.len());
    for table_name in table_names {
        let escaped = table_name.replace('"', "\"\"");
        let mut col_stmt = conn
            .prepare(&format!("PRAGMA table_info(\"{escaped}\")"))
            .map_err(|e| e.to_string())?;
        let columns = col_stmt
            .query_map([], |row| {
                let not_null: i64 = row.get(3)?;
                let pk: i64 = row.get(5)?;
                Ok(SnapshotColumn {
                    name: row.get(1)?,
                    data_type: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    nullable: not_null == 0 && pk == 0,
                    is_primary_key: pk > 0,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        tables.push(SnapshotTable {
            schema: "main".to_string(),
            name: table_name,
            columns,
        });
    }

    Ok(SnapshotSchema {
        dialect: "sqlite".to_string(),
        tables,
    })
}

#[cfg(feature = "schema-check-sqlite")]
fn with_live_sqlite<F, R>(url: &str, span: Span, f: F) -> syn::Result<R>
where
    F: FnOnce(&mut rusqlite::Connection, &Arc<SnapshotSchema>) -> syn::Result<R>,
{
    let cache = LIVE_SQLITE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = cache
        .lock()
        .map_err(|_| syn::Error::new(span, "internal live SQLite lock poisoned"))?;
    if !guard.contains_key(url) {
        let path = sqlite_file_path(url);
        let conn = rusqlite::Connection::open(&path).map_err(|e| {
            syn::Error::new(
                span,
                format!("PARSQL_SCHEMA_CHECK=live failed to open SQLite DB '{path}': {e}"),
            )
        })?;
        let schema = introspect_sqlite_conn(&conn).map_err(|e| {
            syn::Error::new(
                span,
                format!("PARSQL_SCHEMA_CHECK=live SQLite introspection failed: {e}"),
            )
        })?;
        guard.insert(
            url.to_string(),
            LiveSqliteConn {
                conn,
                schema: Arc::new(schema),
            },
        );
    }
    let state = guard.get_mut(url).expect("inserted above");
    f(&mut state.conn, &state.schema)
}

#[cfg(not(feature = "schema-check-sqlite"))]
fn with_live_sqlite_schema(span: Span) -> syn::Result<Arc<SnapshotSchema>> {
    Err(syn::Error::new(
        span,
        "PARSQL_SCHEMA_CHECK=live with SQLite requires enabling `schema-check-sqlite` (or `schema-check-live`) on `parsql-macros`",
    ))
}

#[cfg(feature = "schema-check-postgres")]
fn normalize_pg_url(url: &str) -> String {
    if let Some(rest) = url.strip_prefix("scramdb://") {
        format!("postgresql://{rest}")
    } else {
        url.to_string()
    }
}

#[cfg(feature = "schema-check-postgres")]
fn introspect_pg_conn(client: &mut postgres::Client) -> Result<SnapshotSchema, String> {
    let table_rows = client
        .query(
            "SELECT table_schema, table_name FROM information_schema.tables \
             WHERE table_type = 'BASE TABLE' AND table_schema NOT IN ('pg_catalog', 'information_schema') \
             ORDER BY table_schema, table_name",
            &[],
        )
        .map_err(|e| e.to_string())?;

    let mut tables = Vec::with_capacity(table_rows.len());
    for trow in table_rows {
        let schema: String = trow.get(0);
        let table_name: String = trow.get(1);
        let col_rows = client
            .query(
                "SELECT column_name, data_type, is_nullable \
                 FROM information_schema.columns \
                 WHERE table_schema = $1 AND table_name = $2 \
                 ORDER BY ordinal_position",
                &[&schema, &table_name],
            )
            .map_err(|e| e.to_string())?;
        let columns = col_rows
            .into_iter()
            .map(|r| {
                let nullable_str: String = r.get(2);
                SnapshotColumn {
                    name: r.get(0),
                    data_type: r.get(1),
                    nullable: nullable_str == "YES",
                    is_primary_key: false,
                }
            })
            .collect();
        tables.push(SnapshotTable {
            schema,
            name: table_name,
            columns,
        });
    }

    Ok(SnapshotSchema {
        dialect: "postgresql".to_string(),
        tables,
    })
}

#[cfg(feature = "schema-check-postgres")]
fn with_live_pg<F, R>(url: &str, span: Span, f: F) -> syn::Result<R>
where
    F: FnOnce(&mut postgres::Client, &Arc<SnapshotSchema>) -> syn::Result<R>,
{
    let cache = LIVE_PG_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = cache
        .lock()
        .map_err(|_| syn::Error::new(span, "internal live PostgreSQL lock poisoned"))?;
    if !guard.contains_key(url) {
        let conn_url = normalize_pg_url(url);
        let mut client = postgres::Client::connect(&conn_url, postgres::NoTls).map_err(|e| {
            syn::Error::new(
                span,
                format!("PARSQL_SCHEMA_CHECK=live failed to connect to PostgreSQL/ScramDB: {e}"),
            )
        })?;
        let schema = introspect_pg_conn(&mut client).map_err(|e| {
            syn::Error::new(
                span,
                format!("PARSQL_SCHEMA_CHECK=live PostgreSQL introspection failed: {e}"),
            )
        })?;
        guard.insert(
            url.to_string(),
            LivePgConn {
                client,
                schema: Arc::new(schema),
            },
        );
    }
    let state = guard.get_mut(url).expect("inserted above");
    f(&mut state.client, &state.schema)
}

#[cfg(not(feature = "schema-check-postgres"))]
fn with_live_pg_schema(span: Span) -> syn::Result<Arc<SnapshotSchema>> {
    Err(syn::Error::new(
        span,
        "PARSQL_SCHEMA_CHECK=live with PostgreSQL/ScramDB requires enabling `schema-check-postgres` (or `schema-check-live`) on `parsql-macros`",
    ))
}

pub(super) fn load_live_schema(
    url: &str,
    is_pg: bool,
    span: Span,
) -> syn::Result<Arc<SnapshotSchema>> {
    if is_pg {
        #[cfg(feature = "schema-check-postgres")]
        {
            with_live_pg(url, span, |_, s| Ok(Arc::clone(s)))
        }
        #[cfg(not(feature = "schema-check-postgres"))]
        {
            let _ = url;
            with_live_pg_schema(span)
        }
    } else {
        #[cfg(feature = "schema-check-sqlite")]
        {
            with_live_sqlite(url, span, |_, s| Ok(Arc::clone(s)))
        }
        #[cfg(not(feature = "schema-check-sqlite"))]
        {
            let _ = url;
            with_live_sqlite_schema(span)
        }
    }
}

pub(super) fn prepare_live_sqlite(url: &str, sql_sq: &str, span: Span) -> syn::Result<()> {
    #[cfg(feature = "schema-check-sqlite")]
    {
        with_live_sqlite(url, span, |conn, _| {
            conn.prepare(sql_sq).map(|_| ()).map_err(|e| {
                syn::Error::new(
                    span,
                    format!("schema-check (live SQLite): {e} | SQL: {sql_sq}"),
                )
            })
        })
    }
    #[cfg(not(feature = "schema-check-sqlite"))]
    {
        let _ = (url, sql_sq);
        let _ = with_live_sqlite_schema(span)?;
        Ok(())
    }
}

pub(super) fn prepare_live_postgres(url: &str, sql_pg: &str, span: Span) -> syn::Result<()> {
    #[cfg(feature = "schema-check-postgres")]
    {
        with_live_pg(url, span, |client, _| {
            client.prepare(sql_pg).map(|_| ()).map_err(|e| {
                syn::Error::new(
                    span,
                    format!("schema-check (live PostgreSQL): {e} | SQL: {sql_pg}"),
                )
            })
        })
    }
    #[cfg(not(feature = "schema-check-postgres"))]
    {
        let _ = (url, sql_pg);
        let _ = with_live_pg_schema(span)?;
        Ok(())
    }
}
