#[cfg(feature = "schema-check")]
mod enabled {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex, OnceLock};
    use std::time::SystemTime;

    use proc_macro2::{Span, TokenStream};
    use quote::quote;
    use serde::Deserialize;
    use syn::Type;

    use crate::ident::{extract_bare_table_name, validate_simple_ident, FieldInfo};

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum SchemaCheckMode {
        Off,
        Snapshot,
        Live,
    }

    #[derive(Debug, Clone, Deserialize)]
    pub(super) struct SnapshotSchema {
        pub(super) dialect: String,
        pub(super) tables: Vec<SnapshotTable>,
    }

    #[derive(Debug, Clone, Deserialize)]
    pub(super) struct SnapshotTable {
        #[serde(default)]
        pub(super) schema: String,
        pub(super) name: String,
        #[serde(default)]
        pub(super) columns: Vec<SnapshotColumn>,
    }

    #[derive(Debug, Clone, Deserialize)]
    pub(super) struct SnapshotColumn {
        pub(super) name: String,
        #[serde(default)]
        pub(super) data_type: String,
        #[serde(default)]
        pub(super) nullable: bool,
        #[serde(default)]
        #[allow(dead_code)]
        pub(super) is_primary_key: bool,
    }

    struct CachedSnapshot {
        modified: Option<SystemTime>,
        schema: Arc<SnapshotSchema>,
    }

    static SNAPSHOT_CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedSnapshot>>> = OnceLock::new();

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

    enum ActiveContext {
        Off,
        Snapshot {
            schema: Arc<SnapshotSchema>,
            tracker: TokenStream,
        },
        Live {
            url: String,
            is_pg_url: bool,
            schema: Arc<SnapshotSchema>,
        },
    }

    fn detect_mode(span: Span) -> syn::Result<SchemaCheckMode> {
        let Ok(raw) = std::env::var("PARSQL_SCHEMA_CHECK") else {
            return Ok(SchemaCheckMode::Off);
        };
        let norm = raw.trim().to_ascii_lowercase();
        match norm.as_str() {
            "" | "off" | "0" | "false" => Ok(SchemaCheckMode::Off),
            "snapshot" => Ok(SchemaCheckMode::Snapshot),
            "live" => Ok(SchemaCheckMode::Live),
            other => Err(syn::Error::new(
                span,
                format!(
                    "invalid PARSQL_SCHEMA_CHECK='{other}': expected 'off', 'snapshot', or 'live'"
                ),
            )),
        }
    }

    fn resolve_snapshot_path(span: Span) -> syn::Result<PathBuf> {
        let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));

        if let Some(explicit) = std::env::var_os("PARSQL_SCHEMA_FILE") {
            let p = PathBuf::from(explicit);
            let full = if p.is_absolute() {
                p
            } else {
                manifest_dir.join(p)
            };
            if full.is_file() {
                return std::fs::canonicalize(&full).or(Ok(full));
            }
            return Err(syn::Error::new(
                span,
                format!(
                    "PARSQL_SCHEMA_CHECK=snapshot: schema file '{}' does not exist",
                    full.display()
                ),
            ));
        }

        let mut dir_opt: Option<&Path> = Some(manifest_dir.as_path());
        while let Some(dir) = dir_opt {
            let candidate = dir.join("parsql-schema.json");
            if candidate.is_file() {
                return std::fs::canonicalize(&candidate).or(Ok(candidate));
            }
            dir_opt = dir.parent();
        }

        Err(syn::Error::new(
            span,
            format!(
                "PARSQL_SCHEMA_CHECK=snapshot enabled, but 'parsql-schema.json' was not found starting from '{}' (run `parsql schema dump` or set PARSQL_SCHEMA_FILE)",
                manifest_dir.display()
            ),
        ))
    }

    fn load_snapshot(path: &Path, span: Span) -> syn::Result<Arc<SnapshotSchema>> {
        let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        let cache = SNAPSHOT_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        {
            let guard = cache.lock().map_err(|_| {
                syn::Error::new(span, "internal schema snapshot cache lock poisoned")
            })?;
            if let Some(entry) = guard.get(path)
                && entry.modified == modified
            {
                return Ok(Arc::clone(&entry.schema));
            }
        }

        let content = std::fs::read_to_string(path).map_err(|e| {
            syn::Error::new(
                span,
                format!("failed to read schema snapshot '{}': {e}", path.display()),
            )
        })?;
        let parsed: SnapshotSchema = serde_json::from_str(&content).map_err(|e| {
            syn::Error::new(
                span,
                format!("failed to parse schema snapshot '{}': {e}", path.display()),
            )
        })?;
        let arc = Arc::new(parsed);

        if let Ok(mut guard) = cache.lock() {
            guard.insert(
                path.to_path_buf(),
                CachedSnapshot {
                    modified,
                    schema: Arc::clone(&arc),
                },
            );
        }
        Ok(arc)
    }

    fn resolve_live_url(span: Span) -> syn::Result<String> {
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

    fn is_postgres_url(url: &str) -> bool {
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

    fn load_context(span: Span) -> syn::Result<ActiveContext> {
        match detect_mode(span)? {
            SchemaCheckMode::Off => Ok(ActiveContext::Off),
            SchemaCheckMode::Snapshot => {
                let path = resolve_snapshot_path(span)?;
                let schema = load_snapshot(&path, span)?;
                let path_str = path.to_string_lossy().into_owned();
                let tracker = quote!(const _: &[u8] = include_bytes!(#path_str););
                Ok(ActiveContext::Snapshot { schema, tracker })
            }
            SchemaCheckMode::Live => {
                let url = resolve_live_url(span)?;
                let is_pg = is_postgres_url(&url);
                let schema = if is_pg {
                    #[cfg(feature = "schema-check-postgres")]
                    {
                        with_live_pg(&url, span, |_, s| Ok(Arc::clone(s)))?
                    }
                    #[cfg(not(feature = "schema-check-postgres"))]
                    {
                        with_live_pg_schema(span)?
                    }
                } else {
                    #[cfg(feature = "schema-check-sqlite")]
                    {
                        with_live_sqlite(&url, span, |_, s| Ok(Arc::clone(s)))?
                    }
                    #[cfg(not(feature = "schema-check-sqlite"))]
                    {
                        with_live_sqlite_schema(span)?
                    }
                };
                Ok(ActiveContext::Live {
                    url,
                    is_pg_url: is_pg,
                    schema,
                })
            }
        }
    }

    pub(super) fn find_table<'a>(
        schema: &'a SnapshotSchema,
        table_raw: &str,
        span: Span,
    ) -> syn::Result<&'a SnapshotTable> {
        let Some((opt_schema, table_name)) = extract_bare_table_name(table_raw) else {
            return Err(syn::Error::new(
                span,
                format!("schema-check: invalid table reference '{table_raw}'"),
            ));
        };

        if let Some(sch) = opt_schema {
            if let Some(found) = schema
                .tables
                .iter()
                .find(|t| t.schema.eq_ignore_ascii_case(&sch) && t.name.eq_ignore_ascii_case(&table_name))
            {
                return Ok(found);
            }
            return Err(syn::Error::new(
                span,
                format!("schema-check: table '{sch}.{table_name}' does not exist in schema"),
            ));
        }

        if let Some(found) = schema.tables.iter().find(|t| {
            t.name.eq_ignore_ascii_case(&table_name)
                && (t.schema.is_empty() || t.schema == "public" || t.schema == "main")
        }) {
            return Ok(found);
        }

        if let Some(found) = schema
            .tables
            .iter()
            .find(|t| t.name.eq_ignore_ascii_case(&table_name))
        {
            return Ok(found);
        }

        Err(syn::Error::new(
            span,
            format!("schema-check: table '{table_name}' does not exist in schema"),
        ))
    }

    pub(super) fn find_column<'a>(
        table: &'a SnapshotTable,
        col_name: &str,
        span: Span,
    ) -> syn::Result<&'a SnapshotColumn> {
        let bare = col_name.split('.').next_back().unwrap_or(col_name).trim();
        table
            .columns
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(bare))
            .ok_or_else(|| {
                syn::Error::new(
                    span,
                    format!(
                        "schema-check: column '{col_name}' does not exist on table '{}'",
                        table.name
                    ),
                )
            })
    }

    fn extract_rust_base_ident(ty: &Type) -> Option<String> {
        let mut current = ty;
        loop {
            match current {
                Type::Group(g) => current = &g.elem,
                Type::Reference(r) => current = &r.elem,
                _ => break,
            }
        }
        match current {
            Type::Slice(s) => {
                if let Some(inner) = extract_rust_base_ident(&s.elem)
                    && inner == "u8"
                {
                    return Some("[u8]".to_string());
                }
                None
            }
            Type::Path(tp) => {
                if tp.qself.is_some() {
                    return None;
                }
                let last = tp.path.segments.last()?;
                let ident_str = last.ident.to_string();
                if ident_str == "Option" || ident_str == "Vec" {
                    if let syn::PathArguments::AngleBracketed(args) = &last.arguments {
                        for arg in &args.args {
                            if let syn::GenericArgument::Type(inner) = arg {
                                if ident_str == "Option" {
                                    return extract_rust_base_ident(inner);
                                }
                                if ident_str == "Vec"
                                    && extract_rust_base_ident(inner).as_deref() == Some("u8")
                                {
                                    return Some("Vec<u8>".to_string());
                                }
                            }
                        }
                    }
                    return None;
                }
                Some(ident_str)
            }
            _ => None,
        }
    }

    fn normalized_sql_base(data_type: &str) -> String {
        let upper = data_type.trim().to_ascii_uppercase();
        let before_paren = upper.split('(').next().unwrap_or(&upper).trim();
        before_paren.to_string()
    }

    fn is_type_compatible(
        dialect: &str,
        sql_type: &str,
        field: &FieldInfo,
    ) -> Result<(), String> {
        let norm = normalized_sql_base(sql_type);
        if norm.is_empty() {
            // SQLite columns can have untyped affinity; skip type assertion.
            return Ok(());
        }

        if field.column_spec.is_json {
            let ok = matches!(
                norm.as_str(),
                "TEXT" | "JSON" | "JSONB" | "VARCHAR" | "CHARACTER VARYING" | "CHAR" | "CHARACTER" | "CLOB" | "BLOB" | "BYTEA"
            );
            return if ok {
                Ok(())
            } else {
                Err(format!(
                    "#[column(json)] expects a TEXT/JSON/JSONB column, found '{sql_type}'"
                ))
            };
        }

        if field.column_spec.is_bool_int {
            let ok = norm.contains("INT")
                || norm.starts_with("SERIAL")
                || norm == "BIGSERIAL"
                || norm == "SMALLSERIAL"
                || norm.starts_with("BOOL");
            return if ok {
                Ok(())
            } else {
                Err(format!(
                    "#[column(bool_int)] expects an integer/boolean column, found '{sql_type}'"
                ))
            };
        }

        if field.column_spec.is_sql_enum {
            let ok = norm == "TEXT"
                || norm.contains("CHAR")
                || norm == "CLOB"
                || norm == "CITEXT"
                || norm == "NAME"
                || norm == "USER-DEFINED"
                || norm == "ENUM";
            return if ok {
                Ok(())
            } else {
                Err(format!(
                    "#[column(sql_enum)] expects a TEXT/VARCHAR/CHAR/CITEXT/ENUM column, found '{sql_type}'"
                ))
            };
        }

        let target_ty = field.column_spec.try_from.as_ref().unwrap_or(&field.ty);
        let Some(base) = extract_rust_base_ident(target_ty) else {
            return Ok(());
        };

        is_scalar_type_compatible(dialect, sql_type, &base)
    }

    fn is_scalar_type_compatible(
        dialect: &str,
        sql_type: &str,
        base: &str,
    ) -> Result<(), String> {
        let norm = normalized_sql_base(sql_type);
        if norm.is_empty() {
            return Ok(());
        }

        let ok = match base {
            "bool" => {
                norm.starts_with("BOOL") || (dialect == "sqlite" && norm.contains("INT"))
            }
            "i8" | "i16" | "i32" | "i64" | "isize" | "u8" | "u16" | "u32" | "u64" | "usize" => {
                norm.contains("INT")
                    || norm.contains("SERIAL")
                    || norm == "OID"
                    || norm == "NUMERIC"
                    || norm == "DECIMAL"
                    || norm == "NUMBER"
            }
            "f32" | "f64" => {
                norm == "REAL"
                    || norm.starts_with("FLOAT")
                    || norm.contains("DOUBLE")
                    || norm == "NUMERIC"
                    || norm == "DECIMAL"
            }
            "String" | "str" => {
                norm == "TEXT"
                    || norm.contains("CHAR")
                    || norm == "CLOB"
                    || norm == "CITEXT"
                    || norm == "NAME"
                    || norm == "UUID"
                    || norm.starts_with("JSON")
                    || norm.starts_with("TIMESTAMP")
                    || norm == "DATE"
                    || norm.starts_with("TIME")
                    || norm == "INET"
            }
            "Vec<u8>" | "[u8]" => {
                norm == "BYTEA" || norm == "BLOB" || norm.contains("BINARY")
            }
            _ => true,
        };

        if ok {
            Ok(())
        } else {
            Err(format!(
                "Rust type `{base}` may be incompatible with SQL column type '{sql_type}'"
            ))
        }
    }

    fn extract_clause_lhs_columns(clause: &str) -> Vec<String> {
        let mut cols = Vec::new();
        let bytes = clause.as_bytes();
        let len = bytes.len();
        let mut i = 0usize;

        while i < len {
            if bytes[i] == b'\'' {
                i += 1;
                while i < len {
                    if bytes[i] == b'\'' {
                        i += 1;
                        if i < len && bytes[i] == b'\'' {
                            i += 1;
                        } else {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
                continue;
            }
            if bytes[i] == b':' {
                i += 1;
                while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                continue;
            }
            if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' || bytes[i] == b'"' {
                let is_quoted = bytes[i] == b'"';
                if is_quoted {
                    i += 1;
                }
                let start = i;
                while i < len
                    && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'.')
                {
                    i += 1;
                }
                let token = &clause[start..i];
                if is_quoted && i < len && bytes[i] == b'"' {
                    i += 1;
                }
                let mut j = i;
                while j < len && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                let rest = &clause[j..];
                let rest_upper = rest.to_ascii_uppercase();
                let is_lhs = rest.starts_with('=')
                    || rest.starts_with("!=")
                    || rest.starts_with("<>")
                    || rest.starts_with("<=")
                    || rest.starts_with(">=")
                    || rest.starts_with('<')
                    || rest.starts_with('>')
                    || rest_upper.starts_with("IN ")
                    || rest_upper.starts_with("IN(")
                    || rest_upper.starts_with("LIKE ")
                    || rest_upper.starts_with("ILIKE ")
                    || rest_upper.starts_with("IS NULL")
                    || rest_upper.starts_with("IS NOT NULL");

                if is_lhs && !token.is_empty() {
                    let clean = token.trim_matches('"');
                    let bare = clean.split('.').next_back().unwrap_or(clean);
                    if validate_simple_ident(bare).is_ok()
                        && !matches!(
                            bare.to_ascii_uppercase().as_str(),
                            "AND" | "OR" | "NOT" | "NULL" | "TRUE" | "FALSE" | "WHERE"
                        )
                    {
                        cols.push(clean.to_string());
                    }
                }
                continue;
            }
            i += 1;
        }
        cols
    }

    pub(super) fn check_insertable_against(
        schema: &SnapshotSchema,
        table_raw: &str,
        fields: &[FieldInfo],
        on_conflict_targets: &[String],
        on_conflict_update_cols: &[String],
        returning_cols: &[String],
        span: Span,
    ) -> syn::Result<()> {
        let table = find_table(schema, table_raw, span)?;
        for field in fields {
            let col = find_column(table, &field.column, field.ident.span())?;
            if let Err(msg) = is_type_compatible(&schema.dialect, &col.data_type, field) {
                return Err(syn::Error::new_spanned(
                    &field.ident,
                    format!("schema-check on '{}.{}': {msg}", table.name, col.name),
                ));
            }
        }
        for col_name in on_conflict_targets
            .iter()
            .chain(on_conflict_update_cols.iter())
            .chain(returning_cols.iter())
        {
            let _ = find_column(table, col_name, span)?;
        }
        Ok(())
    }

    pub(super) struct UpdateableCheck<'a> {
        pub(super) table_raw: &'a str,
        pub(super) update_cols: &'a [String],
        pub(super) update_expr_cols: &'a [String],
        pub(super) where_clause: Option<&'a str>,
        pub(super) returning_cols: &'a [String],
        pub(super) fields: &'a [FieldInfo],
        pub(super) span: Span,
    }

    pub(super) fn check_updateable_against(
        schema: &SnapshotSchema,
        spec: &UpdateableCheck<'_>,
    ) -> syn::Result<()> {
        let table = find_table(schema, spec.table_raw, spec.span)?;
        for col_name in spec.update_cols {
            let col = find_column(table, col_name, spec.span)?;
            if let Some(field) = spec
                .fields
                .iter()
                .find(|f| f.column.eq_ignore_ascii_case(col_name))
                && let Err(msg) = is_type_compatible(&schema.dialect, &col.data_type, field)
            {
                return Err(syn::Error::new_spanned(
                    &field.ident,
                    format!("schema-check on '{}.{}': {msg}", table.name, col.name),
                ));
            }
        }
        for col_name in spec.update_expr_cols {
            let _ = find_column(table, col_name, spec.span)?;
        }
        if let Some(w) = spec.where_clause {
            for col_name in extract_clause_lhs_columns(w) {
                let _ = find_column(table, &col_name, spec.span)?;
            }
        }
        for field in spec.fields.iter().filter(|f| f.is_version) {
            let col = find_column(table, &field.column, field.ident.span())?;
            let norm = normalized_sql_base(&col.data_type);
            if !norm.is_empty()
                && !norm.contains("INT")
                && !norm.contains("SERIAL")
                && norm != "NUMERIC"
                && norm != "DECIMAL"
            {
                return Err(syn::Error::new_spanned(
                    &field.ident,
                    format!(
                        "schema-check: `#[version]` column '{}.{}' expects an integer SQL type, found '{}'",
                        table.name, col.name, col.data_type
                    ),
                ));
            }
        }
        for col_name in spec.returning_cols {
            let _ = find_column(table, col_name, spec.span)?;
        }
        Ok(())
    }

    pub(super) fn check_deletable_against(
        schema: &SnapshotSchema,
        table_raw: &str,
        where_clause: Option<&str>,
        returning_cols: &[String],
        span: Span,
    ) -> syn::Result<()> {
        let table = find_table(schema, table_raw, span)?;
        if let Some(w) = where_clause {
            for col_name in extract_clause_lhs_columns(w) {
                let _ = find_column(table, &col_name, span)?;
            }
        }
        for col_name in returning_cols {
            let _ = find_column(table, col_name, span)?;
        }
        Ok(())
    }

    pub(super) fn check_queryable_against(
        schema: &SnapshotSchema,
        table_raw: &str,
        select_clause: &str,
        has_joins: bool,
        has_custom_select: bool,
        where_clause: Option<&str>,
        span: Span,
    ) -> syn::Result<()> {
        let table = find_table(schema, table_raw, span)?;
        if has_joins {
            return Ok(());
        }
        if has_custom_select && select_clause.trim() != "*" && select_clause.trim() != ":cols" {
            for part in select_clause.split(',') {
                let trimmed = part.trim();
                let bare = trimmed.split('.').next_back().unwrap_or(trimmed).trim_matches('"');
                if validate_simple_ident(bare).is_ok() {
                    let _ = find_column(table, bare, span)?;
                }
            }
        }
        if let Some(w) = where_clause {
            for col_name in extract_clause_lhs_columns(w) {
                let _ = find_column(table, &col_name, span)?;
            }
        }
        Ok(())
    }

    pub(super) fn check_filterable_against(
        schema: &SnapshotSchema,
        table_raw: &str,
        has_joins: bool,
        filter_cols: &[(String, Span)],
        order_by_allowed: &[String],
        span: Span,
    ) -> syn::Result<()> {
        let table = find_table(schema, table_raw, span)?;
        if has_joins {
            return Ok(());
        }
        for (col_name, col_span) in filter_cols {
            let _ = find_column(table, col_name, *col_span)?;
        }
        for col_name in order_by_allowed {
            let _ = find_column(table, col_name, span)?;
        }
        Ok(())
    }

    pub(super) fn check_from_row_against(
        schema: &SnapshotSchema,
        table_raw: &str,
        fields: &[FieldInfo],
        span: Span,
    ) -> syn::Result<()> {
        let table = find_table(schema, table_raw, span)?;
        for field in fields {
            let col = find_column(table, &field.column, field.ident.span())?;
            if col.nullable && !field.is_option {
                return Err(syn::Error::new_spanned(
                    &field.ident,
                    format!(
                        "schema-check: column '{}.{}' is nullable in schema, expected `Option<...>`",
                        table.name, col.name
                    ),
                ));
            }
            if let Err(msg) = is_type_compatible(&schema.dialect, &col.data_type, field) {
                return Err(syn::Error::new_spanned(
                    &field.ident,
                    format!("schema-check on '{}.{}': {msg}", table.name, col.name),
                ));
            }
        }
        Ok(())
    }

    fn extract_rust_scalar_info(ty: &Type) -> Option<(bool, String)> {
        let mut current = ty;
        while let Type::Group(g) = current {
            current = &g.elem;
        }
        let is_option = if let Type::Path(tp) = current {
            tp.qself.is_none()
                && tp
                    .path
                    .segments
                    .last()
                    .is_some_and(|seg| seg.ident == "Option")
        } else {
            false
        };
        let base = extract_rust_base_ident(ty)?;
        match base.as_str() {
            "bool"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "isize"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "usize"
            | "f32"
            | "f64"
            | "String"
            | "str"
            | "Vec<u8>"
            | "[u8]" => Some((is_option, base)),
            _ => None,
        }
    }

    fn check_single_column_scalar_type(
        schema: &SnapshotSchema,
        table: &SnapshotTable,
        col: &SnapshotColumn,
        result_ty: Option<&Type>,
        span: Span,
    ) -> syn::Result<()> {
        let Some(ty) = result_ty else {
            return Ok(());
        };
        let Some((is_opt, base)) = extract_rust_scalar_info(ty) else {
            return Ok(());
        };
        if col.nullable && !is_opt {
            return Err(syn::Error::new(
                span,
                format!(
                    "schema-check: column '{}.{}' is nullable in schema, expected `Option<{base}>`",
                    table.name, col.name
                ),
            ));
        }
        if let Err(msg) = is_scalar_type_compatible(&schema.dialect, &col.data_type, &base) {
            return Err(syn::Error::new(
                span,
                format!("schema-check on '{}.{}': {msg}", table.name, col.name),
            ));
        }
        Ok(())
    }

    fn is_sqlite_implicit_rowid(dialect: &str, col: &str) -> bool {
        dialect == "sqlite"
            && (col.eq_ignore_ascii_case("rowid")
                || col.eq_ignore_ascii_case("_rowid_")
                || col.eq_ignore_ascii_case("oid"))
    }

    fn find_top_level_keyword(haystack_upper: &str, kw: &str) -> Option<usize> {
        let bytes = haystack_upper.as_bytes();
        let len = bytes.len();
        let kw_bytes = kw.as_bytes();
        let mut depth = 0usize;
        let mut in_single = false;
        let mut in_double = false;
        let mut i = 0usize;

        while i < len {
            let b = bytes[i];
            if in_single {
                if b == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                        continue;
                    }
                    in_single = false;
                }
                i += 1;
                continue;
            }
            if in_double {
                if b == b'"' {
                    if i + 1 < len && bytes[i + 1] == b'"' {
                        i += 2;
                        continue;
                    }
                    in_double = false;
                }
                i += 1;
                continue;
            }
            if depth == 0 && bytes[i..].starts_with(kw_bytes) {
                return Some(i);
            }
            match b {
                b'\'' => in_single = true,
                b'"' => in_double = true,
                b'(' => depth += 1,
                b')' => depth = depth.saturating_sub(1),
                _ => {}
            }
            i += 1;
        }
        None
    }

    fn split_top_level_commas(s: &str) -> Vec<&str> {
        let bytes = s.as_bytes();
        let len = bytes.len();
        let mut out = Vec::new();
        let mut start = 0usize;
        let mut depth = 0usize;
        let mut in_single = false;
        let mut in_double = false;
        let mut i = 0usize;

        while i < len {
            let b = bytes[i];
            if in_single {
                if b == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                        continue;
                    }
                    in_single = false;
                }
                i += 1;
                continue;
            }
            if in_double {
                if b == b'"' {
                    if i + 1 < len && bytes[i + 1] == b'"' {
                        i += 2;
                        continue;
                    }
                    in_double = false;
                }
                i += 1;
                continue;
            }
            match b {
                b'\'' => in_single = true,
                b'"' => in_double = true,
                b'(' => depth += 1,
                b')' => depth = depth.saturating_sub(1),
                b',' if depth == 0 => {
                    out.push(&s[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
            i += 1;
        }
        if start <= len && !s.is_empty() {
            out.push(&s[start..]);
        }
        out
    }

    fn is_subquery_open(after_open_paren: &str) -> bool {
        let trimmed = after_open_paren.trim_start();
        if trimmed.len() >= 6 && trimmed[..6].eq_ignore_ascii_case("SELECT") {
            let next = trimmed.as_bytes().get(6).copied();
            return next.is_none_or(|b| b.is_ascii_whitespace() || b == b'*' || b == b'(');
        }
        false
    }

    fn contains_subquery(sql: &str) -> bool {
        let bytes = sql.as_bytes();
        let len = bytes.len();
        let mut in_single = false;
        let mut in_double = false;
        let mut i = 0usize;

        while i < len {
            let b = bytes[i];
            if in_single {
                if b == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                        continue;
                    }
                    in_single = false;
                }
                i += 1;
                continue;
            }
            if in_double {
                if b == b'"' {
                    if i + 1 < len && bytes[i + 1] == b'"' {
                        i += 2;
                        continue;
                    }
                    in_double = false;
                }
                i += 1;
                continue;
            }
            match b {
                b'\'' => in_single = true,
                b'"' => in_double = true,
                b'(' if is_subquery_open(&sql[i + 1..]) => return true,
                _ => {
                    let is_boundary = i == 0
                        || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
                    if is_boundary
                        && i + 6 <= len
                        && sql[i..i + 6].eq_ignore_ascii_case("EXISTS")
                    {
                        let rest = sql[i + 6..].trim_start();
                        if rest.starts_with('(') {
                            return true;
                        }
                    }
                }
            }
            i += 1;
        }
        false
    }

    fn strip_subquery_parens(clause: &str) -> String {
        let bytes = clause.as_bytes();
        let len = bytes.len();
        let mut out = String::with_capacity(len);
        let mut in_single = false;
        let mut in_double = false;
        let mut i = 0usize;

        while i < len {
            let b = bytes[i];
            if in_single {
                if b == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        out.push_str("''");
                        i += 2;
                        continue;
                    }
                    in_single = false;
                }
                let ch = clause[i..].chars().next().expect("valid utf-8");
                out.push(ch);
                i += ch.len_utf8();
                continue;
            }
            if in_double {
                if b == b'"' {
                    if i + 1 < len && bytes[i + 1] == b'"' {
                        out.push_str("\"\"");
                        i += 2;
                        continue;
                    }
                    in_double = false;
                }
                let ch = clause[i..].chars().next().expect("valid utf-8");
                out.push(ch);
                i += ch.len_utf8();
                continue;
            }
            if b == b'\'' {
                in_single = true;
                out.push('\'');
                i += 1;
                continue;
            }
            if b == b'"' {
                in_double = true;
                out.push('"');
                i += 1;
                continue;
            }
            if b == b'(' && is_subquery_open(&clause[i + 1..]) {
                let mut depth = 1usize;
                let mut sub_single = false;
                let mut sub_double = false;
                i += 1;
                while i < len && depth > 0 {
                    let sb = bytes[i];
                    if sub_single {
                        if sb == b'\'' {
                            if i + 1 < len && bytes[i + 1] == b'\'' {
                                i += 2;
                                continue;
                            }
                            sub_single = false;
                        }
                    } else if sub_double {
                        if sb == b'"' {
                            if i + 1 < len && bytes[i + 1] == b'"' {
                                i += 2;
                                continue;
                            }
                            sub_double = false;
                        }
                    } else {
                        match sb {
                            b'\'' => sub_single = true,
                            b'"' => sub_double = true,
                            b'(' => depth += 1,
                            b')' => depth -= 1,
                            _ => {}
                        }
                    }
                    i += 1;
                }
                out.push_str("()");
                continue;
            }
            let ch = clause[i..].chars().next().expect("valid utf-8");
            out.push(ch);
            i += ch.len_utf8();
        }
        out
    }

    fn split_projection_alias(item: &str) -> (&str, Option<String>) {
        let bytes = item.as_bytes();
        let len = bytes.len();
        let mut depth = 0usize;
        let mut in_single = false;
        let mut in_double = false;
        let mut last_as: Option<usize> = None;
        let mut i = 0usize;

        while i < len {
            let b = bytes[i];
            if in_single {
                if b == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                        continue;
                    }
                    in_single = false;
                }
                i += 1;
                continue;
            }
            if in_double {
                if b == b'"' {
                    if i + 1 < len && bytes[i + 1] == b'"' {
                        i += 2;
                        continue;
                    }
                    in_double = false;
                }
                i += 1;
                continue;
            }
            match b {
                b'\'' => in_single = true,
                b'"' => in_double = true,
                b'(' => depth += 1,
                b')' => depth = depth.saturating_sub(1),
                _ if depth == 0
                    && i + 4 <= len
                    && bytes[i].is_ascii_whitespace()
                    && item[i + 1..i + 3].eq_ignore_ascii_case("AS")
                    && bytes[i + 3].is_ascii_whitespace() =>
                {
                    last_as = Some(i);
                }
                _ => {}
            }
            i += 1;
        }

        if let Some(pos) = last_as {
            let left = item[..pos].trim();
            let alias = item[pos + 3..].trim().trim_matches('"');
            if validate_simple_ident(alias).is_ok() {
                return (left, Some(alias.to_string()));
            }
        }
        (item.trim(), None)
    }

    fn strip_order_dir(part: &str) -> &str {
        let mut s = part.trim();
        loop {
            let upper = s.to_ascii_uppercase();
            if upper.ends_with(" NULLS FIRST") {
                s = s[..s.len() - " NULLS FIRST".len()].trim_end();
            } else if upper.ends_with(" NULLS LAST") {
                s = s[..s.len() - " NULLS LAST".len()].trim_end();
            } else if upper.ends_with(" ASC") {
                s = s[..s.len() - " ASC".len()].trim_end();
            } else if upper.ends_with(" DESC") {
                s = s[..s.len() - " DESC".len()].trim_end();
            } else {
                break;
            }
        }
        s
    }

    struct TableBinding<'a> {
        table: Option<&'a SnapshotTable>,
        qualifier: String,
        schema_qualifier: Option<String>,
    }

    struct ParsedFromClause<'a> {
        bindings: Vec<TableBinding<'a>>,
        on_clauses: Vec<&'a str>,
        using_clauses: Vec<&'a str>,
        has_opaque: bool,
    }

    enum FromTokenKind<'a> {
        Comma,
        Paren(&'a str),
        Word(&'a str),
        Other,
    }

    struct FromToken<'a> {
        kind: FromTokenKind<'a>,
        start: usize,
        end: usize,
    }

    fn clean_ident_segment(seg: &str) -> String {
        let trimmed = seg.trim();
        if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
            trimmed[1..trimmed.len() - 1].replace("\"\"", "\"")
        } else {
            trimmed.to_string()
        }
    }

    fn split_qualified_ref(raw: &str) -> Option<Vec<String>> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let bytes = trimmed.as_bytes();
        let len = bytes.len();
        let mut i = 0usize;
        let mut segs = Vec::with_capacity(3);

        while i < len {
            let seg = if bytes[i] == b'"' {
                i += 1;
                let start = i;
                while i < len {
                    if bytes[i] == b'"' {
                        if i + 1 < len && bytes[i + 1] == b'"' {
                            i += 2;
                        } else {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
                if i >= len || bytes[i] != b'"' {
                    return None;
                }
                let s = trimmed[start..i].replace("\"\"", "\"");
                i += 1;
                s
            } else {
                let start = i;
                while i < len && bytes[i] != b'.' {
                    i += 1;
                }
                trimmed[start..i].trim().to_string()
            };

            if validate_simple_ident(&seg).is_err() {
                return None;
            }
            segs.push(seg);
            if segs.len() > 3 {
                return None;
            }

            if i < len {
                if bytes[i] == b'.' {
                    i += 1;
                    if i >= len {
                        return None;
                    }
                } else {
                    return None;
                }
            }
        }

        Some(segs)
    }

    fn validate_wildcard_prefix(
        bindings: &[TableBinding<'_>],
        prefix: &str,
        full_expr: &str,
        span: Span,
    ) -> syn::Result<()> {
        let Some(segs) = split_qualified_ref(prefix) else {
            return Err(syn::Error::new(
                span,
                format!("schema-check: invalid table or alias qualifier in '{full_expr}'"),
            ));
        };
        match segs.as_slice() {
            [q] => {
                if bindings
                    .iter()
                    .any(|b| b.qualifier.eq_ignore_ascii_case(q))
                {
                    Ok(())
                } else {
                    Err(syn::Error::new(
                        span,
                        format!("schema-check: unknown table or alias '{q}' in '{full_expr}'"),
                    ))
                }
            }
            [sch, tbl] => {
                let target = format!("{sch}.{tbl}");
                if bindings.iter().any(|b| {
                    b.schema_qualifier
                        .as_deref()
                        .is_some_and(|sq| sq.eq_ignore_ascii_case(&target))
                }) {
                    Ok(())
                } else {
                    Err(syn::Error::new(
                        span,
                        format!(
                            "schema-check: unknown table or alias '{target}' in '{full_expr}'"
                        ),
                    ))
                }
            }
            _ => Err(syn::Error::new(
                span,
                format!("schema-check: invalid qualifier in '{full_expr}'"),
            )),
        }
    }

    fn resolve_column_ref<'a>(
        schema: &SnapshotSchema,
        bindings: &[TableBinding<'a>],
        has_opaque: bool,
        col_ref: &str,
        span: Span,
    ) -> syn::Result<Option<(&'a SnapshotTable, &'a SnapshotColumn)>> {
        let Some(segs) = split_qualified_ref(col_ref) else {
            return Ok(None);
        };
        match segs.as_slice() {
            [col] => {
                if is_sqlite_implicit_rowid(&schema.dialect, col) {
                    return Ok(None);
                }
                let mut matches: Vec<(&'a SnapshotTable, &'a SnapshotColumn)> = Vec::new();
                for b in bindings {
                    if let Some(tbl) = b.table
                        && let Some(c) = tbl.columns.iter().find(|c| c.name.eq_ignore_ascii_case(col))
                    {
                        matches.push((tbl, c));
                    }
                }
                if matches.len() == 1 {
                    return Ok(Some(matches[0]));
                }
                if matches.len() > 1 || has_opaque || bindings.is_empty() {
                    return Ok(None);
                }
                if bindings.len() == 1
                    && let Some(tbl) = bindings[0].table
                {
                    return Err(syn::Error::new(
                        span,
                        format!(
                            "schema-check: column '{col_ref}' does not exist on table '{}'",
                            tbl.name
                        ),
                    ));
                }
                let table_names: Vec<&str> = bindings
                    .iter()
                    .filter_map(|b| b.table.map(|t| t.name.as_str()))
                    .collect();
                Err(syn::Error::new(
                    span,
                    format!(
                        "schema-check: column '{col_ref}' does not exist on any table in query ({})",
                        table_names.join(", ")
                    ),
                ))
            }
            [qual, col] => {
                let matching: Vec<&TableBinding<'a>> = bindings
                    .iter()
                    .filter(|b| b.qualifier.eq_ignore_ascii_case(qual))
                    .collect();
                if matching.is_empty() {
                    return Err(syn::Error::new(
                        span,
                        format!("schema-check: unknown table or alias '{qual}' in '{col_ref}'"),
                    ));
                }
                for b in &matching {
                    if b.table.is_none() {
                        return Ok(None);
                    }
                }
                if is_sqlite_implicit_rowid(&schema.dialect, col) {
                    return Ok(None);
                }
                for b in &matching {
                    if let Some(tbl) = b.table
                        && let Some(found) =
                            tbl.columns.iter().find(|c| c.name.eq_ignore_ascii_case(col))
                    {
                        return Ok(Some((tbl, found)));
                    }
                }
                let tbl_name = matching[0]
                    .table
                    .map_or("", |t| t.name.as_str());
                Err(syn::Error::new(
                    span,
                    format!("schema-check: column '{col_ref}' does not exist on table '{tbl_name}'"),
                ))
            }
            [sch, tbl_name, col] => {
                let target = format!("{sch}.{tbl_name}");
                let Some(binding) = bindings.iter().find(|b| {
                    b.schema_qualifier
                        .as_deref()
                        .is_some_and(|sq| sq.eq_ignore_ascii_case(&target))
                }) else {
                    return Err(syn::Error::new(
                        span,
                        format!("schema-check: unknown table or alias '{target}' in '{col_ref}'"),
                    ));
                };
                let Some(tbl) = binding.table else {
                    return Ok(None);
                };
                if is_sqlite_implicit_rowid(&schema.dialect, col) {
                    return Ok(None);
                }
                let found = find_column(tbl, col, span)?;
                Ok(Some((tbl, found)))
            }
            _ => Ok(None),
        }
    }

    fn single_table_binding<'a>(
        table: &'a SnapshotTable,
        alias: Option<String>,
    ) -> TableBinding<'a> {
        if let Some(a) = alias {
            TableBinding {
                table: Some(table),
                qualifier: a,
                schema_qualifier: None,
            }
        } else {
            let schema_qualifier = if table.schema.is_empty() {
                None
            } else {
                Some(format!("{}.{}", table.schema, table.name))
            };
            TableBinding {
                table: Some(table),
                qualifier: table.name.clone(),
                schema_qualifier,
            }
        }
    }

    fn strip_select_modifiers(trimmed: &str) -> &str {
        let mut s = trimmed.trim_start();
        if s.len() >= 9 && s[..9].eq_ignore_ascii_case("DISTINCT ") {
            s = s[9..].trim_start();
            if s.len() >= 2
                && s[..2].eq_ignore_ascii_case("ON")
                && s.as_bytes()
                    .get(2)
                    .is_some_and(|b| b.is_ascii_whitespace() || *b == b'(')
            {
                let after_on = s[2..].trim_start();
                if let Some(after_open) = after_on.strip_prefix('(') {
                    let bytes = after_open.as_bytes();
                    let mut depth = 1usize;
                    let mut in_single = false;
                    let mut in_double = false;
                    let mut i = 0usize;
                    while i < bytes.len() && depth > 0 {
                        let b = bytes[i];
                        if in_single {
                            if b == b'\'' {
                                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                                    i += 2;
                                    continue;
                                }
                                in_single = false;
                            }
                        } else if in_double {
                            if b == b'"' {
                                if i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                                    i += 2;
                                    continue;
                                }
                                in_double = false;
                            }
                        } else {
                            match b {
                                b'\'' => in_single = true,
                                b'"' => in_double = true,
                                b'(' => depth += 1,
                                b')' => depth -= 1,
                                _ => {}
                            }
                        }
                        i += 1;
                    }
                    s = after_open[i..].trim_start();
                }
            }
        } else if s.len() >= 4 && s[..4].eq_ignore_ascii_case("ALL ") {
            s = s[4..].trim_start();
        }
        s
    }

    fn is_sql_scalar_keyword(ident: &str) -> bool {
        matches!(
            ident.to_ascii_uppercase().as_str(),
            "NULL"
                | "TRUE"
                | "FALSE"
                | "CURRENT_TIMESTAMP"
                | "CURRENT_DATE"
                | "CURRENT_TIME"
                | "LOCALTIME"
                | "LOCALTIMESTAMP"
                | "USER"
                | "CURRENT_USER"
                | "SESSION_USER"
        )
    }

    fn validate_projection_list(
        schema: &SnapshotSchema,
        bindings: &[TableBinding<'_>],
        has_opaque: bool,
        projection_raw: &str,
        result_ty: Option<&Type>,
        allow_scalar_check: bool,
        span: Span,
    ) -> syn::Result<Vec<String>> {
        let stripped = strip_select_modifiers(projection_raw.trim());
        if stripped == "*" || stripped == "1" {
            return Ok(Vec::new());
        }
        let items = split_top_level_commas(stripped);
        let single = items.len() == 1;
        let tuple_elems = match result_ty {
            Some(Type::Tuple(tup)) if tup.elems.len() == items.len() => Some(&tup.elems),
            _ => None,
        };
        let mut aliases = Vec::new();
        for (idx, expr) in items.iter().enumerate() {
            let (left, alias) = split_projection_alias(expr);
            if let Some(a) = alias {
                aliases.push(a);
            }
            if left == "*" || left.contains('(') || left.contains(' ') {
                continue;
            }
            if let Some(prefix) = left.strip_suffix(".*") {
                validate_wildcard_prefix(bindings, prefix, left, span)?;
                continue;
            }
            let left_no_cast = left.split("::").next().unwrap_or(left).trim();
            if left_no_cast.is_empty()
                || left_no_cast.starts_with('\'')
                || left_no_cast.starts_with('$')
                || left_no_cast.starts_with('?')
                || left_no_cast.starts_with(':')
                || is_sql_scalar_keyword(left_no_cast)
            {
                continue;
            }
            if let Some((table, col)) =
                resolve_column_ref(schema, bindings, has_opaque, left_no_cast, span)?
                && allow_scalar_check
            {
                if let Some(elems) = tuple_elems {
                    check_single_column_scalar_type(
                        schema,
                        table,
                        col,
                        Some(&elems[idx]),
                        span,
                    )?;
                } else if single {
                    check_single_column_scalar_type(schema, table, col, result_ty, span)?;
                }
            }
        }
        Ok(aliases)
    }

    fn validate_returning_clause(
        schema: &SnapshotSchema,
        bindings: &[TableBinding<'_>],
        normalized: &str,
        upper: &str,
        result_ty: Option<&Type>,
        span: Span,
    ) -> syn::Result<()> {
        if let Some(ret_idx) = find_top_level_keyword(upper, " RETURNING ") {
            let tail = &normalized[ret_idx + " RETURNING ".len()..];
            let _ = validate_projection_list(
                schema,
                bindings,
                false,
                tail,
                result_ty,
                true,
                span,
            )?;
        }
        Ok(())
    }

    fn is_non_column_order_or_group_expr(expr: &str) -> bool {
        if expr.is_empty()
            || expr.contains('(')
            || expr.contains(')')
            || expr.chars().any(|c| {
                c.is_whitespace() || matches!(c, '+' | '-' | '*' | '/' | '=' | '<' | '>' | '|')
            })
            || expr.chars().all(|c| c.is_ascii_digit())
        {
            return true;
        }
        matches!(
            expr.to_ascii_uppercase().as_str(),
            "CASE"
                | "NULL"
                | "TRUE"
                | "FALSE"
                | "NOT"
                | "EXISTS"
                | "COALESCE"
                | "LOWER"
                | "UPPER"
                | "CAST"
                | "EXTRACT"
                | "CURRENT_TIMESTAMP"
                | "CURRENT_DATE"
        )
    }

    fn validate_group_and_order_columns(
        schema: &SnapshotSchema,
        bindings: &[TableBinding<'_>],
        has_opaque: bool,
        normalized: &str,
        upper: &str,
        aliases: &[String],
        span: Span,
    ) -> syn::Result<()> {
        if let Some(gb_idx) = find_top_level_keyword(upper, " GROUP BY ") {
            let tail = &normalized[gb_idx + " GROUP BY ".len()..];
            let up = tail.to_ascii_uppercase();
            let end = [
                " HAVING ",
                " ORDER BY ",
                " LIMIT ",
                " OFFSET ",
                " RETURNING ",
                " FOR UPDATE",
                " FOR NO KEY",
                " FOR SHARE",
                " FOR KEY",
                " WINDOW ",
                " FETCH ",
            ]
            .iter()
            .filter_map(|kw| find_top_level_keyword(&up, kw))
            .min()
            .unwrap_or(tail.len());
            for part in split_top_level_commas(&tail[..end]) {
                let expr = part.trim();
                if is_non_column_order_or_group_expr(expr) {
                    continue;
                }
                let bare = clean_ident_segment(expr);
                if !expr.contains('.') && aliases.iter().any(|a| a.eq_ignore_ascii_case(&bare)) {
                    continue;
                }
                let _ = resolve_column_ref(schema, bindings, has_opaque, expr, span)?;
            }
        }
        if let Some(ob_idx) = find_top_level_keyword(upper, " ORDER BY ") {
            let tail = &normalized[ob_idx + " ORDER BY ".len()..];
            let up = tail.to_ascii_uppercase();
            let end = [
                " LIMIT ",
                " OFFSET ",
                " RETURNING ",
                " FOR UPDATE",
                " FOR NO KEY",
                " FOR SHARE",
                " FOR KEY",
                " FETCH ",
            ]
            .iter()
            .filter_map(|kw| find_top_level_keyword(&up, kw))
            .min()
            .unwrap_or(tail.len());
            for part in split_top_level_commas(&tail[..end]) {
                let expr = strip_order_dir(part);
                if is_non_column_order_or_group_expr(expr) {
                    continue;
                }
                let bare = clean_ident_segment(expr);
                if !expr.contains('.') && aliases.iter().any(|a| a.eq_ignore_ascii_case(&bare)) {
                    continue;
                }
                let _ = resolve_column_ref(schema, bindings, has_opaque, expr, span)?;
            }
        }
        Ok(())
    }

    fn extract_clause_qualified_columns(clause: &str) -> Vec<String> {
        let mut cols = Vec::new();
        let bytes = clause.as_bytes();
        let len = bytes.len();
        let mut i = 0usize;

        while i < len {
            if bytes[i] == b'\'' {
                i += 1;
                while i < len {
                    if bytes[i] == b'\'' {
                        i += 1;
                        if i < len && bytes[i] == b'\'' {
                            i += 1;
                        } else {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
                continue;
            }
            if bytes[i] == b':' {
                if i + 1 < len && bytes[i + 1] == b':' {
                    i += 2;
                    while i < len && bytes[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    while i < len {
                        if bytes[i] == b'"' {
                            i += 1;
                            while i < len {
                                if bytes[i] == b'"' {
                                    i += 1;
                                    if i < len && bytes[i] == b'"' {
                                        i += 1;
                                    } else {
                                        break;
                                    }
                                } else {
                                    i += 1;
                                }
                            }
                        } else if bytes[i].is_ascii_alphanumeric()
                            || matches!(bytes[i], b'_' | b'.' | b'[' | b']')
                        {
                            i += 1;
                        } else {
                            break;
                        }
                    }
                } else {
                    i += 1;
                    while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                        i += 1;
                    }
                }
                continue;
            }
            let prev_ok = i == 0
                || !(bytes[i - 1].is_ascii_alphanumeric()
                    || matches!(bytes[i - 1], b'_' | b'.' | b']' | b')' | b'$' | b'?'));
            if prev_ok && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' || bytes[i] == b'"') {
                let start = i;
                let mut seg_count = 0usize;
                let mut valid = true;
                loop {
                    if i >= len {
                        valid = false;
                        break;
                    }
                    if bytes[i] == b'"' {
                        i += 1;
                        while i < len {
                            if bytes[i] == b'"' {
                                i += 1;
                                if i < len && bytes[i] == b'"' {
                                    i += 1;
                                } else {
                                    break;
                                }
                            } else {
                                i += 1;
                            }
                        }
                        seg_count += 1;
                    } else if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
                        i += 1;
                        while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                            i += 1;
                        }
                        seg_count += 1;
                    } else {
                        valid = false;
                        break;
                    }
                    if i < len && bytes[i] == b'.' {
                        i += 1;
                        if seg_count >= 3 {
                            valid = false;
                            break;
                        }
                    } else {
                        break;
                    }
                }
                if valid && seg_count >= 2 {
                    let token = &clause[start..i];
                    let mut j = i;
                    while j < len && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j >= len || bytes[j] != b'(' {
                        cols.push(token.to_string());
                    }
                }
                continue;
            }
            i += 1;
        }
        cols
    }

    fn validate_clause_columns(
        schema: &SnapshotSchema,
        bindings: &[TableBinding<'_>],
        has_opaque: bool,
        clause: &str,
        check_qualified_rhs: bool,
        span: Span,
    ) -> syn::Result<()> {
        let cleaned = strip_subquery_parens(clause);
        for col in extract_clause_lhs_columns(&cleaned) {
            let _ = resolve_column_ref(schema, bindings, has_opaque, &col, span)?;
        }
        if check_qualified_rhs {
            for col in extract_clause_qualified_columns(&cleaned) {
                let _ = resolve_column_ref(schema, bindings, has_opaque, &col, span)?;
            }
        }
        Ok(())
    }

    fn tokenize_from_clause(from_clause: &str) -> Vec<FromToken<'_>> {
        let bytes = from_clause.as_bytes();
        let len = bytes.len();
        let mut tokens = Vec::new();
        let mut i = 0usize;

        while i < len {
            if bytes[i].is_ascii_whitespace() {
                i += 1;
                continue;
            }
            if bytes[i] == b',' {
                tokens.push(FromToken {
                    kind: FromTokenKind::Comma,
                    start: i,
                    end: i + 1,
                });
                i += 1;
                continue;
            }
            if bytes[i] == b'(' {
                let start = i;
                i += 1;
                let mut depth = 1usize;
                let mut in_single = false;
                let mut in_double = false;
                while i < len && depth > 0 {
                    let b = bytes[i];
                    if in_single {
                        if b == b'\'' {
                            if i + 1 < len && bytes[i + 1] == b'\'' {
                                i += 2;
                                continue;
                            }
                            in_single = false;
                        }
                    } else if in_double {
                        if b == b'"' {
                            if i + 1 < len && bytes[i + 1] == b'"' {
                                i += 2;
                                continue;
                            }
                            in_double = false;
                        }
                    } else {
                        match b {
                            b'\'' => in_single = true,
                            b'"' => in_double = true,
                            b'(' => depth += 1,
                            b')' => depth -= 1,
                            _ => {}
                        }
                    }
                    i += 1;
                }
                tokens.push(FromToken {
                    kind: FromTokenKind::Paren(&from_clause[start..i]),
                    start,
                    end: i,
                });
                continue;
            }
            if bytes[i] == b'\'' {
                let start = i;
                i += 1;
                while i < len {
                    if bytes[i] == b'\'' {
                        i += 1;
                        if i < len && bytes[i] == b'\'' {
                            i += 1;
                        } else {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
                tokens.push(FromToken {
                    kind: FromTokenKind::Other,
                    start,
                    end: i,
                });
                continue;
            }
            if bytes[i] == b'"'
                || bytes[i].is_ascii_alphanumeric()
                || matches!(bytes[i], b'_' | b'$' | b'?')
            {
                let start = i;
                while i < len {
                    if bytes[i] == b'"' {
                        i += 1;
                        while i < len {
                            if bytes[i] == b'"' {
                                i += 1;
                                if i < len && bytes[i] == b'"' {
                                    i += 1;
                                } else {
                                    break;
                                }
                            } else {
                                i += 1;
                            }
                        }
                    } else if bytes[i].is_ascii_alphanumeric()
                        || matches!(bytes[i], b'_' | b'.' | b'$' | b'?')
                    {
                        i += 1;
                    } else {
                        break;
                    }
                }
                tokens.push(FromToken {
                    kind: FromTokenKind::Word(&from_clause[start..i]),
                    start,
                    end: i,
                });
                continue;
            }
            let start = i;
            i += 1;
            tokens.push(FromToken {
                kind: FromTokenKind::Other,
                start,
                end: i,
            });
        }

        tokens
    }

    fn is_join_modifier(word: &str) -> bool {
        matches!(
            word.to_ascii_uppercase().as_str(),
            "INNER" | "LEFT" | "RIGHT" | "FULL" | "CROSS" | "NATURAL" | "OUTER"
        )
    }

    fn is_join_keyword(word: &str) -> bool {
        word.eq_ignore_ascii_case("JOIN") || word.eq_ignore_ascii_case("STRAIGHT_JOIN")
    }

    fn join_prefix_len(tokens: &[FromToken<'_>]) -> Option<usize> {
        let mut i = 0usize;
        while i < tokens.len() {
            match tokens[i].kind {
                FromTokenKind::Word(w) if is_join_keyword(w) => return Some(i + 1),
                FromTokenKind::Word(w) if is_join_modifier(w) => i += 1,
                _ => return None,
            }
        }
        None
    }

    fn is_from_clause_keyword(word: &str) -> bool {
        is_join_keyword(word)
            || is_join_modifier(word)
            || matches!(
                word.to_ascii_uppercase().as_str(),
                "ON" | "USING"
                    | "WHERE"
                    | "GROUP"
                    | "HAVING"
                    | "ORDER"
                    | "LIMIT"
                    | "OFFSET"
                    | "RETURNING"
                    | "UNION"
                    | "INTERSECT"
                    | "EXCEPT"
                    | "FOR"
                    | "WINDOW"
                    | "FETCH"
                    | "SET"
                    | "VALUES"
                    | "WITH"
                    | "AS"
            )
    }

    fn parse_optional_alias(tokens: &[FromToken<'_>], pos: &mut usize) -> Option<String> {
        match tokens.get(*pos).map(|t| &t.kind) {
            Some(FromTokenKind::Word(w)) if w.eq_ignore_ascii_case("AS") => {
                if let Some(FromTokenKind::Word(alias_raw)) =
                    tokens.get(*pos + 1).map(|t| &t.kind)
                {
                    let clean = clean_ident_segment(alias_raw);
                    *pos += 2;
                    return Some(clean);
                }
                None
            }
            Some(FromTokenKind::Word(w)) if !is_from_clause_keyword(w) => {
                let clean = clean_ident_segment(w);
                *pos += 1;
                Some(clean)
            }
            _ => None,
        }
    }

    fn parse_from_bindings<'a>(
        schema: &'a SnapshotSchema,
        from_clause: &'a str,
        span: Span,
    ) -> syn::Result<ParsedFromClause<'a>> {
        let tokens = tokenize_from_clause(from_clause);
        let mut pos = 0usize;
        let mut bindings = Vec::new();
        let mut on_clauses = Vec::new();
        let mut using_clauses = Vec::new();
        let mut has_opaque = false;

        while pos < tokens.len() {
            while matches!(
                tokens.get(pos).map(|t| &t.kind),
                Some(FromTokenKind::Word(w))
                    if w.eq_ignore_ascii_case("ONLY") || w.eq_ignore_ascii_case("LATERAL")
            ) {
                pos += 1;
            }
            if pos >= tokens.len() {
                break;
            }

            match tokens[pos].kind {
                FromTokenKind::Paren(_) => {
                    pos += 1;
                    has_opaque = true;
                    if let Some(alias) = parse_optional_alias(&tokens, &mut pos) {
                        bindings.push(TableBinding {
                            table: None,
                            qualifier: alias,
                            schema_qualifier: None,
                        });
                    }
                }
                FromTokenKind::Word(table_raw) => {
                    pos += 1;
                    if matches!(
                        tokens.get(pos).map(|t| &t.kind),
                        Some(FromTokenKind::Paren(_))
                    ) {
                        pos += 1;
                        has_opaque = true;
                        if let Some(alias) = parse_optional_alias(&tokens, &mut pos) {
                            bindings.push(TableBinding {
                                table: None,
                                qualifier: alias,
                                schema_qualifier: None,
                            });
                        }
                    } else {
                        let table = find_table(schema, table_raw, span)?;
                        let alias = parse_optional_alias(&tokens, &mut pos);
                        if let Some(alias_name) = alias {
                            bindings.push(TableBinding {
                                table: Some(table),
                                qualifier: alias_name,
                                schema_qualifier: None,
                            });
                        } else if let Some((opt_sch, bare_tbl)) =
                            extract_bare_table_name(table_raw)
                        {
                            let schema_qualifier = opt_sch.map(|s| format!("{s}.{bare_tbl}"));
                            bindings.push(TableBinding {
                                table: Some(table),
                                qualifier: bare_tbl,
                                schema_qualifier,
                            });
                        } else {
                            bindings.push(TableBinding {
                                table: Some(table),
                                qualifier: table.name.clone(),
                                schema_qualifier: None,
                            });
                        }
                    }
                }
                _ => {
                    pos += 1;
                    continue;
                }
            }

            if matches!(
                tokens.get(pos).map(|t| &t.kind),
                Some(FromTokenKind::Word(w)) if w.eq_ignore_ascii_case("ON")
            ) {
                pos += 1;
                let cond_start = tokens.get(pos).map(|t| t.start);
                while pos < tokens.len()
                    && !matches!(tokens[pos].kind, FromTokenKind::Comma)
                    && join_prefix_len(&tokens[pos..]).is_none()
                {
                    pos += 1;
                }
                if let Some(cs) = cond_start
                    && pos > 0
                    && tokens[pos - 1].end >= cs
                {
                    on_clauses.push(&from_clause[cs..tokens[pos - 1].end]);
                }
            } else if matches!(
                tokens.get(pos).map(|t| &t.kind),
                Some(FromTokenKind::Word(w)) if w.eq_ignore_ascii_case("USING")
            ) {
                pos += 1;
                if let Some(FromTokenKind::Paren(inner)) = tokens.get(pos).map(|t| &t.kind) {
                    let trimmed = inner
                        .strip_prefix('(')
                        .and_then(|s| s.strip_suffix(')'))
                        .unwrap_or(inner);
                    using_clauses.push(trimmed);
                    pos += 1;
                }
            }

            if matches!(tokens.get(pos).map(|t| &t.kind), Some(FromTokenKind::Comma)) {
                pos += 1;
            } else if let Some(jlen) = join_prefix_len(&tokens[pos..]) {
                pos += jlen;
            } else {
                while pos < tokens.len()
                    && !matches!(tokens[pos].kind, FromTokenKind::Comma)
                    && join_prefix_len(&tokens[pos..]).is_none()
                {
                    pos += 1;
                }
                if matches!(tokens.get(pos).map(|t| &t.kind), Some(FromTokenKind::Comma)) {
                    pos += 1;
                } else if let Some(jlen) = join_prefix_len(&tokens[pos..]) {
                    pos += jlen;
                }
            }
        }

        Ok(ParsedFromClause {
            bindings,
            on_clauses,
            using_clauses,
            has_opaque,
        })
    }

    fn extract_single_table_alias(after_table: &str, stop_keywords: &[&str]) -> Option<String> {
        let mut iter = after_table.split_whitespace();
        let first = iter.next()?;
        let candidate = if first.eq_ignore_ascii_case("AS") {
            iter.next()?
        } else {
            first
        };
        if candidate.starts_with('(') {
            return None;
        }
        let cleaned = clean_ident_segment(candidate);
        if stop_keywords
            .iter()
            .any(|kw| cleaned.eq_ignore_ascii_case(kw))
        {
            return None;
        }
        if validate_simple_ident(&cleaned).is_ok() {
            Some(cleaned)
        } else {
            None
        }
    }

    pub(super) fn check_inline_sql_against_snapshot(
        schema: &SnapshotSchema,
        sql: &str,
        result_ty: Option<&Type>,
        span: Span,
    ) -> syn::Result<()> {
        let normalized = sql.split_whitespace().collect::<Vec<_>>().join(" ");
        let normalized = normalized.trim_end_matches(';').trim_end().to_string();
        let upper = normalized.to_ascii_uppercase();

        if upper.starts_with("WITH ")
            || find_top_level_keyword(&upper, " UNION ").is_some()
            || find_top_level_keyword(&upper, " INTERSECT ").is_some()
            || find_top_level_keyword(&upper, " EXCEPT ").is_some()
        {
            return Ok(());
        }

        if let Some(after_from_idx) = find_top_level_keyword(&upper, " FROM ") {
            if upper.starts_with("SELECT ") {
                let select_part = &normalized["SELECT ".len()..after_from_idx];
                let after_from = normalized[after_from_idx + " FROM ".len()..].trim_start();
                let from_clause = trim_sql_tail_with_where(after_from);
                if from_clause.trim().is_empty() {
                    return Ok(());
                }
                let parsed_from = parse_from_bindings(schema, from_clause, span)?;
                if parsed_from.bindings.is_empty() && !parsed_from.has_opaque {
                    return Ok(());
                }
                let allow_scalar = find_top_level_keyword(&upper, " GROUP BY ").is_none()
                    && !contains_subquery(select_part);
                let aliases = validate_projection_list(
                    schema,
                    &parsed_from.bindings,
                    parsed_from.has_opaque,
                    select_part,
                    result_ty,
                    allow_scalar,
                    span,
                )?;
                for on_clause in &parsed_from.on_clauses {
                    validate_clause_columns(
                        schema,
                        &parsed_from.bindings,
                        parsed_from.has_opaque,
                        on_clause,
                        true,
                        span,
                    )?;
                }
                for using_clause in &parsed_from.using_clauses {
                    for raw_col in split_top_level_commas(using_clause) {
                        let col = clean_ident_segment(raw_col);
                        if validate_simple_ident(&col).is_ok() {
                            let _ = resolve_column_ref(
                                schema,
                                &parsed_from.bindings,
                                parsed_from.has_opaque,
                                &col,
                                span,
                            )?;
                        }
                    }
                }
                if let Some(where_idx) = find_top_level_keyword(&upper, " WHERE ") {
                    let tail = &normalized[where_idx + " WHERE ".len()..];
                    let clause = trim_sql_tail(tail);
                    validate_clause_columns(
                        schema,
                        &parsed_from.bindings,
                        parsed_from.has_opaque,
                        clause,
                        true,
                        span,
                    )?;
                }
                validate_group_and_order_columns(
                    schema,
                    &parsed_from.bindings,
                    parsed_from.has_opaque,
                    &normalized,
                    &upper,
                    &aliases,
                    span,
                )?;
                return Ok(());
            }
            if upper.starts_with("DELETE FROM ") {
                let after_from = normalized["DELETE FROM ".len()..].trim_start();
                let Some(table_token) = after_from.split_whitespace().next() else {
                    return Ok(());
                };
                let table = find_table(schema, table_token, span)?;
                let after_table = after_from[table_token.len()..].trim_start();
                let alias = extract_single_table_alias(after_table, &["USING", "WHERE", "RETURNING"]);
                let bindings = [single_table_binding(table, alias)];
                let has_using = find_top_level_keyword(&upper, " USING ").is_some();
                if !has_using
                    && let Some(where_idx) = find_top_level_keyword(&upper, " WHERE ")
                {
                    let tail = &normalized[where_idx + " WHERE ".len()..];
                    let clause = trim_sql_tail(tail);
                    validate_clause_columns(schema, &bindings, false, clause, true, span)?;
                }
                validate_returning_clause(schema, &bindings, &normalized, &upper, result_ty, span)?;
                return Ok(());
            }
        }

        if upper.starts_with("INSERT INTO ") {
            let after_into = normalized["INSERT INTO ".len()..].trim_start();
            let table_end = after_into
                .find(|c: char| c.is_whitespace() || c == '(')
                .unwrap_or(after_into.len());
            let table_token = &after_into[..table_end];
            if table_token.is_empty() {
                return Ok(());
            }
            let table = find_table(schema, table_token, span)?;
            let mut rest = after_into[table_end..].trim_start();
            let mut alias = None;
            if rest.len() >= 3 && rest[..3].eq_ignore_ascii_case("AS ") {
                let after_as = rest[3..].trim_start();
                let end = after_as
                    .find(|c: char| c.is_whitespace() || c == '(')
                    .unwrap_or(after_as.len());
                let cand = clean_ident_segment(&after_as[..end]);
                if validate_simple_ident(&cand).is_ok() {
                    alias = Some(cand);
                }
                rest = after_as[end..].trim_start();
            }
            let bindings = [single_table_binding(table, alias)];
            if let Some(after_open) = rest.strip_prefix('(')
                && let Some(close_idx) = after_open.find(')')
            {
                for raw_col in after_open[..close_idx].split(',') {
                    let col = raw_col.trim().trim_matches('"');
                    if validate_simple_ident(col).is_ok() {
                        let _ = find_column(table, col, span)?;
                    }
                }
            }
            if let Some(oc_idx) = find_top_level_keyword(&upper, " ON CONFLICT") {
                let after_oc = &normalized[oc_idx + " ON CONFLICT".len()..].trim_start();
                if let Some(after_open) = after_oc.strip_prefix('(')
                    && let Some(close_idx) = after_open.find(')')
                {
                    for raw_col in after_open[..close_idx].split(',') {
                        let col = raw_col.trim().trim_matches('"');
                        if validate_simple_ident(col).is_ok() {
                            let _ = find_column(table, col, span)?;
                        }
                    }
                }
                let after_oc_upper = after_oc.to_ascii_uppercase();
                if let Some(du_idx) = find_top_level_keyword(&after_oc_upper, " DO UPDATE SET ") {
                    let after_set = &after_oc[du_idx + " DO UPDATE SET ".len()..];
                    let set_upper = after_set.to_ascii_uppercase();
                    let end_idx = find_top_level_keyword(&set_upper, " WHERE ")
                        .or_else(|| find_top_level_keyword(&set_upper, " RETURNING "))
                        .unwrap_or(after_set.len());
                    let cleaned_set = strip_subquery_parens(&after_set[..end_idx]);
                    for col in extract_clause_lhs_columns(&cleaned_set) {
                        let _ = find_column(table, &col, span)?;
                    }
                }
            }
            validate_returning_clause(schema, &bindings, &normalized, &upper, result_ty, span)?;
            return Ok(());
        }

        if upper.starts_with("UPDATE ") {
            let after_update = normalized["UPDATE ".len()..].trim_start();
            let Some(table_token) = after_update.split_whitespace().next() else {
                return Ok(());
            };
            let table = find_table(schema, table_token, span)?;
            let after_table = after_update[table_token.len()..].trim_start();
            let alias = extract_single_table_alias(after_table, &["SET", "FROM", "WHERE", "RETURNING"]);
            let bindings = [single_table_binding(table, alias)];
            let has_from = find_top_level_keyword(&upper, " FROM ").is_some();
            if let Some(set_idx) = find_top_level_keyword(&upper, " SET ") {
                let after_set = &normalized[set_idx + " SET ".len()..];
                let set_upper = after_set.to_ascii_uppercase();
                let end_idx = [
                    find_top_level_keyword(&set_upper, " FROM "),
                    find_top_level_keyword(&set_upper, " WHERE "),
                    find_top_level_keyword(&set_upper, " RETURNING "),
                ]
                .into_iter()
                .flatten()
                .min()
                .unwrap_or(after_set.len());
                let set_clause = strip_subquery_parens(&after_set[..end_idx]);
                for col in extract_clause_lhs_columns(&set_clause) {
                    let _ = find_column(table, &col, span)?;
                }
            }
            if !has_from
                && let Some(where_idx) = find_top_level_keyword(&upper, " WHERE ")
            {
                let tail = &normalized[where_idx + " WHERE ".len()..];
                let clause = trim_sql_tail(tail);
                validate_clause_columns(schema, &bindings, false, clause, true, span)?;
            }
            validate_returning_clause(schema, &bindings, &normalized, &upper, result_ty, span)?;
        }

        Ok(())
    }

    fn trim_sql_tail_with_where(tail: &str) -> &str {
        let up = tail.to_ascii_uppercase();
        let cut = [
            " WHERE ",
            " GROUP BY ",
            " HAVING ",
            " ORDER BY ",
            " LIMIT ",
            " OFFSET ",
            " RETURNING ",
            " FOR UPDATE",
            " FOR NO KEY",
            " FOR SHARE",
            " FOR KEY",
            " WINDOW ",
            " FETCH ",
        ]
        .iter()
        .filter_map(|kw| find_top_level_keyword(&up, kw))
        .min()
        .unwrap_or(tail.len());
        &tail[..cut]
    }

    fn trim_sql_tail(tail: &str) -> &str {
        let up = tail.to_ascii_uppercase();
        let cut = [
            " GROUP BY ",
            " HAVING ",
            " ORDER BY ",
            " LIMIT ",
            " OFFSET ",
            " RETURNING ",
            " FOR UPDATE",
            " FOR NO KEY",
            " FOR SHARE",
            " FOR KEY",
            " WINDOW ",
            " FETCH ",
        ]
        .iter()
        .filter_map(|kw| find_top_level_keyword(&up, kw))
        .min()
        .unwrap_or(tail.len());
        &tail[..cut]
    }

    pub(crate) fn validate_insertable(
        table_raw: &str,
        fields: &[FieldInfo],
        on_conflict_targets: &[String],
        on_conflict_update_cols: &[String],
        returning_cols: &[String],
        span: Span,
    ) -> syn::Result<TokenStream> {
        match load_context(span)? {
            ActiveContext::Off => Ok(TokenStream::new()),
            ActiveContext::Snapshot { schema, tracker } => {
                check_insertable_against(
                    &schema,
                    table_raw,
                    fields,
                    on_conflict_targets,
                    on_conflict_update_cols,
                    returning_cols,
                    span,
                )?;
                Ok(tracker)
            }
            ActiveContext::Live { schema, .. } => {
                check_insertable_against(
                    &schema,
                    table_raw,
                    fields,
                    on_conflict_targets,
                    on_conflict_update_cols,
                    returning_cols,
                    span,
                )?;
                Ok(TokenStream::new())
            }
        }
    }

    pub(crate) fn validate_updateable(
        table_raw: &str,
        update_cols: &[String],
        update_expr_cols: &[String],
        where_clause: Option<&str>,
        returning_cols: &[String],
        fields: &[FieldInfo],
        span: Span,
    ) -> syn::Result<TokenStream> {
        let spec = UpdateableCheck {
            table_raw,
            update_cols,
            update_expr_cols,
            where_clause,
            returning_cols,
            fields,
            span,
        };
        match load_context(span)? {
            ActiveContext::Off => Ok(TokenStream::new()),
            ActiveContext::Snapshot { schema, tracker } => {
                check_updateable_against(&schema, &spec)?;
                Ok(tracker)
            }
            ActiveContext::Live { schema, .. } => {
                check_updateable_against(&schema, &spec)?;
                Ok(TokenStream::new())
            }
        }
    }

    pub(crate) fn validate_deletable(
        table_raw: &str,
        where_clause: Option<&str>,
        returning_cols: &[String],
        span: Span,
    ) -> syn::Result<TokenStream> {
        match load_context(span)? {
            ActiveContext::Off => Ok(TokenStream::new()),
            ActiveContext::Snapshot { schema, tracker } => {
                check_deletable_against(&schema, table_raw, where_clause, returning_cols, span)?;
                Ok(tracker)
            }
            ActiveContext::Live { schema, .. } => {
                check_deletable_against(&schema, table_raw, where_clause, returning_cols, span)?;
                Ok(TokenStream::new())
            }
        }
    }

    pub(crate) fn validate_queryable(
        table_raw: &str,
        select_clause: &str,
        has_joins: bool,
        has_custom_select: bool,
        _fields: &[FieldInfo],
        where_clause: Option<&str>,
        span: Span,
    ) -> syn::Result<TokenStream> {
        match load_context(span)? {
            ActiveContext::Off => Ok(TokenStream::new()),
            ActiveContext::Snapshot { schema, tracker } => {
                check_queryable_against(
                    &schema,
                    table_raw,
                    select_clause,
                    has_joins,
                    has_custom_select,
                    where_clause,
                    span,
                )?;
                Ok(tracker)
            }
            ActiveContext::Live { schema, .. } => {
                check_queryable_against(
                    &schema,
                    table_raw,
                    select_clause,
                    has_joins,
                    has_custom_select,
                    where_clause,
                    span,
                )?;
                Ok(TokenStream::new())
            }
        }
    }

    pub(crate) fn validate_filterable(
        table_raw: &str,
        has_joins: bool,
        filter_cols: &[(String, Span)],
        order_by_allowed: &[String],
        span: Span,
    ) -> syn::Result<TokenStream> {
        match load_context(span)? {
            ActiveContext::Off => Ok(TokenStream::new()),
            ActiveContext::Snapshot { schema, tracker } => {
                check_filterable_against(
                    &schema,
                    table_raw,
                    has_joins,
                    filter_cols,
                    order_by_allowed,
                    span,
                )?;
                Ok(tracker)
            }
            ActiveContext::Live { schema, .. } => {
                check_filterable_against(
                    &schema,
                    table_raw,
                    has_joins,
                    filter_cols,
                    order_by_allowed,
                    span,
                )?;
                Ok(TokenStream::new())
            }
        }
    }

    pub(crate) fn validate_from_row(
        table_opt: Option<(&str, Span)>,
        fields: &[FieldInfo],
        span: Span,
    ) -> syn::Result<TokenStream> {
        let Some((table_raw, t_span)) = table_opt else {
            return Ok(TokenStream::new());
        };
        match load_context(span)? {
            ActiveContext::Off => Ok(TokenStream::new()),
            ActiveContext::Snapshot { schema, tracker } => {
                check_from_row_against(&schema, table_raw, fields, t_span)?;
                Ok(tracker)
            }
            ActiveContext::Live { schema, .. } => {
                check_from_row_against(&schema, table_raw, fields, t_span)?;
                Ok(TokenStream::new())
            }
        }
    }

    pub(crate) fn validate_inline_sql(
        sql_pg: &str,
        sql_sq: &str,
        is_sqlite: bool,
        _is_query: bool,
        result_ty: Option<&Type>,
        span: Span,
    ) -> syn::Result<TokenStream> {
        match load_context(span)? {
            ActiveContext::Off => Ok(TokenStream::new()),
            ActiveContext::Snapshot { schema, tracker } => {
                let sql = if is_sqlite { sql_sq } else { sql_pg };
                check_inline_sql_against_snapshot(&schema, sql, result_ty, span)?;
                Ok(tracker)
            }
            ActiveContext::Live { url, is_pg_url, .. } => {
                if is_sqlite && !is_pg_url {
                    #[cfg(feature = "schema-check-sqlite")]
                    {
                        with_live_sqlite(&url, span, |conn, _| {
                            conn.prepare(sql_sq).map(|_| ()).map_err(|e| {
                                syn::Error::new(
                                    span,
                                    format!("schema-check (live SQLite): {e} | SQL: {sql_sq}"),
                                )
                            })
                        })?;
                    }
                    #[cfg(not(feature = "schema-check-sqlite"))]
                    {
                        let _ = url;
                        let _ = with_live_sqlite_schema(span)?;
                    }
                } else if !is_sqlite && is_pg_url {
                    #[cfg(feature = "schema-check-postgres")]
                    {
                        with_live_pg(&url, span, |client, _| {
                            client.prepare(sql_pg).map(|_| ()).map_err(|e| {
                                syn::Error::new(
                                    span,
                                    format!("schema-check (live PostgreSQL): {e} | SQL: {sql_pg}"),
                                )
                            })
                        })?;
                    }
                    #[cfg(not(feature = "schema-check-postgres"))]
                    {
                        let _ = url;
                        let _ = with_live_pg_schema(span)?;
                    }
                }
                Ok(TokenStream::new())
            }
        }
    }
}

#[cfg(not(feature = "schema-check"))]
mod disabled {
    use proc_macro2::{Span, TokenStream};

    use crate::ident::FieldInfo;

    #[inline]
    pub(crate) fn validate_insertable(
        _table_raw: &str,
        _fields: &[FieldInfo],
        _on_conflict_targets: &[String],
        _on_conflict_update_cols: &[String],
        _returning_cols: &[String],
        _span: Span,
    ) -> syn::Result<TokenStream> {
        Ok(TokenStream::new())
    }

    #[inline]
    pub(crate) fn validate_updateable(
        _table_raw: &str,
        _update_cols: &[String],
        _update_expr_cols: &[String],
        _where_clause: Option<&str>,
        _returning_cols: &[String],
        _fields: &[FieldInfo],
        _span: Span,
    ) -> syn::Result<TokenStream> {
        Ok(TokenStream::new())
    }

    #[inline]
    pub(crate) fn validate_deletable(
        _table_raw: &str,
        _where_clause: Option<&str>,
        _returning_cols: &[String],
        _span: Span,
    ) -> syn::Result<TokenStream> {
        Ok(TokenStream::new())
    }

    #[inline]
    pub(crate) fn validate_queryable(
        _table_raw: &str,
        _select_clause: &str,
        _has_joins: bool,
        _has_custom_select: bool,
        _fields: &[FieldInfo],
        _where_clause: Option<&str>,
        _span: Span,
    ) -> syn::Result<TokenStream> {
        Ok(TokenStream::new())
    }

    #[inline]
    pub(crate) fn validate_filterable(
        _table_raw: &str,
        _has_joins: bool,
        _filter_cols: &[(String, Span)],
        _order_by_allowed: &[String],
        _span: Span,
    ) -> syn::Result<TokenStream> {
        Ok(TokenStream::new())
    }

    #[inline]
    pub(crate) fn validate_from_row(
        _table_opt: Option<(&str, Span)>,
        _fields: &[FieldInfo],
        _span: Span,
    ) -> syn::Result<TokenStream> {
        Ok(TokenStream::new())
    }

    #[inline]
    pub(crate) fn validate_inline_sql(
        _sql_pg: &str,
        _sql_sq: &str,
        _is_sqlite: bool,
        _is_query: bool,
        _result_ty: Option<&syn::Type>,
        _span: Span,
    ) -> syn::Result<TokenStream> {
        Ok(TokenStream::new())
    }
}

#[cfg(feature = "schema-check")]
pub(crate) use enabled::{
    validate_deletable, validate_filterable, validate_from_row, validate_inline_sql,
    validate_insertable, validate_queryable, validate_updateable,
};

#[cfg(not(feature = "schema-check"))]
pub(crate) use disabled::{
    validate_deletable, validate_filterable, validate_from_row, validate_inline_sql,
    validate_insertable, validate_queryable, validate_updateable,
};

#[cfg(all(test, feature = "schema-check"))]
mod tests {
    use proc_macro2::Span;
    use syn::parse_quote;

    use super::enabled::*;
    use crate::ident::collect_field_infos;

    fn sample_snapshot() -> SnapshotSchema {
        serde_json::from_str(
            r#"{
              "schema_version": 1,
              "dialect": "sqlite",
              "tables": [
                {
                  "schema": "main",
                  "name": "users",
                  "columns": [
                    { "name": "id", "data_type": "INTEGER", "nullable": false, "is_primary_key": true },
                    { "name": "email", "data_type": "TEXT", "nullable": false, "is_primary_key": false },
                    { "name": "bio", "data_type": "TEXT", "nullable": true, "is_primary_key": false },
                    { "name": "active", "data_type": "INTEGER", "nullable": false, "is_primary_key": false },
                    { "name": "prefs", "data_type": "TEXT", "nullable": false, "is_primary_key": false },
                    { "name": "role_id", "data_type": "INTEGER", "nullable": false, "is_primary_key": false }
                  ]
                },
                {
                  "schema": "main",
                  "name": "roles",
                  "columns": [
                    { "name": "id", "data_type": "INTEGER", "nullable": false, "is_primary_key": true },
                    { "name": "name", "data_type": "TEXT", "nullable": false, "is_primary_key": false },
                    { "name": "uid", "data_type": "INTEGER", "nullable": false, "is_primary_key": false }
                  ]
                },
                {
                  "schema": "main",
                  "name": "other",
                  "columns": [
                    { "name": "id", "data_type": "INTEGER", "nullable": false, "is_primary_key": true },
                    { "name": "uid", "data_type": "INTEGER", "nullable": false, "is_primary_key": false }
                  ]
                }
              ]
            }"#,
        )
        .unwrap()
    }

    #[test]
    fn test_snapshot_from_row_validation_ok_and_errors() {
        let schema = sample_snapshot();

        let good_input: syn::DeriveInput = parse_quote! {
            struct GoodUser {
                id: i64,
                email: String,
                bio: Option<String>,
                #[column(bool_int)]
                active: bool,
                #[column(json)]
                prefs: MyPrefs,
            }
        };
        let good_fields = collect_field_infos(&good_input).unwrap();
        assert!(check_from_row_against(&schema, "users", &good_fields, Span::call_site()).is_ok());

        // Missing table
        assert!(
            check_from_row_against(&schema, "missing_tbl", &good_fields, Span::call_site())
                .is_err()
        );

        // Missing column
        let missing_col: syn::DeriveInput = parse_quote! {
            struct BadCol {
                nope: String,
            }
        };
        let err = check_from_row_against(
            &schema,
            "users",
            &collect_field_infos(&missing_col).unwrap(),
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("does not exist on table 'users'"));

        // Nullable column mapped to non-Option
        let null_mismatch: syn::DeriveInput = parse_quote! {
            struct NullMismatch {
                bio: String,
            }
        };
        let err = check_from_row_against(
            &schema,
            "users",
            &collect_field_infos(&null_mismatch).unwrap(),
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("nullable"));

        // Type mismatch (email TEXT mapped to i64)
        let type_mismatch: syn::DeriveInput = parse_quote! {
            struct TypeMismatch {
                email: i64,
            }
        };
        let err = check_from_row_against(
            &schema,
            "users",
            &collect_field_infos(&type_mismatch).unwrap(),
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("incompatible"));
    }

    #[test]
    fn test_snapshot_inline_sql_and_crud_validation() {
        let schema = sample_snapshot();

        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT id, email FROM users WHERE active = ?1",
            None,
            Span::call_site()
        )
        .is_ok());

        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT id, nonexistent FROM users WHERE email = ?1",
            None,
            Span::call_site()
        )
        .is_err());

        assert!(check_inline_sql_against_snapshot(
            &schema,
            "UPDATE users SET bio = ?1 WHERE ghost_col = ?2",
            None,
            Span::call_site()
        )
        .is_err());

        // UPDATE ... RETURNING & INSERT ... ON CONFLICT ... RETURNING validation
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "UPDATE users SET bio = $1 WHERE id = $2 RETURNING id, email",
            None,
            Span::call_site()
        )
        .is_ok());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "UPDATE users SET bio = $1 WHERE id = $2 RETURNING bad_ret_col",
            None,
            Span::call_site()
        )
        .is_err());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "INSERT INTO users (email, active) VALUES ($1, $2) ON CONFLICT (email) DO UPDATE SET active = EXCLUDED.active RETURNING id",
            Some(&parse_quote!(i64)),
            Span::call_site()
        )
        .is_ok());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "INSERT INTO users (email, active) VALUES ($1, $2) ON CONFLICT (missing_key) DO UPDATE SET active = EXCLUDED.active",
            None,
            Span::call_site()
        )
        .is_err());

        // Single-table alias + ORDER BY validation
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.email FROM users u WHERE u.active = $1 ORDER BY u.id DESC",
            Some(&parse_quote!(String)),
            Span::call_site()
        )
        .is_ok());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.email FROM users u ORDER BY u.missing_order ASC",
            None,
            Span::call_site()
        )
        .is_err());

        // Offline scalar nullability & type compatibility checks
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT bio FROM users WHERE id = $1",
            Some(&parse_quote!(String)),
            Span::call_site()
        )
        .is_err());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT bio FROM users WHERE id = $1",
            Some(&parse_quote!(Option<String>)),
            Span::call_site()
        )
        .is_ok());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT email FROM users WHERE id = $1",
            Some(&parse_quote!(i64)),
            Span::call_site()
        )
        .is_err());

        // Joins pass cleanly in snapshot mode without false positives
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.id FROM users u JOIN other o ON o.uid = u.id",
            None,
            Span::call_site()
        )
        .is_ok());

        // v0.6.0: ORDER BY CASE WHEN ..., DELETE ... USING, correlated EXISTS, UPDATE SET subquery, SQLite rowid, tuples
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT id, email FROM users WHERE id <> $1 ORDER BY CASE WHEN LOWER(email) = LOWER($2) THEN 0 ELSE 1 END, email ASC",
            None,
            Span::call_site()
        )
        .is_ok());

        assert!(check_inline_sql_against_snapshot(
            &schema,
            "DELETE FROM users u USING other o WHERE u.id = o.uid",
            None,
            Span::call_site()
        )
        .is_ok());

        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT (EXISTS(SELECT 1 FROM other o WHERE o.uid = u.id) OR EXISTS(SELECT 1 FROM roles r WHERE r.uid = u.id)) FROM users u WHERE u.id = $1",
            None,
            Span::call_site()
        )
        .is_ok());

        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.id, u.email, EXISTS(SELECT 1 FROM other o WHERE o.uid = u.id) AS is_linked FROM users u WHERE u.id <> $1 ORDER BY is_linked DESC, u.email ASC",
            None,
            Span::call_site()
        )
        .is_ok());

        assert!(check_inline_sql_against_snapshot(
            &schema,
            "UPDATE users SET bio = (SELECT COUNT(*)::TEXT FROM other WHERE uid = $1) WHERE id = $1 RETURNING bio",
            Some(&parse_quote!(Option<String>)),
            Span::call_site()
        )
        .is_ok());

        assert!(check_inline_sql_against_snapshot(
            &schema,
            "UPDATE users SET missing_col = (SELECT 1) WHERE id = $1",
            None,
            Span::call_site()
        )
        .is_err());

        // SQLite implicit rowid column
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT id, email FROM users ORDER BY id ASC, rowid ASC",
            None,
            Span::call_site()
        )
        .is_ok());

        // Tuple projection nullability & type compatibility
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT id, bio FROM users WHERE id = $1",
            Some(&parse_quote!((i64, String))),
            Span::call_site()
        )
        .is_err());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT id, bio FROM users WHERE id = $1",
            Some(&parse_quote!((i64, Option<String>))),
            Span::call_site()
        )
        .is_ok());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT id, email FROM users WHERE id = $1",
            Some(&parse_quote!((i64, i64))),
            Span::call_site()
        )
        .is_err());
    }

    #[test]
    fn test_snapshot_aliased_cols_and_join_validation() {
        let schema = sample_snapshot();

        // Valid aliased wildcard + joined column
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.*, r.name FROM users u JOIN roles r ON r.id = u.role_id",
            Some(&parse_quote!(UserWithRole)),
            Span::call_site()
        )
        .is_ok());

        // Valid multi-clause JOIN with WHERE + ORDER BY + AS aliases
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.*, r.name AS role_name FROM users AS u LEFT OUTER JOIN roles AS r ON r.id = u.role_id WHERE u.active = $1 ORDER BY u.id DESC, role_name ASC",
            Some(&parse_quote!(UserWithRole)),
            Span::call_site()
        )
        .is_ok());

        // Valid single-table aliased and unaliased table.*
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.* FROM users u WHERE u.id = $1",
            None,
            Span::call_site()
        )
        .is_ok());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT users.* FROM users",
            None,
            Span::call_site()
        )
        .is_ok());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT \"u\".* FROM \"main\".\"users\" AS \"u\" WHERE \"u\".\"id\" = $1",
            None,
            Span::call_site()
        )
        .is_ok());

        // Nonexistent table alias in alias.* fails (both JOIN and single-table)
        let err = check_inline_sql_against_snapshot(
            &schema,
            "SELECT bogus.*, r.name FROM users u JOIN roles r ON r.id = u.role_id",
            None,
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("bogus"), "got: {err}");

        let err = check_inline_sql_against_snapshot(
            &schema,
            "SELECT bogus.* FROM users u WHERE u.id = $1",
            None,
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("bogus"), "got: {err}");

        let err = check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.* FROM users",
            None,
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("unknown table or alias 'u'"), "got: {err}");

        // Nonexistent column on joined table or wrong table qualifier fails
        let err = check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.*, r.missing_col FROM users u JOIN roles r ON r.id = u.role_id",
            None,
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("missing_col"), "got: {err}");

        let err = check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.*, u.name FROM users u JOIN roles r ON r.id = u.role_id",
            None,
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("does not exist on table 'users'"), "got: {err}");

        // Nonexistent column in ON clause fails
        let err = check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.*, r.name FROM users u JOIN roles r ON r.id = u.missing_fk",
            None,
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("missing_fk"), "got: {err}");

        // Nonexistent joined table fails
        let err = check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.*, r.name FROM users u JOIN missing_tbl r ON r.id = u.role_id",
            None,
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("missing_tbl"), "got: {err}");

        // Derived subquery table alias works alongside validated u.* while bogus.* still fails
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.*, sub.cnt FROM users u JOIN (SELECT id, COUNT(*) AS cnt FROM roles GROUP BY id) sub ON sub.id = u.role_id",
            None,
            Span::call_site(),
        )
        .is_ok());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT bogus.*, sub.cnt FROM users u JOIN (SELECT id, COUNT(*) AS cnt FROM roles GROUP BY id) sub ON sub.id = u.role_id",
            None,
            Span::call_site(),
        )
        .is_err());
    }

    #[test]
    fn test_snapshot_updateable_deletable_returning_and_update_expr_validation() {
        let schema = sample_snapshot();
        let upd_input: syn::DeriveInput = parse_quote! {
            struct UpdUser {
                id: i64,
                email: String,
            }
        };
        let upd_fields = collect_field_infos(&upd_input).unwrap();

        // Valid returning & update_expr columns on Updateable
        assert!(check_updateable_against(
            &schema,
            &UpdateableCheck {
                table_raw: "users",
                update_cols: &["email".to_string()],
                update_expr_cols: &["active".to_string()],
                where_clause: Some("id = :id"),
                returning_cols: &["id".to_string(), "email".to_string()],
                fields: &upd_fields,
                span: Span::call_site(),
            },
        )
        .is_ok());

        // Invalid returning column on Updateable
        let err = check_updateable_against(
            &schema,
            &UpdateableCheck {
                table_raw: "users",
                update_cols: &["email".to_string()],
                update_expr_cols: &[],
                where_clause: Some("id = :id"),
                returning_cols: &["ghost_ret".to_string()],
                fields: &upd_fields,
                span: Span::call_site(),
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("ghost_ret"));

        // Invalid update_expr LHS column on Updateable
        let err = check_updateable_against(
            &schema,
            &UpdateableCheck {
                table_raw: "users",
                update_cols: &["email".to_string()],
                update_expr_cols: &["ghost_set".to_string()],
                where_clause: Some("id = :id"),
                returning_cols: &[],
                fields: &upd_fields,
                span: Span::call_site(),
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("ghost_set"));

        // Valid returning column on Deletable
        assert!(check_deletable_against(
            &schema,
            "users",
            Some("id = :id"),
            &["id".to_string(), "email".to_string()],
            Span::call_site(),
        )
        .is_ok());

        // Invalid returning column on Deletable
        let err = check_deletable_against(
            &schema,
            "users",
            Some("id = :id"),
            &["missing_ret".to_string()],
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("missing_ret"));
    }

    #[cfg(feature = "schema-check-sqlite")]
    #[test]
    fn test_live_sqlite_prepare_and_introspection() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE orders (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, total INTEGER NOT NULL);",
        )
        .unwrap();
        let schema = introspect_sqlite_conn(&conn).unwrap();
        assert_eq!(schema.dialect, "sqlite");
        assert_eq!(schema.tables[0].name, "orders");
        assert!(conn
            .prepare("SELECT id, total FROM orders WHERE user_id = ?1")
            .is_ok());
        assert!(conn
            .prepare("SELECT missing_col FROM orders WHERE user_id = ?1")
            .is_err());
    }
}
