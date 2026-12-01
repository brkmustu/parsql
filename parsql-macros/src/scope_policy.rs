use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use proc_macro2::{Span, TokenStream};
use quote::quote;

use crate::ident::{
    clause_refs_match_column, extract_bare_table_name, quote_qualified_ident,
    validate_where_references_scoped_columns_in,
};
use crate::tokenizer::{extract_clause_identifiers, parse_dollar_quote_tag};

#[derive(Debug, Clone)]
pub(crate) struct ScopePolicy {
    pub(crate) tables: HashMap<String, Vec<String>>,
}

pub(crate) struct LoadedScopePolicy {
    pub(crate) tables: HashMap<String, Vec<String>>,
    pub(crate) tracker: TokenStream,
}

struct CachedPolicy {
    modified: Option<SystemTime>,
    policy: Arc<ScopePolicy>,
}

static POLICY_CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedPolicy>>> = OnceLock::new();

fn normalize_table_key(raw: &str, span: Span) -> syn::Result<String> {
    let Some((schema, table)) = extract_bare_table_name(raw) else {
        return Err(syn::Error::new(
            span,
            format!("invalid table name '{raw}' in parsql.toml [scope.tables]"),
        ));
    };
    if let Some(sch) = schema {
        quote_qualified_ident(&format!("{sch}.{table}")).map_err(|e| syn::Error::new(span, e))?;
        Ok(format!(
            "{}.{}",
            sch.to_ascii_lowercase(),
            table.to_ascii_lowercase()
        ))
    } else {
        quote_qualified_ident(&table).map_err(|e| syn::Error::new(span, e))?;
        Ok(table.to_ascii_lowercase())
    }
}

fn strip_toml_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if in_double {
            if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_single {
            if b == b'\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => in_double = true,
            b'\'' => in_single = true,
            b'#' => return &line[..i],
            _ => {}
        }
        i += 1;
    }
    line
}

fn parse_toml_string(raw: &str, span: Span) -> syn::Result<String> {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('"' | '\\') => out.push(c),
                    Some('t') => out.push('\t'),
                    Some('n') => out.push('\n'),
                    Some(other) => {
                        return Err(syn::Error::new(
                            span,
                            format!("unsupported escape '\\{other}' in parsql.toml [scope.tables]"),
                        ));
                    }
                    None => {
                        return Err(syn::Error::new(
                            span,
                            "unterminated escape in parsql.toml [scope.tables]",
                        ));
                    }
                }
            } else {
                out.push(c);
            }
        }
        return Ok(out);
    }
    if trimmed.len() >= 2 && trimmed.starts_with('\'') && trimmed.ends_with('\'') {
        return Ok(trimmed[1..trimmed.len() - 1].to_string());
    }
    Err(syn::Error::new(
        span,
        format!("expected quoted string in parsql.toml [scope.tables], found '{trimmed}'"),
    ))
}

fn parse_toml_key(raw: &str, span: Span) -> syn::Result<String> {
    let trimmed = raw.trim();
    if trimmed.starts_with('"') || trimmed.starts_with('\'') {
        return parse_toml_string(trimmed, span);
    }
    if trimmed.is_empty()
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(syn::Error::new(
            span,
            format!("invalid table key '{trimmed}' in parsql.toml [scope.tables]"),
        ));
    }
    Ok(trimmed.to_string())
}

fn split_toml_key_value(stmt: &str, span: Span) -> syn::Result<(&str, &str)> {
    let bytes = stmt.as_bytes();
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if in_double {
            if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_single {
            if b == b'\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => in_double = true,
            b'\'' => in_single = true,
            b'=' => return Ok((&stmt[..i], &stmt[i + 1..])),
            _ => {}
        }
        i += 1;
    }
    Err(syn::Error::new(
        span,
        format!("expected `table = \"col\"` or `table = [\"col\", ...]` in parsql.toml [scope.tables], found '{stmt}'"),
    ))
}

