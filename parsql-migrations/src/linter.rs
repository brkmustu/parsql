//! Custom lightweight DDL safety linter for SQL migrations.
//!
//! Scans SQL statements without pulling in a full AST parser, skipping string
//! literals and comments so commentary never triggers false positives.

use serde::{Deserialize, Serialize};

use crate::loader::SqlFileMigration;

/// Severity level of a DDL lint finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum LintSeverity {
    /// Informational suggestion (e.g. missing rollback script).
    Info,
    /// Potentially risky or backward-incompatible change.
    Warning,
    /// High-risk or lock-unsafe operation that should be blocked in strict mode.
    Error,
}

impl LintSeverity {
    /// Uppercase badge string for CLI/TUI display.
    #[must_use]
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warning => "WARN",
            Self::Error => "ERROR",
        }
    }
}

/// Target SQL dialect for dialect-specific rules (such as `CONCURRENTLY` or `ScramDB` rules).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LintDialect {
    /// `PostgreSQL` ruleset (enforces `CREATE INDEX CONCURRENTLY`).
    Postgres,
    /// `ScramDB` ruleset (checks row-level lock clauses, parameterized advisory locks, `JSONB`).
    ScramDb,
    /// `SQLite` ruleset.
    Sqlite,
    /// Generic ruleset when target database is unknown.
    Generic,
}

/// A single DDL lint finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LintIssue {
    /// Stable rule identifier (`DDL001`..`DDL009`).
    pub rule_id: String,
    /// Severity level.
    pub severity: LintSeverity,
    /// 1-based line number where the statement begins.
    pub line: usize,
    /// Human-readable description of the risk.
    pub message: String,
    /// Optional remediation guidance.
    pub suggestion: Option<String>,
    /// Short single-line preview of the offending SQL statement.
    pub statement_preview: String,
}

/// Aggregated lint report across one or more SQL migrations.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LintReport {
    /// All detected issues in order of appearance.
    pub issues: Vec<LintIssue>,
    /// Count of `Error` issues.
    pub error_count: usize,
    /// Count of `Warning` issues.
    pub warning_count: usize,
    /// Count of `Info` issues.
    pub info_count: usize,
}

impl LintReport {
    /// Creates an empty [`LintReport`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds an issue and updates severity counters.
    pub fn push(&mut self, issue: LintIssue) {
        match issue.severity {
            LintSeverity::Error => self.error_count += 1,
            LintSeverity::Warning => self.warning_count += 1,
            LintSeverity::Info => self.info_count += 1,
        }
        self.issues.push(issue);
    }

    /// Merges another [`LintReport`] into `self`.
    pub fn extend(&mut self, other: Self) {
        for issue in other.issues {
            self.push(issue);
        }
    }

    /// Returns `true` if any [`LintSeverity::Error`] issues were found.
    #[must_use]
    pub const fn has_errors(&self) -> bool {
        self.error_count > 0
    }
}

struct SqlStatement {
    start_line: usize,
    /// Whitespace-normalized text with string literals and comments stripped.
    cleaned: String,
    preview: String,
}

fn consume_quoted(sql: &str, mut i: usize, quote: u8, line: &mut usize) -> usize {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    i += 1;
    while i < len {
        if bytes[i] == b'\n' {
            *line += 1;
        }
        if bytes[i] == quote {
            i += 1;
            if i < len && bytes[i] == quote {
                i += 1;
            } else {
                break;
            }
        } else {
            let c = sql[i..].chars().next().expect("valid utf-8");
            i += c.len_utf8();
        }
    }
    i
}

fn skip_comment(bytes: &[u8], i: usize, line: &mut usize) -> Option<usize> {
    let len = bytes.len();
    if i + 1 >= len {
        return None;
    }
    if bytes[i] == b'-' && bytes[i + 1] == b'-' {
        let mut pos = i + 2;
        while pos < len && bytes[pos] != b'\n' {
            pos += 1;
        }
        return Some(pos);
    }
    if bytes[i] == b'/' && bytes[i + 1] == b'*' {
        let mut pos = i + 2;
        while pos + 1 < len && !(bytes[pos] == b'*' && bytes[pos + 1] == b'/') {
            if bytes[pos] == b'\n' {
                *line += 1;
            }
            pos += 1;
        }
        return Some(if pos + 1 < len { pos + 2 } else { len });
    }
    None
}

