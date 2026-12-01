use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use proc_macro2::{Span, TokenStream};
use quote::quote;
use serde::Deserialize;

use crate::ident::extract_bare_table_name;

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct SnapshotSchema {
    pub(crate) dialect: String,
    pub(crate) tables: Vec<SnapshotTable>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct SnapshotTable {
    #[serde(default)]
    pub(crate) schema: String,
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) columns: Vec<SnapshotColumn>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct SnapshotColumn {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) data_type: String,
    #[serde(default)]
    pub(crate) nullable: bool,
    #[serde(default)]
    #[allow(dead_code)]
    pub(crate) is_primary_key: bool,
}

struct CachedSnapshot {
    modified: Option<SystemTime>,
    schema: Arc<SnapshotSchema>,
}

static SNAPSHOT_CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedSnapshot>>> = OnceLock::new();

pub(super) fn resolve_snapshot_path(span: Span) -> syn::Result<PathBuf> {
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

pub(super) fn load_snapshot(path: &Path, span: Span) -> syn::Result<Arc<SnapshotSchema>> {
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let cache = SNAPSHOT_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    {
        let guard = cache
            .lock()
            .map_err(|_| syn::Error::new(span, "internal schema snapshot cache lock poisoned"))?;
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

pub(super) fn build_snapshot_tracker(path: &Path) -> TokenStream {
    let path_str = path.to_string_lossy().into_owned();
    quote!(const _: &[u8] = include_bytes!(#path_str);)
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

pub(super) fn is_sqlite_implicit_rowid(dialect: &str, col: &str) -> bool {
    dialect == "sqlite"
        && (col.eq_ignore_ascii_case("rowid")
            || col.eq_ignore_ascii_case("_rowid_")
            || col.eq_ignore_ascii_case("oid"))
}