fn parse_scope_columns_value(raw_val: &str, span: Span) -> syn::Result<Vec<String>> {
    let trimmed = raw_val.trim();
    if trimmed.starts_with('[') {
        if !trimmed.ends_with(']') {
            return Err(syn::Error::new(
                span,
                "unclosed array in parsql.toml [scope.tables]",
            ));
        }
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut cols = Vec::new();
        let bytes = inner.as_bytes();
        let mut i = 0usize;
        let mut start = 0usize;
        let mut in_double = false;
        let mut in_single = false;
        let mut escaped = false;

        while i <= bytes.len() {
            let at_comma = if i == bytes.len() {
                if in_double || in_single {
                    return Err(syn::Error::new(
                        span,
                        "unclosed string literal in parsql.toml [scope.tables]",
                    ));
                }
                true
            } else {
                let b = bytes[i];
                if escaped {
                    escaped = false;
                    false
                } else if in_double {
                    if b == b'\\' {
                        escaped = true;
                    } else if b == b'"' {
                        in_double = false;
                    }
                    false
                } else if in_single {
                    if b == b'\'' {
                        in_single = false;
                    }
                    false
                } else {
                    match b {
                        b'"' => {
                            in_double = true;
                            false
                        }
                        b'\'' => {
                            in_single = true;
                            false
                        }
                        b',' => true,
                        _ => false,
                    }
                }
            };

            if at_comma {
                let item = inner[start..i].trim();
                if !item.is_empty() {
                    let col = parse_toml_string(item, span)?.trim().to_string();
                    if col.is_empty() {
                        return Err(syn::Error::new(
                            span,
                            "scope column name cannot be empty in parsql.toml [scope.tables]",
                        ));
                    }
                    quote_qualified_ident(&col).map_err(|e| syn::Error::new(span, e))?;
                    cols.push(col);
                }
                start = i + 1;
            }
            i += 1;
        }

        if cols.is_empty() {
            return Err(syn::Error::new(
                span,
                "scope column array cannot be empty in parsql.toml [scope.tables]",
            ));
        }
        return Ok(cols);
    }

    let col = parse_toml_string(trimmed, span)?.trim().to_string();
    if col.is_empty() {
        return Err(syn::Error::new(
            span,
            "scope column name cannot be empty in parsql.toml [scope.tables]",
        ));
    }
    quote_qualified_ident(&col).map_err(|e| syn::Error::new(span, e))?;
    Ok(vec![col])
}

fn bracket_balance_delta(text: &str) -> isize {
    let bytes = text.as_bytes();
    let mut delta = 0isize;
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if in_double {
            if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_single {
            if b == b'\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => in_double = true,
            b'\'' => in_single = true,
            b'[' => delta += 1,
            b']' => delta -= 1,
            _ => {}
        }
        i += 1;
    }
    delta
}

/// Zero-dependency parser for the `[scope.tables]` section of `parsql.toml`.
pub(crate) fn parse_scope_tables_toml(
    content: &str,
    span: Span,
) -> syn::Result<HashMap<String, Vec<String>>> {
    let mut tables: HashMap<String, Vec<String>> = HashMap::new();
    let mut in_scope_tables = false;
    let mut pending = String::new();
    let mut pending_bracket_depth = 0isize;

    for raw_line in content.lines() {
        let no_comment = strip_toml_comment(raw_line);
        let trimmed = no_comment.trim();

        if pending_bracket_depth > 0 {
            if !trimmed.is_empty() {
                if !pending.is_empty() {
                    pending.push(' ');
                }
                pending.push_str(trimmed);
                pending_bracket_depth += bracket_balance_delta(trimmed);
            }
            if pending_bracket_depth <= 0 {
                let stmt = std::mem::take(&mut pending);
                pending_bracket_depth = 0;
                let (raw_key, raw_val) = split_toml_key_value(&stmt, span)?;
                let key = parse_toml_key(raw_key, span)?;
                let norm_key = normalize_table_key(&key, span)?;
                let cols = parse_scope_columns_value(raw_val, span)?;
                if tables.insert(norm_key.clone(), cols).is_some() {
                    return Err(syn::Error::new(
                        span,
                        format!("duplicate table entry '{norm_key}' in parsql.toml [scope.tables]"),
                    ));
                }
            }
            continue;
        }

        if trimmed.is_empty() {
            continue;
        }

        if trimmed.starts_with('[') {
            in_scope_tables = trimmed == "[scope.tables]";
            continue;
        }

        if !in_scope_tables {
            continue;
        }

        let delta = bracket_balance_delta(trimmed);
        if delta > 0 {
            pending = trimmed.to_string();
            pending_bracket_depth = delta;
            continue;
        }

        let (raw_key, raw_val) = split_toml_key_value(trimmed, span)?;
        let key = parse_toml_key(raw_key, span)?;
        let norm_key = normalize_table_key(&key, span)?;
        let cols = parse_scope_columns_value(raw_val, span)?;
        if tables.insert(norm_key.clone(), cols).is_some() {
            return Err(syn::Error::new(
                span,
                format!("duplicate table entry '{norm_key}' in parsql.toml [scope.tables]"),
            ));
        }
    }

    if pending_bracket_depth > 0 {
        return Err(syn::Error::new(
            span,
            "unclosed `[` array in parsql.toml [scope.tables]",
        ));
    }

    Ok(tables)
}