/// Splits raw SQL into statements while stripping string literals and comments.
fn split_sql_statements(sql: &str) -> Vec<SqlStatement> {
    let mut statements = Vec::new();
    let bytes = sql.as_bytes();
    let len = bytes.len();

    let mut i = 0usize;
    let mut line = 1usize;
    let mut stmt_start_line: Option<usize> = None;
    let mut cleaned = String::new();
    let mut preview = String::new();

    while i < len {
        if let Some(next_i) = skip_comment(bytes, i, &mut line) {
            i = next_i;
            if !cleaned.ends_with(' ') && !cleaned.is_empty() {
                cleaned.push(' ');
            }
            continue;
        }

        let ch = sql[i..].chars().next().expect("valid utf-8");
        let ch_len = ch.len_utf8();

        // Single-quoted string literal '...'
        if ch == '\'' {
            if stmt_start_line.is_none() {
                stmt_start_line = Some(line);
            }
            i = consume_quoted(sql, i, b'\'', &mut line);
            cleaned.push_str(" '' ");
            if preview.len() < 80 {
                preview.push_str("'...'");
            }
            continue;
        }

        // Double-quoted identifier "..."
        if ch == '"' {
            if stmt_start_line.is_none() {
                stmt_start_line = Some(line);
            }
            let start = i;
            i = consume_quoted(sql, i, b'"', &mut line);
            let ident = &sql[start..i];
            cleaned.push_str(ident);
            if preview.len() < 80 {
                preview.push_str(ident);
            }
            continue;
        }

        if ch == ';' {
            if let Some(start) = stmt_start_line.take() {
                let trimmed = cleaned.trim().to_string();
                if !trimmed.is_empty() {
                    statements.push(SqlStatement {
                        start_line: start,
                        cleaned: trimmed,
                        preview: make_preview(&preview),
                    });
                }
            }
            cleaned.clear();
            preview.clear();
            i += ch_len;
            continue;
        }

        if ch == '\n' {
            line += 1;
        }

        if ch.is_whitespace() {
            if !cleaned.is_empty() && !cleaned.ends_with(' ') {
                cleaned.push(' ');
            }
            if !preview.is_empty() && !preview.ends_with(' ') && preview.len() < 80 {
                preview.push(' ');
            }
        } else {
            if stmt_start_line.is_none() {
                stmt_start_line = Some(line);
            }
            cleaned.push(ch);
            if preview.len() < 80 {
                preview.push(ch);
            }
        }

        i += ch_len;
    }

    if let Some(start) = stmt_start_line {
        let trimmed = cleaned.trim().to_string();
        if !trimmed.is_empty() {
            statements.push(SqlStatement {
                start_line: start,
                cleaned: trimmed,
                preview: make_preview(&preview),
            });
        }
    }

    statements
}

fn make_preview(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() > 72 {
        let short: String = trimmed.chars().take(69).collect();
        format!("{short}...")
    } else {
        trimmed.to_string()
    }
}

fn tokenize_words(cleaned: &str) -> Vec<String> {
    cleaned
        .split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ',' | '='))
        .filter(|tok| !tok.is_empty())
        .map(str::to_ascii_uppercase)
        .collect()
}

fn contains_subsequence(words: &[String], needle: &[&str]) -> bool {
    if needle.is_empty() || words.len() < needle.len() {
        return false;
    }
    words
        .windows(needle.len())
        .any(|win| win.iter().zip(needle).all(|(a, b)| a == b))
}

/// Lints raw SQL text according to the specified [`LintDialect`].
#[must_use]
pub fn lint_sql(sql: &str, dialect: LintDialect) -> LintReport {
    let mut report = LintReport::new();
    let has_no_tx_directive = sql
        .to_ascii_lowercase()
        .contains("-- parsql:no-transaction");

    for stmt in split_sql_statements(sql) {
        let words = tokenize_words(&stmt.cleaned);
        if !words.is_empty() {
            lint_statement(&stmt, &words, dialect, has_no_tx_directive, &mut report);
        }
    }

    report
}

