//! Offline database schema extraction from SQL DDL and migration files.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::error::{MigrationError, Result};
use crate::introspect::{
    ColumnSchema, DatabaseSchema, ForeignKeySchema, IndexSchema, TableSchema,
};
use crate::loader::load_migrations_from_dir;

/// Normalizes a user-supplied dialect hint to `"sqlite"` or `"postgresql"`.
fn normalize_explicit_dialect(dialect: &str) -> Result<&'static str> {
    match dialect.trim().to_ascii_lowercase().as_str() {
        "sqlite" => Ok("sqlite"),
        "postgres" | "postgresql" | "scramdb" => Ok("postgresql"),
        other => Err(MigrationError::Custom(format!(
            "Unsupported dialect '{other}'. Expected 'auto', 'postgres', 'postgresql', 'scramdb', or 'sqlite'"
        ))),
    }
}

/// Detects `"sqlite"` vs `"postgresql"` dialect heuristically from migration SQL text.
fn detect_dialect_from_sql(chunks: &[&str]) -> &'static str {
    let mut sqlite_score = 0usize;
    let mut pg_score = 0usize;

    for chunk in chunks {
        let upper = chunk.to_ascii_uppercase();
        for kw in ["AUTOINCREMENT", "WITHOUT ROWID", "PRAGMA "] {
            if upper.contains(kw) {
                sqlite_score += 2;
            }
        }
        for kw in [
            "BIGSERIAL",
            "SMALLSERIAL",
            " SERIAL",
            "TIMESTAMPTZ",
            "TIMESTAMP WITH TIME ZONE",
            "JSONB",
            "BYTEA",
            " UUID",
            "USING ANODE",
            "VECTOR(",
            "::",
            "$$",
        ] {
            if upper.contains(kw) {
                pg_score += 2;
            }
        }
    }

    if sqlite_score > pg_score {
        "sqlite"
    } else {
        "postgresql"
    }
}

/// Parses a single SQL DDL script into a structured [`DatabaseSchema`] without a live database.
pub fn parse_ddl_schema(sql: &str, dialect: &str) -> Result<DatabaseSchema> {
    parse_ddl_schemas(&[sql], dialect)
}

/// Parses ordered SQL DDL migration scripts into a structured [`DatabaseSchema`] without a live
/// database connection.
pub fn parse_ddl_schemas(sql_chunks: &[&str], dialect: &str) -> Result<DatabaseSchema> {
    let resolved = if dialect.trim().eq_ignore_ascii_case("auto") {
        detect_dialect_from_sql(sql_chunks)
    } else {
        normalize_explicit_dialect(dialect)?
    };

    #[cfg(feature = "sqlite")]
    if resolved == "sqlite" {
        let conn = rusqlite::Connection::open_in_memory()
            .map_err(|e| MigrationError::database(e.to_string()))?;
        for chunk in sql_chunks {
            if !chunk.trim().is_empty() {
                conn.execute_batch(chunk)
                    .map_err(|e| MigrationError::database(format!("SQLite DDL error: {e}")))?;
            }
        }
        return crate::introspect::introspect_sqlite(&conn);
    }

    let default_schema = if resolved == "sqlite" { "main" } else { "public" };
    let mut tables: BTreeMap<String, TableSchema> = BTreeMap::new();

    for chunk in sql_chunks {
        for stmt in split_sql_statements(chunk) {
            apply_statement(&stmt, default_schema, &mut tables);
        }
    }

    let mut ordered_tables: Vec<TableSchema> = tables.into_values().collect();
    ordered_tables.sort_by(|a, b| a.schema.cmp(&b.schema).then_with(|| a.name.cmp(&b.name)));

    Ok(DatabaseSchema {
        schema_version: 1,
        dialect: resolved.to_string(),
        tables: ordered_tables,
    })
}

/// Extracts an offline [`DatabaseSchema`] from a migration directory or `.sql` schema file.
///
/// For `sqlite` (with the `sqlite` feature enabled), executes migrations on an in-memory `SQLite`
/// database and introspects it via [`crate::introspect::introspect_sqlite`]. For `postgresql` /
/// `scramdb`, parses `CREATE TABLE`, `CREATE INDEX`, `ALTER TABLE`, and `DROP TABLE` statements.
pub fn introspect_from_migrations(
    path: &Path,
    dialect: Option<&str>,
) -> Result<DatabaseSchema> {
    let sql_list = load_sql_chunks(path)?;
    if sql_list.is_empty() {
        return Err(MigrationError::Custom(format!(
            "No SQL migration files found at '{}'",
            path.display()
        )));
    }
    let refs: Vec<&str> = sql_list.iter().map(String::as_str).collect();
    let requested = dialect.unwrap_or("auto");
    parse_ddl_schemas(&refs, requested)
}