fn resolve_scope_config_path(span: Span) -> syn::Result<Option<PathBuf>> {
    let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));

    if let Some(explicit) = std::env::var_os("PARSQL_SCOPE_CONFIG") {
        let raw = explicit.to_string_lossy();
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("off")
            || trimmed == "0"
            || trimmed.eq_ignore_ascii_case("false")
        {
            return Ok(None);
        }
        let p = PathBuf::from(trimmed);
        let full = if p.is_absolute() {
            p
        } else {
            manifest_dir.join(p)
        };
        if full.is_file() {
            return Ok(Some(std::fs::canonicalize(&full).unwrap_or(full)));
        }
        return Err(syn::Error::new(
            span,
            format!(
                "PARSQL_SCOPE_CONFIG: config file '{}' does not exist",
                full.display()
            ),
        ));
    }

    let mut dir_opt: Option<&Path> = Some(manifest_dir.as_path());
    while let Some(dir) = dir_opt {
        let candidate = dir.join("parsql.toml");
        if candidate.is_file() {
            return Ok(Some(std::fs::canonicalize(&candidate).unwrap_or(candidate)));
        }
        dir_opt = dir.parent();
    }

    Ok(None)
}

fn load_cached_policy(path: &Path, span: Span) -> syn::Result<Arc<ScopePolicy>> {
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let cache = POLICY_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    {
        let guard = cache
            .lock()
            .map_err(|_| syn::Error::new(span, "internal scope policy cache lock poisoned"))?;
        if let Some(entry) = guard.get(path)
            && entry.modified == modified
        {
            return Ok(Arc::clone(&entry.policy));
        }
    }

    let content = std::fs::read_to_string(path).map_err(|e| {
        syn::Error::new(
            span,
            format!("failed to read parsql config '{}': {e}", path.display()),
        )
    })?;
    let tables = parse_scope_tables_toml(&content, span)?;
    let arc = Arc::new(ScopePolicy { tables });

    if let Ok(mut guard) = cache.lock() {
        guard.insert(
            path.to_path_buf(),
            CachedPolicy {
                modified,
                policy: Arc::clone(&arc),
            },
        );
    }
    Ok(arc)
}

#[cfg(test)]
std::thread_local! {
    static TEST_POLICY_OVERRIDE: std::cell::RefCell<Option<LoadedScopePolicyOverride>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
#[derive(Clone)]
struct LoadedScopePolicyOverride {
    tables: HashMap<String, Vec<String>>,
}

#[cfg(test)]
pub(crate) fn with_test_scope_policy<R>(toml_str: &str, f: impl FnOnce() -> R) -> R {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_POLICY_OVERRIDE.with(|c| {
                *c.borrow_mut() = None;
            });
        }
    }
    let tables = parse_scope_tables_toml(toml_str, Span::call_site())
        .expect("test parsql.toml should parse");
    TEST_POLICY_OVERRIDE.with(|c| {
        *c.borrow_mut() = Some(LoadedScopePolicyOverride { tables });
    });
    let _reset = Reset;
    f()
}

pub(crate) fn load_scope_policy(span: Span) -> syn::Result<Option<LoadedScopePolicy>> {
    #[cfg(test)]
    if let Some(ov) = TEST_POLICY_OVERRIDE.with(|c| c.borrow().clone()) {
        if ov.tables.is_empty() {
            return Ok(None);
        }
        return Ok(Some(LoadedScopePolicy {
            tables: ov.tables,
            tracker: TokenStream::new(),
        }));
    }

    let Some(path) = resolve_scope_config_path(span)? else {
        return Ok(None);
    };
    let policy = load_cached_policy(&path, span)?;
    if policy.tables.is_empty() {
        return Ok(None);
    }
    let path_str = path.to_string_lossy().into_owned();
    let tracker = quote!(const _: &[u8] = include_bytes!(#path_str););
    Ok(Some(LoadedScopePolicy {
        tables: policy.tables.clone(),
        tracker,
    }))
}

pub(crate) fn lookup_table_scope<'a>(
    tables: &'a HashMap<String, Vec<String>>,
    table_raw: &str,
) -> Option<&'a [String]> {
    let (opt_schema, table_name) = extract_bare_table_name(table_raw)?;
    let bare_key = table_name.to_ascii_lowercase();
    if let Some(sch) = opt_schema {
        let qual_key = format!("{}.{bare_key}", sch.to_ascii_lowercase());
        if let Some(cols) = tables.get(&qual_key) {
            return Some(cols.as_slice());
        }
    }
    tables.get(&bare_key).map(Vec::as_slice)
}

pub(crate) fn check_allow_unscoped_conflict(
    allow_unscoped: bool,
    scoped_cols: &[(String, Span)],
) -> syn::Result<()> {
    if allow_unscoped && !scoped_cols.is_empty() {
        return Err(syn::Error::new(
            scoped_cols[0].1,
            "cannot combine `#[allow_unscoped]` with `#[scope]`",
        ));
    }
    Ok(())
}