fn lint_statement(
    stmt: &SqlStatement,
    words: &[String],
    dialect: LintDialect,
    has_no_tx_directive: bool,
    report: &mut LintReport,
) {
    let first_word = words.first().map(String::as_str);
    let second_word = words.get(1).map(String::as_str);

    // DDL001: DROP TABLE / DROP DATABASE / DROP SCHEMA
    if first_word == Some("DROP") && matches!(second_word, Some("TABLE" | "DATABASE" | "SCHEMA")) {
        let has_if_exists = contains_subsequence(words, &["IF", "EXISTS"]);
        let has_cascade = words.iter().any(|w| w == "CASCADE");
        let severity = if has_cascade || !has_if_exists {
            LintSeverity::Error
        } else {
            LintSeverity::Warning
        };
        report.push(LintIssue {
            rule_id: "DDL001".to_string(),
            severity,
            line: stmt.start_line,
            message: format!(
                "Destructive DROP {} statement detected{}",
                words[1],
                if has_cascade { " with CASCADE" } else { "" }
            ),
            suggestion: Some(
                "Verify backups and prefer IF EXISTS without CASCADE in production migrations."
                    .to_string(),
            ),
            statement_preview: stmt.preview.clone(),
        });
    }

    // DDL002: TRUNCATE
    if first_word == Some("TRUNCATE") {
        report.push(LintIssue {
            rule_id: "DDL002".to_string(),
            severity: LintSeverity::Error,
            line: stmt.start_line,
            message: "TRUNCATE removes all rows and acquires an ACCESS EXCLUSIVE lock".to_string(),
            suggestion: Some(
                "Avoid TRUNCATE inside schema migrations unless explicitly intended.".to_string(),
            ),
            statement_preview: stmt.preview.clone(),
        });
    }

    // DDL003: ALTER TABLE ... DROP COLUMN
    if first_word == Some("ALTER")
        && second_word == Some("TABLE")
        && contains_subsequence(words, &["DROP", "COLUMN"])
    {
        report.push(LintIssue {
            rule_id: "DDL003".to_string(),
            severity: LintSeverity::Warning,
            line: stmt.start_line,
            message: "ALTER TABLE ... DROP COLUMN permanently deletes column data".to_string(),
            suggestion: Some(
                "Deploy application code ignoring the column first, then drop in a later release."
                    .to_string(),
            ),
            statement_preview: stmt.preview.clone(),
        });
    }

    // DDL004 & DDL009: CREATE [UNIQUE] INDEX
    if first_word == Some("CREATE")
        && (second_word == Some("INDEX")
            || (second_word == Some("UNIQUE")
                && words.get(2).map(String::as_str) == Some("INDEX")))
    {
        let is_concurrent = words.iter().any(|w| w == "CONCURRENTLY");
        if dialect == LintDialect::Postgres && !is_concurrent {
            report.push(LintIssue {
                rule_id: "DDL004".to_string(),
                severity: LintSeverity::Error,
                line: stmt.start_line,
                message: "CREATE INDEX without CONCURRENTLY locks table writes in PostgreSQL"
                    .to_string(),
                suggestion: Some(
                    "Use CREATE INDEX CONCURRENTLY and add '-- parsql:no-transaction' at the top of the file."
                        .to_string(),
                ),
                statement_preview: stmt.preview.clone(),
            });
        }
        if is_concurrent && !has_no_tx_directive {
            report.push(LintIssue {
                rule_id: "DDL009".to_string(),
                severity: LintSeverity::Warning,
                line: stmt.start_line,
                message: "CREATE INDEX CONCURRENTLY cannot execute inside a transaction block"
                    .to_string(),
                suggestion: Some(
                    "Add '-- parsql:no-transaction' to disable wrapping this migration in BEGIN/COMMIT."
                        .to_string(),
                ),
                statement_preview: stmt.preview.clone(),
            });
        }
    }

    lint_data_and_alter_rules(stmt, words, first_word, second_word, report);
    if dialect == LintDialect::ScramDb {
        lint_scramdb_rules(stmt, words, report);
    }
}