fn load_sql_chunks(path: &Path) -> Result<Vec<String>> {
    if path.is_file() {
        let content = fs::read_to_string(path)?;
        return Ok(vec![content]);
    }
    if !path.is_dir() {
        return Err(MigrationError::Custom(format!(
            "Migration path '{}' does not exist",
            path.display()
        )));
    }

    if let Ok(migrations) = load_migrations_from_dir(path)
        && !migrations.is_empty()
    {
        return Ok(migrations.into_iter().map(|m| m.up_sql).collect());
    }

    let mut files: Vec<_> = fs::read_dir(path)?
        .filter_map(std::result::Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("sql"))
                && !p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(".down.sql") || n == "down.sql")
        })
        .collect();
    files.sort();

    let mut out = Vec::with_capacity(files.len());
    for file in files {
        out.push(fs::read_to_string(file)?);
    }
    Ok(out)
}

fn split_sql_statements(sql: &str) -> Vec<String> {
    let mut stmts = Vec::new();
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut start = 0usize;
    let mut i = 0usize;
    let mut depth = 0usize;

    while i < len {
        let ch = sql[i..].chars().next().expect("valid utf-8 boundary");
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
            }
            '"' => {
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
            }
            '-' if i + 1 < len && bytes[i + 1] == b'-' => {
                i += 2;
                while i < len && bytes[i] != b'\n' {
                    i += sql[i..].chars().next().expect("valid utf-8").len_utf8();
                }
            }
            '/' if i + 1 < len && bytes[i + 1] == b'*' => {
                i += 2;
                while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += sql[i..].chars().next().expect("valid utf-8").len_utf8();
                }
                i = if i + 1 < len { i + 2 } else { len };
            }
            '$' => {
                if let Some(tag_len) = match_dollar_tag(&sql[i..]) {
                    let tag = &sql[i..i + tag_len];
                    if let Some(end_rel) = sql[i + tag_len..].find(tag) {
                        i += tag_len + end_rel + tag_len;
                    } else {
                        i = len;
                    }
                } else {
                    i += 1;
                }
            }
            '(' => {
                depth += 1;
                i += 1;
            }
            ')' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            ';' if depth == 0 => {
                let piece = strip_leading_comments(&sql[start..i]).trim();
                if !piece.is_empty() {
                    stmts.push(piece.to_string());
                }
                i += 1;
                start = i;
            }
            _ => {
                i += ch.len_utf8();
            }
        }
    }

    let tail = strip_leading_comments(&sql[start..]).trim();
    if !tail.is_empty() {
        stmts.push(tail.to_string());
    }

    stmts
}

fn match_dollar_tag(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.len() < 2 || bytes[0] != b'$' {
        return None;
    }
    if bytes[1] == b'$' {
        return Some(2);
    }
    if !(bytes[1].is_ascii_alphabetic() || bytes[1] == b'_') {
        return None;
    }
    let mut idx = 2usize;
    while idx < bytes.len() {
        if bytes[idx] == b'$' {
            return Some(idx + 1);
        }
        if !(bytes[idx].is_ascii_alphanumeric() || bytes[idx] == b'_') {
            return None;
        }
        idx += 1;
    }
    None
}

fn strip_leading_comments(raw: &str) -> &str {
    let mut s = raw;
    loop {
        s = s.trim_start();
        if let Some(after) = s.strip_prefix("--") {
            if let Some(nl) = after.find('\n') {
                s = &after[nl + 1..];
                continue;
            }
            return "";
        }
        if let Some(after) = s.strip_prefix("/*") {
            if let Some(end) = after.find("*/") {
                s = &after[end + 2..];
                continue;
            }
            return "";
        }
        break;
    }
    s
}

#[derive(Debug, Clone)]
enum Tok {
    Word(String),
    Quoted(String),
    LParen,
    RParen,
    Comma,
    Dot,
    Other(String),
}

impl Tok {
    fn as_upper(&self) -> Option<String> {
        match self {
            Self::Word(w) | Self::Quoted(w) => Some(w.to_ascii_uppercase()),
            Self::LParen | Self::RParen | Self::Comma | Self::Dot | Self::Other(_) => None,
        }
    }

    fn as_ident(&self) -> Option<&str> {
        match self {
            Self::Word(w) | Self::Quoted(w) => Some(w.as_str()),
            _ => None,
        }
    }

    fn is_kw(&self, kw: &str) -> bool {
        matches!(self, Self::Word(w) if w.eq_ignore_ascii_case(kw))
    }
}

fn read_quoted(sql: &str, bytes: &[u8], start_quote: usize, quote_byte: u8) -> (String, usize) {
    let len = bytes.len();
    let mut i = start_quote + 1;
    let mut buf = String::new();
    while i < len {
        if bytes[i] == quote_byte {
            i += 1;
            if i < len && bytes[i] == quote_byte {
                buf.push(char::from(quote_byte));
                i += 1;
            } else {
                break;
            }
        } else {
            let c = sql[i..].chars().next().expect("valid utf-8");
            buf.push(c);
            i += c.len_utf8();
        }
    }
    (buf, i)
}