/// Resolves policy-mandated scope columns from `parsql.toml [scope.tables]` for a derive
/// struct (returning missing policy columns paired with `span`, plus the `include_bytes!` tracker).
pub(crate) fn resolve_derive_policy_columns(
    table_raw: &str,
    allow_unscoped: bool,
    explicit_scoped: &[(String, Span)],
    span: Span,
) -> syn::Result<(Vec<(String, Span)>, TokenStream)> {
    check_allow_unscoped_conflict(allow_unscoped, explicit_scoped)?;
    if allow_unscoped {
        return Ok((Vec::new(), TokenStream::new()));
    }
    let Some(policy) = load_scope_policy(span)? else {
        return Ok((Vec::new(), TokenStream::new()));
    };
    let Some(req_cols) = lookup_table_scope(&policy.tables, table_raw) else {
        return Ok((Vec::new(), policy.tracker));
    };
    let mut missing_explicit = Vec::new();
    for col in req_cols {
        let already = explicit_scoped
            .iter()
            .any(|(c, _)| c.eq_ignore_ascii_case(col));
        if !already {
            missing_explicit.push((col.clone(), span));
        }
    }
    Ok((missing_explicit, policy.tracker))
}

/// Validates that policy-mandated scope columns appear in a derive struct's tokenized `WHERE` clause.
pub(crate) fn validate_derive_policy_where(
    table_raw: &str,
    policy_cols: &[(String, Span)],
    tokenized_where_pg: Option<&str>,
) -> syn::Result<()> {
    if policy_cols.is_empty() {
        return Ok(());
    }
    let refs = tokenized_where_pg
        .map(extract_clause_identifiers)
        .unwrap_or_default();
    for (col, span) in policy_cols {
        if !clause_refs_match_column(&refs, col) {
            return Err(syn::Error::new(
                *span,
                format!(
                    "Table '{table_raw}' requires scope column '{col}' (configured in parsql.toml [scope.tables]): reference '{col}' in #[where_clause(...)] or add #[allow_unscoped]"
                ),
            ));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// SQL Statement & Scope Analyzer for Inline SQL + Derive Policy Integration
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReferencedTable {
    pub(crate) table: String,
    pub(crate) alias: Option<String>,
    pub(crate) is_join: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StmtKind {
    Select,
    Update,
    Delete,
    Other,
}

/// Replaces single-quoted strings, dollar-quoted strings, and SQL comments with spaces
/// while keeping double-quoted identifiers (`"..."`) intact.
fn mask_sql_literals_and_comments(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        let ch = sql[i..].chars().next().expect("valid utf-8");
        match ch {
            '\'' => {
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
                        i += sql[i..].chars().next().expect("valid utf-8").len_utf8();
                    }
                }
                out.push(' ');
            }
            '"' => {
                let start = i;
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
                        i += sql[i..].chars().next().expect("valid utf-8").len_utf8();
                    }
                }
                out.push_str(&sql[start..i]);
            }
            '-' if i + 1 < len && bytes[i + 1] == b'-' => {
                i += 2;
                while i < len && bytes[i] != b'\n' {
                    i += sql[i..].chars().next().expect("valid utf-8").len_utf8();
                }
                out.push(' ');
            }
            '/' if i + 1 < len && bytes[i + 1] == b'*' => {
                i += 2;
                let mut depth = 1usize;
                while i < len && depth > 0 {
                    if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                        depth += 1;
                        i += 2;
                    } else if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += sql[i..].chars().next().expect("valid utf-8").len_utf8();
                    }
                }
                out.push(' ');
            }
            '$' => {
                if let Some(tag) = parse_dollar_quote_tag(sql, i) {
                    let after_open = i + tag.len();
                    i = if let Some(rel) = sql[after_open..].find(tag) {
                        after_open + rel + tag.len()
                    } else {
                        len
                    };
                    out.push(' ');
                } else {
                    out.push('$');
                    i += 1;
                }
            }
            _ => {
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }

    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokKind {
    Word,
    LParen,
    RParen,
    Comma,
    Semi,
    Other,
}

#[derive(Debug, Clone)]
struct SqlTok {
    raw: String,
    upper: String,
    start: usize,
    end: usize,
    depth: usize,
    kind: TokKind,
}