fn lint_scramdb_rules(stmt: &SqlStatement, words: &[String], report: &mut LintReport) {
    if contains_subsequence(words, &["FOR", "UPDATE", "SKIP", "LOCKED"])
        || contains_subsequence(words, &["FOR", "SHARE"])
        || contains_subsequence(words, &["FOR", "NO", "KEY", "UPDATE"])
        || contains_subsequence(words, &["FOR", "KEY", "SHARE"])
    {
        report.push(LintIssue {
            rule_id: "SCRAM001".to_string(),
            severity: LintSeverity::Error,
            line: stmt.start_line,
            message: "ScramDB does not support row-level locking clauses such as FOR UPDATE SKIP LOCKED".to_string(),
            suggestion: Some(
                "Use atomic UPDATE ... WHERE ... RETURNING (CAS lease) instead of SELECT ... FOR UPDATE.".to_string(),
            ),
            statement_preview: stmt.preview.clone(),
        });
    }

    if contains_subsequence(words, &["PG_ADVISORY_LOCK", "$1"])
        || contains_subsequence(words, &["PG_ADVISORY_UNLOCK", "$1"])
    {
        report.push(LintIssue {
            rule_id: "SCRAM002".to_string(),
            severity: LintSeverity::Warning,
            line: stmt.start_line,
            message: "ScramDB accepts bare integer literals in pg_advisory_lock(...) rather than $1 bind parameters".to_string(),
            suggestion: Some(
                "Replace parameterized advisory locks with bare integer literals (e.g. SELECT pg_advisory_lock(12345)).".to_string(),
            ),
            statement_preview: stmt.preview.clone(),
        });
    }

    if words.iter().any(|w| w == "JSONB") {
        report.push(LintIssue {
            rule_id: "SCRAM003".to_string(),
            severity: LintSeverity::Warning,
            line: stmt.start_line,
            message: "JSONB column type detected under ScramDB dialect".to_string(),
            suggestion: Some(
                "Verify ScramDB JSONB support or prefer TEXT/JSON for portable ScramDB + SQLite schemas.".to_string(),
            ),
            statement_preview: stmt.preview.clone(),
        });
    }
}

fn lint_data_and_alter_rules(
    stmt: &SqlStatement,
    words: &[String],
    first_word: Option<&str>,
    second_word: Option<&str>,
    report: &mut LintReport,
) {
    // DDL005: ALTER TABLE ... ADD COLUMN ... NOT NULL without DEFAULT
    if first_word == Some("ALTER")
        && second_word == Some("TABLE")
        && contains_subsequence(words, &["ADD", "COLUMN"])
        && contains_subsequence(words, &["NOT", "NULL"])
        && !words.iter().any(|w| w == "DEFAULT")
    {
        report.push(LintIssue {
            rule_id: "DDL005".to_string(),
            severity: LintSeverity::Warning,
            line: stmt.start_line,
            message: "Adding a NOT NULL column without DEFAULT fails on non-empty tables"
                .to_string(),
            suggestion: Some(
                "Provide a DEFAULT value or add the column nullable, backfill, and set NOT NULL."
                    .to_string(),
            ),
            statement_preview: stmt.preview.clone(),
        });
    }

    // DDL006: UPDATE / DELETE without WHERE
    if matches!(first_word, Some("UPDATE" | "DELETE")) && !words.iter().any(|w| w == "WHERE") {
        report.push(LintIssue {
            rule_id: "DDL006".to_string(),
            severity: LintSeverity::Warning,
            line: stmt.start_line,
            message: format!("{} statement without WHERE clause affects all rows", words[0]),
            suggestion: Some(
                "Add an explicit WHERE predicate if only a subset of rows should be modified."
                    .to_string(),
            ),
            statement_preview: stmt.preview.clone(),
        });
    }

    // DDL007: ALTER TABLE ... RENAME
    if first_word == Some("ALTER")
        && second_word == Some("TABLE")
        && words.iter().any(|w| w == "RENAME")
    {
        report.push(LintIssue {
            rule_id: "DDL007".to_string(),
            severity: LintSeverity::Warning,
            line: stmt.start_line,
            message: "Renaming a table or column can break running application instances"
                .to_string(),
            suggestion: Some(
                "Prefer expand-and-contract migrations over in-place RENAME in zero-downtime deploys."
                    .to_string(),
            ),
            statement_preview: stmt.preview.clone(),
        });
    }
}

