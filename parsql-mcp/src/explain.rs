//! Read-only SQL query validation and `EXPLAIN` execution across SQLite, PostgreSQL, and ScramDB.

use anyhow::Result;
use parsql_migrations::DatabaseKind;
use serde_json::{json, Value};

/// Validates that `sql` is a single read-only `SELECT` or `WITH ... SELECT` statement.
///
/// Rejects empty SQL, stacked statements (`;`), and mutating keywords outside literals.
pub fn validate_read_only_select(sql: &str) -> Result<String> {
    let trimmed = strip_leading_comments(sql).trim();
    if trimmed.is_empty() {
        anyhow::bail!("Query SQL cannot be empty");
    }

    let cleaned = strip_comments_and_strings(trimmed);
    let tokens: Vec<String> = cleaned
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_uppercase)
        .collect();

    let Some(first) = tokens.first().map(String::as_str) else {
        anyhow::bail!("Query contains no SQL tokens");
    };

    if !matches!(first, "SELECT" | "WITH") {
        anyhow::bail!("Only read-only SELECT or WITH queries are permitted in explain_query");
    }

    // Reject stacked statements (any ';' before trailing optional ';')
    let without_trailing_semi = cleaned.trim_end().trim_end_matches(';');
    if without_trailing_semi.contains(';') {
        anyhow::bail!("Stacked SQL statements are not permitted");
    }

    for (idx, tok) in tokens.iter().enumerate() {
        let is_replace_dml =
            tok == "REPLACE" && tokens.get(idx + 1).map(String::as_str) == Some("INTO");
        if is_replace_dml
            || matches!(
                tok.as_str(),
                "INSERT"
                    | "UPDATE"
                    | "DELETE"
                    | "DROP"
                    | "ALTER"
                    | "TRUNCATE"
                    | "CREATE"
                    | "GRANT"
                    | "REVOKE"
                    | "COPY"
                    | "MERGE"
                    | "ATTACH"
                    | "DETACH"
                    | "PRAGMA"
            )
        {
            anyhow::bail!("Mutating or privileged keyword '{tok}' is not permitted in explain_query");
        }
    }

    Ok(trimmed.trim_end_matches(';').trim().to_string())
}

/// Runs `EXPLAIN` (or `EXPLAIN ANALYZE` in a rolled-back read-only transaction) against the target database.
pub fn explain_query(database_url: &str, sql: &str, analyze: bool) -> Result<Value> {
    let clean_sql = validate_read_only_select(sql)?;
    match DatabaseKind::from_url(database_url)? {
        DatabaseKind::Sqlite => explain_sqlite(database_url, &clean_sql),
        DatabaseKind::Postgres => explain_postgres(database_url, &clean_sql, analyze),
    }
}

#[cfg(feature = "sqlite")]
fn explain_sqlite(database_url: &str, sql: &str) -> Result<Value> {
    let db_path = database_url
        .strip_prefix("sqlite://")
        .or_else(|| database_url.strip_prefix("sqlite:"))
        .unwrap_or(database_url);
    let conn = rusqlite::Connection::open(db_path)?;
    conn.execute_batch("PRAGMA query_only = ON;")?;
    let explain_sql = format!("EXPLAIN QUERY PLAN {sql}");
    let mut stmt = conn.prepare(&explain_sql)?;
    let rows = stmt.query_map([], |r| {
        Ok(json!({
            "id": r.get::<_, i64>(0)?,
            "parent": r.get::<_, i64>(1)?,
            "notused": r.get::<_, i64>(2)?,
            "detail": r.get::<_, String>(3)?,
        }))
    })?;

    let mut steps = Vec::new();
    for row in rows {
        steps.push(row?);
    }

    Ok(json!({
        "dialect": "sqlite",
        "sql": sql,
        "plan": steps
    }))
}

#[cfg(not(feature = "sqlite"))]
fn explain_sqlite(_database_url: &str, _sql: &str) -> Result<Value> {
    anyhow::bail!("SQLite support is not enabled in parsql-mcp")
}