fn tokenize_masked_sql(masked: &str) -> Vec<SqlTok> {
    let mut tokens = Vec::new();
    let bytes = masked.as_bytes();
    let len = bytes.len();
    let mut depth = 0usize;
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'(' {
            tokens.push(SqlTok {
                raw: "(".to_string(),
                upper: "(".to_string(),
                start: i,
                end: i + 1,
                depth,
                kind: TokKind::LParen,
            });
            depth += 1;
            i += 1;
            continue;
        }
        if b == b')' {
            depth = depth.saturating_sub(1);
            tokens.push(SqlTok {
                raw: ")".to_string(),
                upper: ")".to_string(),
                start: i,
                end: i + 1,
                depth,
                kind: TokKind::RParen,
            });
            i += 1;
            continue;
        }
        if b == b',' {
            tokens.push(SqlTok {
                raw: ",".to_string(),
                upper: ",".to_string(),
                start: i,
                end: i + 1,
                depth,
                kind: TokKind::Comma,
            });
            i += 1;
            continue;
        }
        if b == b';' {
            tokens.push(SqlTok {
                raw: ";".to_string(),
                upper: ";".to_string(),
                start: i,
                end: i + 1,
                depth,
                kind: TokKind::Semi,
            });
            i += 1;
            continue;
        }
        if b == b'"' || b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            let mut has_dot = false;
            loop {
                if i < len && bytes[i] == b'"' {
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
                            i += masked[i..].chars().next().expect("valid utf-8").len_utf8();
                        }
                    }
                } else if i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                        i += 1;
                    }
                } else {
                    break;
                }
                if i < len && bytes[i] == b'.' {
                    has_dot = true;
                    i += 1;
                    continue;
                }
                break;
            }
            let _ = has_dot;
            let raw = masked[start..i].to_string();
            let upper = if raw.starts_with('"') {
                String::new()
            } else {
                raw.to_ascii_uppercase()
            };
            tokens.push(SqlTok {
                raw,
                upper,
                start,
                end: i,
                depth,
                kind: TokKind::Word,
            });
            continue;
        }
        let ch = masked[i..].chars().next().expect("valid utf-8");
        tokens.push(SqlTok {
            raw: ch.to_string(),
            upper: String::new(),
            start: i,
            end: i + ch.len_utf8(),
            depth,
            kind: TokKind::Other,
        });
        i += ch.len_utf8();
    }

    tokens
}

fn find_main_query_start_tok(tokens: &[SqlTok]) -> usize {
    let mut idx = 0usize;
    while idx < tokens.len() && tokens[idx].kind == TokKind::Semi {
        idx += 1;
    }
    if idx < tokens.len() && tokens[idx].upper == "WITH" {
        idx += 1;
        if idx < tokens.len() && tokens[idx].upper == "RECURSIVE" {
            idx += 1;
        }
        loop {
            while idx < tokens.len() && tokens[idx].upper != "AS" && tokens[idx].kind != TokKind::LParen
            {
                if matches!(
                    tokens[idx].upper.as_str(),
                    "SELECT" | "UPDATE" | "DELETE" | "INSERT"
                ) {
                    return idx;
                }
                idx += 1;
            }
            if idx < tokens.len() && tokens[idx].upper == "AS" {
                idx += 1;
                if idx < tokens.len() && tokens[idx].upper == "NOT" {
                    idx += 1;
                }
                if idx < tokens.len() && tokens[idx].upper == "MATERIALIZED" {
                    idx += 1;
                }
            }
            if idx < tokens.len() && tokens[idx].kind == TokKind::LParen {
                let target_depth = tokens[idx].depth;
                idx += 1;
                while idx < tokens.len()
                    && !(tokens[idx].kind == TokKind::RParen && tokens[idx].depth == target_depth)
                {
                    idx += 1;
                }
                if idx < tokens.len() {
                    idx += 1;
                }
            } else {
                break;
            }
            if idx < tokens.len() && tokens[idx].kind == TokKind::Comma {
                idx += 1;
                continue;
            }
            break;
        }
    }
    idx
}

fn split_branch_token_slices(tokens: &[SqlTok], start_idx: usize) -> Vec<&[SqlTok]> {
    let mut branches = Vec::new();
    let mut cur = start_idx;
    let mut i = start_idx;
    while i < tokens.len() {
        if tokens[i].depth == 0
            && (tokens[i].kind == TokKind::Semi
                || matches!(tokens[i].upper.as_str(), "UNION" | "INTERSECT" | "EXCEPT"))
        {
            if cur < i {
                branches.push(&tokens[cur..i]);
            }
            if tokens[i].kind == TokKind::Semi {
                i += 1;
                cur = i;
                continue;
            }
            i += 1;
            if i < tokens.len() && matches!(tokens[i].upper.as_str(), "ALL" | "DISTINCT") {
                i += 1;
            }
            cur = i;
            continue;
        }
        i += 1;
    }
    if cur < tokens.len() {
        branches.push(&tokens[cur..]);
    }
    branches
}