fn tokenize_sql(sql: &str) -> Vec<Tok> {
    let mut toks = Vec::new();
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        let ch = sql[i..].chars().next().expect("valid utf-8");
        if ch.is_whitespace() {
            i += ch.len_utf8();
            continue;
        }
        if ch == '-' && i + 1 < len && bytes[i + 1] == b'-' {
            while i < len && bytes[i] != b'\n' {
                i += sql[i..].chars().next().expect("valid utf-8").len_utf8();
            }
            continue;
        }
        if ch == '/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += sql[i..].chars().next().expect("valid utf-8").len_utf8();
            }
            i = if i + 1 < len { i + 2 } else { len };
            continue;
        }
        match ch {
            '(' => {
                toks.push(Tok::LParen);
                i += 1;
            }
            ')' => {
                toks.push(Tok::RParen);
                i += 1;
            }
            ',' => {
                toks.push(Tok::Comma);
                i += 1;
            }
            '.' => {
                toks.push(Tok::Dot);
                i += 1;
            }
            '"' => {
                let (ident, next_i) = read_quoted(sql, bytes, i, b'"');
                toks.push(Tok::Quoted(ident));
                i = next_i;
            }
            '\'' => {
                let (_, next_i) = read_quoted(sql, bytes, i, b'\'');
                toks.push(Tok::Other(sql[i..next_i].to_string()));
                i = next_i;
            }
            _ if ch.is_ascii_alphanumeric() || ch == '_' => {
                let start = i;
                while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                toks.push(Tok::Word(sql[start..i].to_string()));
            }
            '[' if i + 1 < len && bytes[i + 1] == b']' => {
                toks.push(Tok::Other("[]".to_string()));
                i += 2;
            }
            ':' if i + 1 < len && bytes[i + 1] == b':' => {
                toks.push(Tok::Other("::".to_string()));
                i += 2;
            }
            _ => {
                toks.push(Tok::Other(ch.to_string()));
                i += ch.len_utf8();
            }
        }
    }
    toks
}

fn parse_qualified_ident(
    toks: &[Tok],
    pos: usize,
    default_schema: &str,
) -> Option<((String, String), usize)> {
    let first = toks.get(pos)?.as_ident()?;
    if matches!(toks.get(pos + 1), Some(Tok::Dot)) {
        let second = toks.get(pos + 2)?.as_ident()?;
        Some(((first.to_string(), second.to_string()), pos + 3))
    } else {
        Some(((default_schema.to_string(), first.to_string()), pos + 1))
    }
}

fn table_key(schema: &str, name: &str) -> String {
    format!("{}.{}", schema.to_ascii_lowercase(), name.to_ascii_lowercase())
}