/// Lints a [`SqlFileMigration`], including `DDL008` when no rollback (`down`) script is present.
#[must_use]
pub fn lint_migration(migration: &SqlFileMigration, dialect: LintDialect) -> LintReport {
    let mut report = lint_sql(&migration.up_sql, dialect);
    if migration.down_sql.is_none() {
        report.push(LintIssue {
            rule_id: "DDL008".to_string(),
            severity: LintSeverity::Info,
            line: 1,
            message: format!(
                "Migration {} ({}) has no down rollback SQL",
                migration.version, migration.name
            ),
            suggestion: Some(
                "Add a corresponding .down.sql file (or '-- +parsql Down' section) for safe rollbacks."
                    .to_string(),
            ),
            statement_preview: format!("{}_{}", migration.version, migration.name),
        });
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::MigrationFormat;
    use std::path::PathBuf;

    #[test]
    fn test_lint_rules_and_false_positive_resistance() {
        let safe_sql = "
            -- DROP TABLE users; TRUNCATE users;
            /* DELETE FROM users; */
            CREATE TABLE users (
                id BIGINT PRIMARY KEY,
                note TEXT DEFAULT 'DROP TABLE TRUNCATE'
            );
        ";
        let clean = lint_sql(safe_sql, LintDialect::Postgres);
        assert!(clean.issues.is_empty(), "expected no issues, got {:?}", clean.issues);

        let risky_sql = "
            DROP TABLE old_users;
            TRUNCATE audit_logs;
            ALTER TABLE users DROP COLUMN legacy;
            CREATE INDEX idx_users_email ON users(email);
            ALTER TABLE users ADD COLUMN role TEXT NOT NULL;
            DELETE FROM sessions;
            ALTER TABLE users RENAME COLUMN name TO full_name;
        ";
        let report = lint_sql(risky_sql, LintDialect::Postgres);
        let ids: Vec<&str> = report.issues.iter().map(|i| i.rule_id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "DDL001", "DDL002", "DDL003", "DDL004", "DDL005", "DDL006", "DDL007"
            ]
        );
        assert!(report.has_errors());
        assert_eq!(report.error_count, 3);
        assert_eq!(report.warning_count, 4);
    }

    #[test]
    fn test_concurrent_index_and_sqlite_dialect() {
        let sql = "CREATE INDEX idx_u_email ON users(email);";
        assert_eq!(lint_sql(sql, LintDialect::Sqlite).error_count, 0);
        assert_eq!(lint_sql(sql, LintDialect::Postgres).error_count, 1);

        let concurrent_without_directive = "CREATE INDEX CONCURRENTLY idx_u_email ON users(email);";
        let rep = lint_sql(concurrent_without_directive, LintDialect::Postgres);
        assert_eq!(rep.error_count, 0);
        assert_eq!(rep.warning_count, 1);
        assert_eq!(rep.issues[0].rule_id, "DDL009");

        let concurrent_with_directive =
            "-- parsql:no-transaction\nCREATE INDEX CONCURRENTLY idx_u_email ON users(email);";
        let rep_ok = lint_sql(concurrent_with_directive, LintDialect::Postgres);
        assert!(rep_ok.issues.is_empty(), "expected no issues, got {:?}", rep_ok.issues);
    }

    #[test]
    fn test_lint_migration_missing_down_sql() {
        let mig = SqlFileMigration {
            version: 1,
            name: "init".to_string(),
            format: MigrationFormat::Sqlx,
            up_sql: "CREATE TABLE items (id INT PRIMARY KEY);".to_string(),
            down_sql: None,
            up_path: PathBuf::from("1_init.sql"),
            down_path: None,
        };
        let rep = lint_migration(&mig, LintDialect::Sqlite);
        assert_eq!(rep.info_count, 1);
        assert_eq!(rep.issues[0].rule_id, "DDL008");
    }

    #[test]
    fn test_scramdb_lint_dialect_rules() {
        let sql = "
            CREATE INDEX idx_jobs_state ON media_jobs(state);
            SELECT id FROM media_jobs WHERE state = 'pending' FOR UPDATE SKIP LOCKED;
            SELECT pg_advisory_lock($1);
            CREATE TABLE events (id BIGINT PRIMARY KEY, payload JSONB NOT NULL);
        ";
        let rep = lint_sql(sql, LintDialect::ScramDb);
        let ids: Vec<&str> = rep.issues.iter().map(|i| i.rule_id.as_str()).collect();
        assert!(!ids.contains(&"DDL004"));
        assert!(ids.contains(&"SCRAM001"));
        assert!(ids.contains(&"SCRAM002"));
        assert!(ids.contains(&"SCRAM003"));
        assert_eq!(rep.error_count, 1);
        assert_eq!(rep.warning_count, 2);
    }
}