fn detect_branch_kind(branch: &[SqlTok]) -> StmtKind {
    let mut idx = 0usize;
    while idx < branch.len() && branch[idx].kind == TokKind::LParen {
        idx += 1;
    }
    let Some(first) = branch.get(idx) else {
        return StmtKind::Other;
    };
    match first.upper.as_str() {
        "SELECT" => StmtKind::Select,
        "UPDATE" => StmtKind::Update,
        "DELETE" => StmtKind::Delete,
        _ => StmtKind::Other,
    }
}

fn is_where_terminator(tokens: &[SqlTok], idx: usize) -> bool {
    let upper = tokens[idx].upper.as_str();
    match upper {
        "HAVING" | "ORDER" | "LIMIT" | "OFFSET" | "FETCH" | "FOR" | "RETURNING" | "UNION"
        | "INTERSECT" | "EXCEPT" | "WINDOW" => true,
        "GROUP" => tokens.get(idx + 1).is_some_and(|t| t.upper == "BY"),
        _ => tokens[idx].kind == TokKind::Semi,
    }
}

fn extract_branch_where<'a>(masked_sql: &'a str, branch: &[SqlTok]) -> Option<&'a str> {
    let base_depth = branch.first().map_or(0, |t| t.depth);
    let mut where_pos = None;
    for (idx, tok) in branch.iter().enumerate() {
        if tok.depth == base_depth && tok.upper == "WHERE" {
            where_pos = Some(idx);
            break;
        }
    }
    let where_idx = where_pos?;
    let start_byte = branch[where_idx].end;
    let mut end_byte = branch.last().map_or(start_byte, |t| t.end);
    for idx in (where_idx + 1)..branch.len() {
        if branch[idx].depth == base_depth && is_where_terminator(branch, idx) {
            end_byte = branch[idx].start;
            break;
        }
    }
    let slice = masked_sql.get(start_byte..end_byte)?.trim();
    if slice.is_empty() {
        None
    } else {
        Some(slice)
    }
}

fn is_clause_stop_keyword(upper: &str) -> bool {
    matches!(
        upper,
        "WHERE"
            | "SET"
            | "JOIN"
            | "INNER"
            | "LEFT"
            | "RIGHT"
            | "FULL"
            | "CROSS"
            | "NATURAL"
            | "ON"
            | "USING"
            | "GROUP"
            | "HAVING"
            | "ORDER"
            | "LIMIT"
            | "OFFSET"
            | "FETCH"
            | "RETURNING"
            | "UNION"
            | "INTERSECT"
            | "EXCEPT"
            | "VALUES"
            | "FOR"
            | "WINDOW"
            | "AS"
            | "ONLY"
    )
}

fn clean_table_token(raw: &str) -> Option<String> {
    let (schema, table) = extract_bare_table_name(raw)?;
    Some(match schema {
        Some(s) => format!("{s}.{table}"),
        None => table,
    })
}

fn parse_table_and_alias(
    branch: &[SqlTok],
    idx: usize,
    is_join: bool,
) -> Option<(ReferencedTable, usize)> {
    let tok = branch.get(idx)?;
    if tok.kind != TokKind::Word {
        return None;
    }
    let table = clean_table_token(&tok.raw)?;
    let mut next = idx + 1;
    let mut alias = None;

    if let Some(t1) = branch.get(next) {
        if t1.upper == "AS" {
            if let Some(t2) = branch.get(next + 1)
                && t2.kind == TokKind::Word
                && !is_clause_stop_keyword(&t2.upper)
            {
                alias = Some(t2.raw.trim_matches('"').to_string());
                next += 2;
            }
        } else if t1.kind == TokKind::Word && !is_clause_stop_keyword(&t1.upper) {
            alias = Some(t1.raw.trim_matches('"').to_string());
            next += 1;
        }
    }

    Some((
        ReferencedTable {
            table,
            alias,
            is_join,
        },
        next,
    ))
}