fn find_matching_rparen(toks: &[Tok], lparen_idx: usize) -> Option<usize> {
    if !matches!(toks.get(lparen_idx), Some(Tok::LParen)) {
        return None;
    }
    let mut depth = 0usize;
    for (idx, tok) in toks.iter().enumerate().skip(lparen_idx) {
        match tok {
            Tok::LParen => depth += 1,
            Tok::RParen => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

fn split_top_level_commas(toks: &[Tok]) -> Vec<&[Tok]> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, tok) in toks.iter().enumerate() {
        match tok {
            Tok::LParen => depth += 1,
            Tok::RParen => depth = depth.saturating_sub(1),
            Tok::Comma if depth == 0 => {
                if start < idx {
                    parts.push(&toks[start..idx]);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    if start < toks.len() {
        parts.push(&toks[start..]);
    }
    parts
}

fn apply_statement(stmt: &str, default_schema: &str, tables: &mut BTreeMap<String, TableSchema>) {
    let toks = tokenize_sql(stmt);
    if toks.is_empty() {
        return;
    }

    if toks[0].is_kw("CREATE") {
        apply_create(&toks, default_schema, tables);
    } else if toks[0].is_kw("ALTER") && toks.get(1).is_some_and(|t| t.is_kw("TABLE")) {
        apply_alter_table(&toks, default_schema, tables);
    } else if toks[0].is_kw("DROP") {
        apply_drop(&toks, default_schema, tables);
    }
}

fn apply_create(toks: &[Tok], default_schema: &str, tables: &mut BTreeMap<String, TableSchema>) {
    let mut i = 1usize;
    let mut is_unique = false;
    while i < toks.len() {
        if toks[i].is_kw("TEMP") || toks[i].is_kw("TEMPORARY") || toks[i].is_kw("UNLOGGED") {
            i += 1;
        } else if toks[i].is_kw("UNIQUE") {
            is_unique = true;
            i += 1;
        } else {
            break;
        }
    }

    if toks.get(i).is_some_and(|t| t.is_kw("TABLE")) {
        apply_create_table(&toks[i + 1..], default_schema, tables);
    } else if toks.get(i).is_some_and(|t| t.is_kw("INDEX")) {
        apply_create_index(&toks[i + 1..], is_unique, default_schema, tables);
    }
}

fn apply_create_table(
    toks: &[Tok],
    default_schema: &str,
    tables: &mut BTreeMap<String, TableSchema>,
) {
    let mut i = 0usize;
    if toks.get(i).is_some_and(|t| t.is_kw("IF"))
        && toks.get(i + 1).is_some_and(|t| t.is_kw("NOT"))
        && toks.get(i + 2).is_some_and(|t| t.is_kw("EXISTS"))
    {
        i += 3;
    }
    let Some(((schema, name), next_i)) = parse_qualified_ident(toks, i, default_schema) else {
        return;
    };
    let Some(lparen) = toks[next_i..]
        .iter()
        .position(|t| matches!(t, Tok::LParen))
        .map(|p| next_i + p)
    else {
        return;
    };
    let Some(rparen) = find_matching_rparen(toks, lparen) else {
        return;
    };

    let mut tbl = TableSchema {
        schema: schema.clone(),
        name: name.clone(),
        columns: Vec::new(),
        indexes: Vec::new(),
        foreign_keys: Vec::new(),
    };
    for item in split_top_level_commas(&toks[lparen + 1..rparen]) {
        parse_table_item(item, default_schema, &mut tbl);
    }
    tables.insert(table_key(&schema, &name), tbl);
}

fn apply_create_index(
    toks: &[Tok],
    is_unique: bool,
    default_schema: &str,
    tables: &mut BTreeMap<String, TableSchema>,
) {
    let mut i = 0usize;
    if toks.get(i).is_some_and(|t| t.is_kw("CONCURRENTLY")) {
        i += 1;
    }
    if toks.get(i).is_some_and(|t| t.is_kw("IF"))
        && toks.get(i + 1).is_some_and(|t| t.is_kw("NOT"))
        && toks.get(i + 2).is_some_and(|t| t.is_kw("EXISTS"))
    {
        i += 3;
    }
    let idx_name = if toks.get(i).is_some_and(|t| t.is_kw("ON")) {
        format!("idx_{}", tables.len())
    } else if let Some(n) = toks.get(i).and_then(Tok::as_ident) {
        i += 1;
        n.to_string()
    } else {
        return;
    };
    if !toks.get(i).is_some_and(|t| t.is_kw("ON")) {
        return;
    }
    i += 1;
    if toks.get(i).is_some_and(|t| t.is_kw("ONLY")) {
        i += 1;
    }
    let Some(((schema, tbl_name), mut j)) = parse_qualified_ident(toks, i, default_schema) else {
        return;
    };
    if toks.get(j).is_some_and(|t| t.is_kw("USING")) {
        j += 2;
    }
    let Some(lparen) = toks.get(j..).and_then(|s| {
        s.iter()
            .position(|t| matches!(t, Tok::LParen))
            .map(|p| j + p)
    }) else {
        return;
    };
    let Some(rparen) = find_matching_rparen(toks, lparen) else {
        return;
    };
    let cols = extract_index_columns(&toks[lparen + 1..rparen]);
    if cols.is_empty() {
        return;
    }
    if let Some(tbl) = tables.get_mut(&table_key(&schema, &tbl_name))
        && !tbl.indexes.iter().any(|idx| idx.name == idx_name)
    {
        tbl.indexes.push(IndexSchema {
            name: idx_name,
            columns: cols,
            is_unique,
        });
    }
}

fn extract_index_columns(toks: &[Tok]) -> Vec<String> {
    let mut cols = Vec::new();
    for part in split_top_level_commas(toks) {
        if let Some(first) = part.first().and_then(Tok::as_ident) {
            cols.push(first.to_string());
        }
    }
    cols
}

fn is_table_constraint_start(toks: &[Tok]) -> bool {
    let Some(first) = toks.first() else {
        return false;
    };
    first.is_kw("CONSTRAINT")
        || first.is_kw("PRIMARY")
        || first.is_kw("UNIQUE")
        || first.is_kw("FOREIGN")
        || first.is_kw("CHECK")
        || first.is_kw("EXCLUDE")
        || first.is_kw("LIKE")
}

fn parse_table_item(item: &[Tok], default_schema: &str, tbl: &mut TableSchema) {
    if item.is_empty() {
        return;
    }
    if is_table_constraint_start(item) {
        parse_table_constraint(item, default_schema, tbl);
        return;
    }
    if let Some(col) = parse_column_def(item, default_schema, tbl) {
        if let Some(existing) = tbl
            .columns
            .iter_mut()
            .find(|c| c.name.eq_ignore_ascii_case(&col.name))
        {
            *existing = col;
        } else {
            tbl.columns.push(col);
        }
    }
}

fn parse_table_constraint(item: &[Tok], default_schema: &str, tbl: &mut TableSchema) {
    let mut i = 0usize;
    let mut constraint_name: Option<String> = None;
    if item.get(i).is_some_and(|t| t.is_kw("CONSTRAINT")) {
        constraint_name = item.get(i + 1).and_then(Tok::as_ident).map(str::to_string);
        i += 2;
    }

    if item.get(i).is_some_and(|t| t.is_kw("PRIMARY"))
        && item.get(i + 1).is_some_and(|t| t.is_kw("KEY"))
    {
        if let Some(lp) = item
            .get(i + 2..)
            .and_then(|s| s.iter().position(|t| matches!(t, Tok::LParen)).map(|p| i + 2 + p))
            && let Some(rp) = find_matching_rparen(item, lp)
        {
            for c in extract_index_columns(&item[lp + 1..rp]) {
                if let Some(col) = tbl
                    .columns
                    .iter_mut()
                    .find(|col| col.name.eq_ignore_ascii_case(&c))
                {
                    col.is_primary_key = true;
                    col.nullable = false;
                }
            }
        }
    } else if item.get(i).is_some_and(|t| t.is_kw("UNIQUE")) {
        if let Some(lp) = item
            .get(i + 1..)
            .and_then(|s| s.iter().position(|t| matches!(t, Tok::LParen)).map(|p| i + 1 + p))
            && let Some(rp) = find_matching_rparen(item, lp)
        {
            let cols = extract_index_columns(&item[lp + 1..rp]);
            if !cols.is_empty() {
                let idx_name = constraint_name
                    .unwrap_or_else(|| format!("{}_{}_key", tbl.name, cols.join("_")));
                tbl.indexes.push(IndexSchema {
                    name: idx_name,
                    columns: cols,
                    is_unique: true,
                });
            }
        }
    } else if item.get(i).is_some_and(|t| t.is_kw("FOREIGN"))
        && item.get(i + 1).is_some_and(|t| t.is_kw("KEY"))
    {
        let Some(lp) = item
            .get(i + 2..)
            .and_then(|s| s.iter().position(|t| matches!(t, Tok::LParen)).map(|p| i + 2 + p))
        else {
            return;
        };
        let Some(rp) = find_matching_rparen(item, lp) else {
            return;
        };
        let local_cols = extract_index_columns(&item[lp + 1..rp]);
        let after = &item[rp + 1..];
        let Some(ref_pos) = after.iter().position(|t| t.is_kw("REFERENCES")) else {
            return;
        };
        let Some(((_, ref_tbl), after_tbl)) =
            parse_qualified_ident(after, ref_pos + 1, default_schema)
        else {
            return;
        };
        let ref_cols = if matches!(after.get(after_tbl), Some(Tok::LParen)) {
            if let Some(ref_rp) = find_matching_rparen(after, after_tbl) {
                extract_index_columns(&after[after_tbl + 1..ref_rp])
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };
        for (idx, col) in local_cols.into_iter().enumerate() {
            let ref_col = ref_cols
                .get(idx)
                .or_else(|| ref_cols.first())
                .cloned()
                .unwrap_or_else(|| "id".to_string());
            tbl.foreign_keys.push(ForeignKeySchema {
                column: col,
                referenced_table: ref_tbl.clone(),
                referenced_column: ref_col,
            });
        }
    }
}

fn is_col_constraint_kw(tok: &Tok) -> bool {
    let Some(up) = tok.as_upper() else {
        return false;
    };
    matches!(
        up.as_str(),
        "NOT"
            | "NULL"
            | "PRIMARY"
            | "UNIQUE"
            | "DEFAULT"
            | "REFERENCES"
            | "CHECK"
            | "GENERATED"
            | "COLLATE"
            | "CONSTRAINT"
            | "AUTO_INCREMENT"
            | "AUTOINCREMENT"
    )
}

fn render_data_type(toks: &[Tok]) -> String {
    let mut raw = String::new();
    for tok in toks {
        match tok {
            Tok::LParen => raw.push('('),
            Tok::RParen => raw.push(')'),
            Tok::Comma => raw.push_str(", "),
            Tok::Dot => raw.push('.'),
            Tok::Word(s) | Tok::Quoted(s) => {
                if !raw.is_empty() && !raw.ends_with('(') && !raw.ends_with('.') {
                    raw.push(' ');
                }
                raw.push_str(s);
            }
            Tok::Other(s) => {
                if s == "[]" {
                    raw.push_str("[]");
                } else {
                    if !raw.is_empty() && !raw.ends_with('(') {
                        raw.push(' ');
                    }
                    raw.push_str(s);
                }
            }
        }
    }
    let normalized = raw.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "timestamptz" => "timestamp with time zone".to_string(),
        "int8" => "bigint".to_string(),
        "int4" => "integer".to_string(),
        "int2" => "smallint".to_string(),
        "bool" => "boolean".to_string(),
        _ => raw.trim().to_string(),
    }
}

fn scan_until_constraint(toks: &[Tok], start: usize) -> usize {
    let mut i = start;
    let mut paren_depth = 0usize;
    while i < toks.len() {
        match &toks[i] {
            Tok::LParen => {
                paren_depth += 1;
                i += 1;
            }
            Tok::RParen => {
                paren_depth = paren_depth.saturating_sub(1);
                i += 1;
            }
            tok if paren_depth == 0 && is_col_constraint_kw(tok) => break,
            _ => i += 1,
        }
    }
    i
}

fn parse_column_def(
    item: &[Tok],
    default_schema: &str,
    tbl: &mut TableSchema,
) -> Option<ColumnSchema> {
    let col_name = item.first()?.as_ident()?.to_string();
    let type_end = scan_until_constraint(item, 1);
    let data_type = render_data_type(&item[1..type_end]);
    let mut col = ColumnSchema {
        name: col_name,
        data_type,
        nullable: true,
        default_value: None,
        is_primary_key: false,
    };

    let mut i = type_end;
    while i < item.len() {
        if item[i].is_kw("CONSTRAINT") {
            i += 2;
        } else if item[i].is_kw("NOT") && item.get(i + 1).is_some_and(|t| t.is_kw("NULL")) {
            col.nullable = false;
            i += 2;
        } else if item[i].is_kw("NULL") {
            col.nullable = true;
            i += 1;
        } else if item[i].is_kw("PRIMARY") && item.get(i + 1).is_some_and(|t| t.is_kw("KEY")) {
            col.is_primary_key = true;
            col.nullable = false;
            i += 2;
        } else if item[i].is_kw("UNIQUE") {
            tbl.indexes.push(IndexSchema {
                name: format!("{}_{}_key", tbl.name, col.name),
                columns: vec![col.name.clone()],
                is_unique: true,
            });
            i += 1;
        } else if item[i].is_kw("DEFAULT") {
            let def_start = i + 1;
            let def_end = scan_until_constraint(item, def_start);
            if def_start < def_end {
                col.default_value = Some(render_data_type(&item[def_start..def_end]));
            }
            i = def_end;
        } else if item[i].is_kw("REFERENCES") {
            i = parse_inline_reference(item, i + 1, default_schema, &col.name, tbl);
        } else if item[i].is_kw("CHECK") || item[i].is_kw("GENERATED") {
            i += 1;
            if matches!(item.get(i), Some(Tok::LParen))
                && let Some(rp) = find_matching_rparen(item, i)
            {
                i = rp + 1;
            }
        } else {
            i += 1;
        }
    }

    Some(col)
}

fn parse_inline_reference(
    item: &[Tok],
    pos: usize,
    default_schema: &str,
    col_name: &str,
    tbl: &mut TableSchema,
) -> usize {
    let Some(((_, ref_tbl), after_tbl)) = parse_qualified_ident(item, pos, default_schema) else {
        return pos;
    };
    let mut ref_col = "id".to_string();
    let mut next_i = after_tbl;
    if matches!(item.get(after_tbl), Some(Tok::LParen))
        && let Some(rp) = find_matching_rparen(item, after_tbl)
    {
        if let Some(c) = item.get(after_tbl + 1).and_then(Tok::as_ident) {
            ref_col = c.to_string();
        }
        next_i = rp + 1;
    }
    tbl.foreign_keys.push(ForeignKeySchema {
        column: col_name.to_string(),
        referenced_table: ref_tbl,
        referenced_column: ref_col,
    });
    next_i
}

fn apply_alter_table(
    toks: &[Tok],
    default_schema: &str,
    tables: &mut BTreeMap<String, TableSchema>,
) {
    let mut i = 2usize;
    if toks.get(i).is_some_and(|t| t.is_kw("IF"))
        && toks.get(i + 1).is_some_and(|t| t.is_kw("EXISTS"))
    {
        i += 2;
    }
    if toks.get(i).is_some_and(|t| t.is_kw("ONLY")) {
        i += 1;
    }
    let Some(((schema, name), rest_idx)) = parse_qualified_ident(toks, i, default_schema) else {
        return;
    };
    let mut key = table_key(&schema, &name);

    for action in split_top_level_commas(&toks[rest_idx..]) {
        if action.is_empty() {
            continue;
        }
        if action[0].is_kw("RENAME") && action.get(1).is_some_and(|t| t.is_kw("TO")) {
            if let Some(new_name) = action.get(2).and_then(Tok::as_ident)
                && let Some(mut tbl) = tables.remove(&key)
            {
                tbl.name = new_name.to_string();
                key = table_key(&tbl.schema, &tbl.name);
                tables.insert(key.clone(), tbl);
            }
            continue;
        }

        let Some(tbl) = tables.get_mut(&key) else {
            continue;
        };

        if action[0].is_kw("ADD") {
            let mut j = 1usize;
            if action.get(j).is_some_and(|t| t.is_kw("COLUMN")) {
                j += 1;
            }
            if action.get(j).is_some_and(|t| t.is_kw("IF"))
                && action.get(j + 1).is_some_and(|t| t.is_kw("NOT"))
                && action.get(j + 2).is_some_and(|t| t.is_kw("EXISTS"))
            {
                j += 3;
            }
            if let Some(rest) = action.get(j..) {
                parse_table_item(rest, default_schema, tbl);
            }
        } else if action[0].is_kw("DROP") {
            apply_alter_drop(action, tbl);
        } else if action[0].is_kw("RENAME") {
            apply_alter_rename_col(action, tbl);
        } else if action[0].is_kw("ALTER") {
            apply_alter_column(action, tbl);
        }
    }
}

fn apply_alter_drop(action: &[Tok], tbl: &mut TableSchema) {
    let mut j = 1usize;
    if action.get(j).is_some_and(|t| {
        t.is_kw("CONSTRAINT")
            || t.is_kw("PRIMARY")
            || t.is_kw("FOREIGN")
            || t.is_kw("INDEX")
    }) {
        return;
    }
    if action.get(j).is_some_and(|t| t.is_kw("COLUMN")) {
        j += 1;
    }
    if action.get(j).is_some_and(|t| t.is_kw("IF"))
        && action.get(j + 1).is_some_and(|t| t.is_kw("EXISTS"))
    {
        j += 2;
    }
    if let Some(col_name) = action.get(j).and_then(Tok::as_ident) {
        tbl.columns
            .retain(|c| !c.name.eq_ignore_ascii_case(col_name));
    }
}

fn apply_alter_rename_col(action: &[Tok], tbl: &mut TableSchema) {
    let mut j = 1usize;
    if action.get(j).is_some_and(|t| t.is_kw("COLUMN")) {
        j += 1;
    }
    if let (Some(old), true, Some(new)) = (
        action.get(j).and_then(Tok::as_ident),
        action.get(j + 1).is_some_and(|t| t.is_kw("TO")),
        action.get(j + 2).and_then(Tok::as_ident),
    ) && let Some(col) = tbl
        .columns
        .iter_mut()
        .find(|c| c.name.eq_ignore_ascii_case(old))
    {
        col.name = new.to_string();
    }
}

fn apply_alter_column(action: &[Tok], tbl: &mut TableSchema) {
    let mut j = 1usize;
    if action.get(j).is_some_and(|t| t.is_kw("COLUMN")) {
        j += 1;
    }
    let Some(col_name) = action.get(j).and_then(Tok::as_ident) else {
        return;
    };
    j += 1;
    let Some(col) = tbl
        .columns
        .iter_mut()
        .find(|c| c.name.eq_ignore_ascii_case(col_name))
    else {
        return;
    };
    if action.get(j).is_some_and(|t| t.is_kw("SET"))
        && action.get(j + 1).is_some_and(|t| t.is_kw("NOT"))
        && action.get(j + 2).is_some_and(|t| t.is_kw("NULL"))
    {
        col.nullable = false;
    } else if action.get(j).is_some_and(|t| t.is_kw("DROP"))
        && action.get(j + 1).is_some_and(|t| t.is_kw("NOT"))
        && action.get(j + 2).is_some_and(|t| t.is_kw("NULL"))
    {
        col.nullable = true;
    } else if action.get(j).is_some_and(|t| t.is_kw("SET"))
        && action.get(j + 1).is_some_and(|t| t.is_kw("DEFAULT"))
    {
        col.default_value = action.get(j + 2..).map(render_data_type);
    } else if action.get(j).is_some_and(|t| t.is_kw("DROP"))
        && action.get(j + 1).is_some_and(|t| t.is_kw("DEFAULT"))
    {
        col.default_value = None;
    } else if let Some(type_pos) = action
        .get(j..)
        .and_then(|s| s.iter().position(|t| t.is_kw("TYPE")).map(|p| j + p + 1))
        && let Some(ty_toks) = action.get(type_pos..)
    {
        let end = ty_toks
            .iter()
            .position(|t| t.is_kw("USING"))
            .unwrap_or(ty_toks.len());
        col.data_type = render_data_type(&ty_toks[..end]);
    }
}

fn apply_drop(toks: &[Tok], default_schema: &str, tables: &mut BTreeMap<String, TableSchema>) {
    let mut i = 1usize;
    if toks.get(i).is_some_and(|t| t.is_kw("TABLE")) {
        i += 1;
        if toks.get(i).is_some_and(|t| t.is_kw("IF"))
            && toks.get(i + 1).is_some_and(|t| t.is_kw("EXISTS"))
        {
            i += 2;
        }
        for part in split_top_level_commas(&toks[i..]) {
            if let Some(((schema, name), _)) = parse_qualified_ident(part, 0, default_schema) {
                tables.remove(&table_key(&schema, &name));
            }
        }
    } else if toks.get(i).is_some_and(|t| t.is_kw("INDEX")) {
        i += 1;
        if toks.get(i).is_some_and(|t| t.is_kw("CONCURRENTLY")) {
            i += 1;
        }
        if toks.get(i).is_some_and(|t| t.is_kw("IF"))
            && toks.get(i + 1).is_some_and(|t| t.is_kw("EXISTS"))
        {
            i += 2;
        }
        if let Some((_, idx_name)) =
            parse_qualified_ident(toks, i, default_schema).map(|(p, _)| p)
        {
            for tbl in tables.values_mut() {
                tbl.indexes
                    .retain(|idx| !idx.name.eq_ignore_ascii_case(&idx_name));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_parse_postgres_ddl_create_alter_index_and_drop() {
        let m1 = r"
            CREATE FUNCTION noop() RETURNS void AS $$
            BEGIN
                -- contains ; inside dollar quotes
                PERFORM 1;
            END;
            $$ LANGUAGE plpgsql;

            CREATE TABLE IF NOT EXISTS public.users (
                id BIGINT PRIMARY KEY,
                email TEXT NOT NULL UNIQUE,
                bio CHARACTER VARYING(255) NULL,
                score DOUBLE PRECISION NOT NULL DEFAULT 0,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );

            CREATE TABLE vaults (
                id UUID PRIMARY KEY,
                user_id BIGINT NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
                tags TEXT[] NOT NULL,
                embedding VECTOR(3)
            );

            CREATE INDEX CONCURRENTLY IF NOT EXISTS idx_vaults_user_id ON vaults (user_id);
        ";

        let m2 = r"
            ALTER TABLE users
                ADD COLUMN role TEXT NOT NULL DEFAULT 'user',
                ALTER COLUMN bio SET NOT NULL,
                DROP COLUMN score;
            CREATE TABLE temp_drop (id INT PRIMARY KEY);
            DROP TABLE IF EXISTS temp_drop;
        ";

        let schema = parse_ddl_schemas(&[m1, m2], "postgres").unwrap();
        assert_eq!(schema.dialect, "postgresql");
        assert_eq!(schema.schema_version, 1);
        assert_eq!(schema.tables.len(), 2);

        let users = schema.tables.iter().find(|t| t.name == "users").unwrap();
        assert_eq!(users.schema, "public");
        assert!(users.columns.iter().all(|c| c.name != "score"));
        let bio = users.columns.iter().find(|c| c.name == "bio").unwrap();
        assert!(!bio.nullable);
        let role = users.columns.iter().find(|c| c.name == "role").unwrap();
        assert!(!role.nullable);
        assert!(users.indexes.iter().any(|i| i.is_unique && i.columns == vec!["email"]));

        let vaults = schema.tables.iter().find(|t| t.name == "vaults").unwrap();
        assert_eq!(vaults.foreign_keys.len(), 1);
        assert_eq!(vaults.foreign_keys[0].referenced_table, "users");
        assert_eq!(vaults.foreign_keys[0].referenced_column, "id");
        assert!(vaults.indexes.iter().any(|i| i.name == "idx_vaults_user_id"));
    }

    #[test]
    fn test_introspect_from_migrations_directory_and_auto_dialect() {
        let dir = tempdir().unwrap();
        fs::write(
            dir.path().join("001_init.up.sql"),
            "CREATE TABLE devices (id TEXT PRIMARY KEY, revoked INTEGER NOT NULL DEFAULT 0);",
        )
        .unwrap();
        fs::write(dir.path().join("001_init.down.sql"), "DROP TABLE devices;").unwrap();

        let schema = introspect_from_migrations(dir.path(), Some("sqlite")).unwrap();
        assert_eq!(schema.dialect, "sqlite");
        assert_eq!(schema.tables.len(), 1);
        assert_eq!(schema.tables[0].name, "devices");

        // Auto dialect picks postgresql when pg keywords appear
        let pg_dir = tempdir().unwrap();
        fs::write(
            pg_dir.path().join("001_pg.sql"),
            "CREATE TABLE items (id BIGSERIAL PRIMARY KEY, meta JSONB NOT NULL, updated_at TIMESTAMPTZ NOT NULL);",
        )
        .unwrap();
        let pg_schema = introspect_from_migrations(pg_dir.path(), Some("auto")).unwrap();
        assert_eq!(pg_schema.dialect, "postgresql");
        assert_eq!(pg_schema.tables[0].name, "items");
    }

    #[test]
    fn test_multi_migration_alter_drop_constraint_rename_and_sqlite_alter() {
        let m1 = r"
            CREATE TABLE accounts (
                id BIGINT PRIMARY KEY,
                handle TEXT NOT NULL,
                bio TEXT,
                old_col TEXT NOT NULL,
                CONSTRAINT uq_handle UNIQUE (handle)
            );
        ";
        let m2 = r"
            ALTER TABLE accounts
                DROP CONSTRAINT uq_handle,
                DROP COLUMN old_col,
                RENAME COLUMN handle TO username,
                ALTER COLUMN bio SET NOT NULL,
                ALTER COLUMN id TYPE BIGINT;
            ALTER TABLE accounts ADD COLUMN active BOOLEAN NOT NULL DEFAULT true;
        ";
        let schema = parse_ddl_schemas(&[m1, m2], "postgres").unwrap();
        let tbl = schema.tables.iter().find(|t| t.name == "accounts").unwrap();
        assert!(tbl.columns.iter().any(|c| c.name == "username"));
        assert!(tbl.columns.iter().all(|c| c.name != "old_col" && c.name != "handle"));
        assert!(!tbl.columns.iter().find(|c| c.name == "bio").unwrap().nullable);
        assert!(tbl.columns.iter().any(|c| c.name == "active"));

        let s1 = "CREATE TABLE devices (id TEXT PRIMARY KEY, legacy TEXT);";
        let s2 = "ALTER TABLE devices ADD COLUMN trust_level TEXT NOT NULL DEFAULT 'low';
                  ALTER TABLE devices RENAME COLUMN legacy TO notes;";
        let sq_schema = parse_ddl_schemas(&[s1, s2], "sqlite").unwrap();
        let dev = sq_schema.tables.iter().find(|t| t.name == "devices").unwrap();
        assert!(dev.columns.iter().any(|c| c.name == "trust_level"));
        assert!(dev.columns.iter().any(|c| c.name == "notes"));
        assert!(dev.columns.iter().all(|c| c.name != "legacy"));
    }
}