#[cfg(feature = "postgres")]
fn explain_postgres(database_url: &str, sql: &str, analyze: bool) -> Result<Value> {
    use postgres::types::{FromSql, Type};
    use std::error::Error as StdError;

    struct RawUtf8(String);

    impl<'a> FromSql<'a> for RawUtf8 {
        fn from_sql(
            _ty: &Type,
            raw: &'a [u8],
        ) -> std::result::Result<Self, Box<dyn StdError + Sync + Send>> {
            let text = std::str::from_utf8(raw)?;
            Ok(Self(text.to_string()))
        }

        fn accepts(ty: &Type) -> bool {
            matches!(
                *ty,
                Type::JSON | Type::JSONB | Type::TEXT | Type::VARCHAR | Type::UNKNOWN
            )
        }
    }

    let mut client = parsql_migrations::tls::connect_postgres_sync(database_url)?;
    client.batch_execute("BEGIN READ ONLY; SET LOCAL statement_timeout = '5000ms';")?;

    let explain_sql = if analyze {
        format!("EXPLAIN (ANALYZE, FORMAT JSON) {sql}")
    } else {
        format!("EXPLAIN (FORMAT JSON) {sql}")
    };

    let result = client.query(&explain_sql, &[]);
    let _ = client.batch_execute("ROLLBACK");

    match result {
        Ok(rows) => {
            if let Some(first) = rows.first()
                && let Ok(raw) = first.try_get::<_, RawUtf8>(0)
                && let Ok(parsed) = serde_json::from_str::<Value>(&raw.0)
            {
                return Ok(json!({
                    "dialect": "postgresql",
                    "analyzed": analyze,
                    "sql": sql,
                    "plan": parsed
                }));
            }
            let text_rows: Vec<String> = rows
                .iter()
                .filter_map(|r| r.try_get::<_, RawUtf8>(0).ok().map(|v| v.0))
                .collect();
            Ok(json!({
                "dialect": "postgresql",
                "analyzed": analyze,
                "sql": sql,
                "plan": text_rows
            }))
        }
        Err(err) => {
            if !should_fallback_from_format_json(&err) {
                return Err(err.into());
            }
            // Fallback to plain EXPLAIN [ANALYZE] text if FORMAT JSON is unsupported on a proxy/engine
            client.batch_execute("BEGIN READ ONLY; SET LOCAL statement_timeout = '5000ms';")?;
            let fallback_sql = if analyze {
                format!("EXPLAIN ANALYZE {sql}")
            } else {
                format!("EXPLAIN {sql}")
            };
            let rows = client.query(&fallback_sql, &[]);
            let _ = client.batch_execute("ROLLBACK");
            let rows = rows?;
            let lines: Vec<String> = rows
                .iter()
                .filter_map(|r| r.try_get::<_, RawUtf8>(0).ok().map(|v| v.0))
                .collect();
            Ok(json!({
                "dialect": "postgresql",
                "analyzed": analyze,
                "sql": sql,
                "plan": lines
            }))
        }
    }
}

#[cfg(feature = "postgres")]
fn should_fallback_from_format_json(err: &postgres::Error) -> bool {
    if let Some(db) = err.as_db_error() {
        is_format_json_unsupported(Some(db.code().code()), db.message())
    } else {
        is_format_json_unsupported(None, &err.to_string())
    }
}

#[cfg(feature = "postgres")]
fn is_format_json_unsupported(sqlstate: Option<&str>, message: &str) -> bool {
    // Never retry QUERY_CANCELED / statement_timeout or other execution errors.
    if sqlstate == Some("57014") {
        return false;
    }
    let msg_lower = message.to_ascii_lowercase();
    let mentions_format_json = msg_lower.contains("format") || msg_lower.contains("json");
    matches!(sqlstate, Some("42601" | "0A000")) || mentions_format_json
}

#[cfg(not(feature = "postgres"))]
fn explain_postgres(_database_url: &str, _sql: &str, _analyze: bool) -> Result<Value> {
    anyhow::bail!("PostgreSQL support is not enabled in parsql-mcp")
}

fn strip_leading_comments(mut sql: &str) -> &str {
    loop {
        sql = sql.trim_start();
        if let Some(rest) = sql.strip_prefix("--") {
            sql = rest.split_once('\n').map_or("", |(_, tail)| tail);
        } else if let Some(rest) = sql.strip_prefix("/*") {
            sql = rest.split_once("*/").map_or("", |(_, tail)| tail);
        } else {
            return sql;
        }
    }
}

fn strip_comments_and_strings(sql: &str) -> String {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0usize;

    while i < len {
        if i + 1 < len && bytes[i] == b'-' && bytes[i + 1] == b'-' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            out.push(' ');
            continue;
        }
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = if i + 1 < len { i + 2 } else { len };
            out.push(' ');
            continue;
        }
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
            out.push_str(" '' ");
            continue;
        }
        let ch = sql[i..].chars().next().expect("valid utf-8");
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

#[cfg(all(test, feature = "postgres"))]
mod tests {
    use super::is_format_json_unsupported;

    #[test]
    fn fallback_decision_rejects_timeout_and_non_format_errors() {
        assert!(!is_format_json_unsupported(
            Some("57014"),
            "canceling statement due to statement timeout"
        ));
        assert!(!is_format_json_unsupported(
            Some("57014"),
            "canceling json query due to statement timeout"
        ));
        assert!(!is_format_json_unsupported(
            Some("42P01"),
            "relation \"missing\" does not exist"
        ));
        assert!(!is_format_json_unsupported(None, "connection closed"));

        assert!(is_format_json_unsupported(
            Some("42601"),
            "syntax error at or near \"FORMAT\""
        ));
        assert!(is_format_json_unsupported(
            Some("0A000"),
            "EXPLAIN option FORMAT JSON is not supported"
        ));
        assert!(is_format_json_unsupported(
            None,
            "unsupported EXPLAIN FORMAT JSON option"
        ));
    }
}