fn extract_branch_tables(branch: &[SqlTok]) -> Vec<ReferencedTable> {
    let mut out = Vec::new();
    let base_depth = branch.first().map_or(0, |t| t.depth);
    let mut i = 0usize;

    while i < branch.len() {
        if branch[i].depth != base_depth {
            i += 1;
            continue;
        }

        let u = branch[i].upper.as_str();
        if u == "DELETE" && branch.get(i + 1).is_some_and(|t| t.upper == "FROM") {
            i += 2;
            if branch.get(i).is_some_and(|t| t.upper == "ONLY") {
                i += 1;
            }
            if let Some((rt, next)) = parse_table_and_alias(branch, i, false) {
                out.push(rt);
                i = next;
            }
            continue;
        }

        if u == "UPDATE" {
            i += 1;
            if branch.get(i).is_some_and(|t| t.upper == "ONLY") {
                i += 1;
            }
            if let Some((rt, next)) = parse_table_and_alias(branch, i, false) {
                out.push(rt);
                i = next;
            }
            continue;
        }

        if u == "FROM" {
            i += 1;
            loop {
                if branch.get(i).is_some_and(|t| t.upper == "ONLY") {
                    i += 1;
                }
                if let Some((rt, next)) = parse_table_and_alias(branch, i, false) {
                    out.push(rt);
                    i = next;
                    if branch
                        .get(i)
                        .is_some_and(|t| t.depth == base_depth && t.kind == TokKind::Comma)
                    {
                        i += 1;
                        continue;
                    }
                }
                break;
            }
            continue;
        }

        if u == "JOIN" {
            i += 1;
            if let Some((rt, next)) = parse_table_and_alias(branch, i, true) {
                out.push(rt);
                i = next;
            }
            continue;
        }

        i += 1;
    }

    out
}

fn extract_branch_join_on_clauses(masked_sql: &str, branch: &[SqlTok]) -> String {
    let base_depth = branch.first().map_or(0, |t| t.depth);
    let mut out = String::new();
    let mut i = 0usize;
    while i < branch.len() {
        if branch[i].depth == base_depth && branch[i].upper == "ON" {
            let start = branch[i].end;
            let mut end = branch.last().map_or(start, |t| t.end);
            for tok in &branch[(i + 1)..] {
                if tok.depth == base_depth
                    && matches!(
                        tok.upper.as_str(),
                        "JOIN"
                            | "INNER"
                            | "LEFT"
                            | "RIGHT"
                            | "FULL"
                            | "CROSS"
                            | "NATURAL"
                            | "WHERE"
                            | "GROUP"
                            | "HAVING"
                            | "ORDER"
                            | "LIMIT"
                            | "OFFSET"
                            | "FETCH"
                            | "FOR"
                            | "RETURNING"
                            | "UNION"
                            | "INTERSECT"
                            | "EXCEPT"
                            | "WINDOW"
                    )
                {
                    end = tok.start;
                    break;
                }
            }
            if let Some(seg) = masked_sql.get(start..end) {
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(seg);
            }
        }
        i += 1;
    }
    out
}

/// Extracts top-level `WHERE` clause text from an inline SQL statement (ignoring comments, string
/// literals, CTE bodies, and parenthesized subqueries/aggregate `FILTER (WHERE ...)`).
#[cfg(test)]
pub(crate) fn extract_top_level_where(sql: &str) -> Option<String> {
    let masked = mask_sql_literals_and_comments(sql);
    let tokens = tokenize_masked_sql(&masked);
    let start_idx = find_main_query_start_tok(&tokens);
    let branches = split_branch_token_slices(&tokens, start_idx);
    let first = branches.first()?;
    extract_branch_where(&masked, first).map(str::to_string)
}

#[cfg(test)]
pub(crate) fn extract_referenced_tables(sql: &str) -> Vec<ReferencedTable> {
    let masked = mask_sql_literals_and_comments(sql);
    let tokens = tokenize_masked_sql(&masked);
    let start_idx = find_main_query_start_tok(&tokens);
    let mut all = Vec::new();
    for branch in split_branch_token_slices(&tokens, start_idx) {
        all.extend(extract_branch_tables(branch));
    }
    all
}

pub(crate) fn validate_inline_explicit_scope(
    sql_pg: &str,
    scoped_cols: &[(String, Span)],
) -> syn::Result<()> {
    if scoped_cols.is_empty() {
        return Ok(());
    }
    let masked = mask_sql_literals_and_comments(sql_pg);
    let tokens = tokenize_masked_sql(&masked);
    let start_idx = find_main_query_start_tok(&tokens);
    let branches = split_branch_token_slices(&tokens, start_idx);
    if branches.is_empty() {
        return validate_where_references_scoped_columns_in(scoped_cols, None, "WHERE clause");
    }
    for branch in branches {
        let where_clause = extract_branch_where(&masked, branch);
        validate_where_references_scoped_columns_in(scoped_cols, where_clause, "WHERE clause")?;
    }
    Ok(())
}

fn refs_match_table_scope(
    refs: &[String],
    col: &str,
    rt: &ReferencedTable,
    multi_table: bool,
) -> bool {
    if !multi_table || col.contains('.') {
        return clause_refs_match_column(refs, col);
    }
    let bare_table = rt.table.split('.').next_back().unwrap_or(&rt.table);
    refs.iter().any(|r| {
        if let Some((qual, ident)) = r.rsplit_once('.') {
            ident.eq_ignore_ascii_case(col)
                && (qual.eq_ignore_ascii_case(bare_table)
                    || qual.eq_ignore_ascii_case(&rt.table)
                    || rt
                        .alias
                        .as_ref()
                        .is_some_and(|a| qual.eq_ignore_ascii_case(a)))
        } else {
            r.eq_ignore_ascii_case(col)
        }
    })
}

pub(crate) fn validate_inline_policy_scope(
    sql_pg: &str,
    policy: &LoadedScopePolicy,
    span: Span,
) -> syn::Result<()> {
    let masked = mask_sql_literals_and_comments(sql_pg);
    let tokens = tokenize_masked_sql(&masked);
    let start_idx = find_main_query_start_tok(&tokens);
    let branches = split_branch_token_slices(&tokens, start_idx);

    for branch in branches {
        match detect_branch_kind(branch) {
            StmtKind::Select | StmtKind::Update | StmtKind::Delete => {}
            StmtKind::Other => continue,
        }

        let tables = extract_branch_tables(branch);
        if tables.is_empty() {
            continue;
        }
        let multi_table = tables.len() > 1;
        let where_clause = extract_branch_where(&masked, branch);
        let where_refs = where_clause
            .map(extract_clause_identifiers)
            .unwrap_or_default();
        let join_on_clause = if tables.iter().any(|t| t.is_join) {
            Some(extract_branch_join_on_clauses(&masked, branch))
        } else {
            None
        };
        let join_on_refs = join_on_clause
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(extract_clause_identifiers)
            .unwrap_or_default();

        for rt in &tables {
            let Some(req_cols) = lookup_table_scope(&policy.tables, &rt.table) else {
                continue;
            };
            for col in req_cols {
                let matched_in_where = refs_match_table_scope(&where_refs, col, rt, multi_table);
                let matched_in_join_on =
                    rt.is_join && refs_match_table_scope(&join_on_refs, col, rt, multi_table);
                if !matched_in_where && !matched_in_join_on {
                    return Err(syn::Error::new(
                        span,
                        format!(
                            "Table '{}' requires scope column '{}' (configured in parsql.toml [scope.tables]): reference '{}' in WHERE clause or mark the query `unscoped`",
                            rt.table, col, col
                        ),
                    ));
                }
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_scope_tables_toml_supports_single_array_schema_and_comments() {
        let toml = r#"
[migrations]
directory = "migrations"

[scope.tables]
vaults = "user_id" # trailing comment
"auth.sessions" = ["tenant_id", "user_id"]
posts = [
    "author_id", # inline comment
]

[database]
url = "postgres://localhost/app"
"#;
        let parsed = parse_scope_tables_toml(toml, Span::call_site()).expect("valid scope toml");
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed.get("vaults").unwrap(), &vec!["user_id".to_string()]);
        assert_eq!(
            parsed.get("auth.sessions").unwrap(),
            &vec!["tenant_id".to_string(), "user_id".to_string()]
        );
        assert_eq!(
            parsed.get("posts").unwrap(),
            &vec!["author_id".to_string()]
        );
    }

    #[test]
    fn parse_scope_tables_toml_rejects_empty_and_malformed_entries() {
        let empty_arr = "[scope.tables]\nvaults = []\n";
        assert!(parse_scope_tables_toml(empty_arr, Span::call_site()).is_err());

        let unquoted = "[scope.tables]\nvaults = user_id\n";
        assert!(parse_scope_tables_toml(unquoted, Span::call_site()).is_err());

        let dup = "[scope.tables]\nvaults = \"user_id\"\nvaults = \"tenant_id\"\n";
        assert!(parse_scope_tables_toml(dup, Span::call_site()).is_err());
    }

    #[test]
    fn extract_where_and_tables_ignores_comments_strings_and_subqueries() {
        let sql = r#"
            WITH recent AS (SELECT id FROM logs)
            SELECT u.id, COUNT(*) FILTER (WHERE active = true)
            FROM "public"."vaults" v
            JOIN items i ON i.vault_id = v.id AND i.user_id = v.user_id
            WHERE v.id = $1 AND v.user_id = $2 AND note <> 'WHERE user_id = 0' -- user_id comment
            ORDER BY v.created_at DESC
        "#;
        let tables = extract_referenced_tables(sql);
        assert_eq!(tables.len(), 2);
        assert_eq!(tables[0].table, "public.vaults");
        assert_eq!(tables[0].alias.as_deref(), Some("v"));
        assert!(!tables[0].is_join);
        assert_eq!(tables[1].table, "items");
        assert_eq!(tables[1].alias.as_deref(), Some("i"));
        assert!(tables[1].is_join);

        let where_text = extract_top_level_where(sql).expect("where clause");
        assert!(where_text.contains("v.user_id = $2"));
        assert!(!where_text.contains("ORDER BY"));
    }
}
