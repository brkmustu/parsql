//! Custom lightweight DDL safety linter for SQL migrations.
//!
//! Scans SQL statements without pulling in a full AST parser, skipping string
//! literals and comments so commentary never triggers false positives.

use parsql_core::sql_lex::{
    consume_dollar_quoted, consume_double_quoted, consume_single_quoted, parse_dollar_quote_tag,
    skip_comment,
};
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
    ignored_rules: Vec<String>,
}

fn is_rule_id_token(tok: &str) -> bool {
    let bytes = tok.as_bytes();
    let letter_count = bytes.iter().take_while(|b| b.is_ascii_alphabetic()).count();
    let digit_count = bytes[letter_count..]
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    letter_count > 0 && digit_count > 0 && letter_count + digit_count == bytes.len()
}

fn parse_ignore_directives(comment_text: &str) -> Vec<String> {
    let lower = comment_text.to_ascii_lowercase();
    let Some(idx) = lower.find("parsql:ignore") else {
        return Vec::new();
    };
    let rest = &comment_text[idx + "parsql:ignore".len()..];
    let mut rules = Vec::new();
    for tok in rest.split(|c: char| c.is_whitespace() || c == ',') {
        let trimmed = tok.trim();
        if trimmed.is_empty() {
            continue;
        }
        let upper = trimmed.to_ascii_uppercase();
        if is_rule_id_token(&upper) {
            if !rules.contains(&upper) {
                rules.push(upper);
            }
        } else {
            break;
        }
    }
    rules
}

#[derive(Default)]
struct StmtScanState {
    start_line: Option<usize>,
    cleaned: String,
    preview: String,
    current_ignores: Vec<String>,
    pending_ignores: Vec<String>,
    pending_ignores_line: Option<usize>,
    last_stmt_on_line: Option<(usize, usize)>,
}

impl StmtScanState {
    fn ensure_started(&mut self, line: usize) {
        if self.start_line.is_none() {
            self.start_line = Some(line);
            if self.pending_ignores_line.is_some_and(|prev| line <= prev + 1) {
                self.current_ignores.append(&mut self.pending_ignores);
            } else {
                self.pending_ignores.clear();
            }
            self.pending_ignores_line = None;
        }
    }

    fn handle_comment(
        &mut self,
        comment_start_line: usize,
        end_line: usize,
        comment_text: &str,
        statements: &mut [SqlStatement],
    ) {
        let directives = parse_ignore_directives(comment_text);
        if self.start_line.is_some() {
            self.current_ignores.extend(directives);
        } else if let Some((stmt_idx, stmt_end_line)) = self.last_stmt_on_line
            && stmt_end_line == comment_start_line
        {
            statements[stmt_idx].ignored_rules.extend(directives);
        } else {
            if self
                .pending_ignores_line
                .is_some_and(|prev| comment_start_line > prev + 1)
            {
                self.pending_ignores.clear();
            }
            if !directives.is_empty() {
                self.pending_ignores.extend(directives);
                self.pending_ignores_line = Some(end_line);
            } else if !self.pending_ignores.is_empty() {
                self.pending_ignores_line = Some(end_line);
            }
        }
        if !self.cleaned.ends_with(' ') && !self.cleaned.is_empty() {
            self.cleaned.push(' ');
        }
    }

    fn finish_statement(&mut self, line: usize, statements: &mut Vec<SqlStatement>) {
        if let Some(start) = self.start_line.take() {
            let trimmed = self.cleaned.trim().to_string();
            if trimmed.is_empty() {
                self.current_ignores.clear();
            } else {
                statements.push(SqlStatement {
                    start_line: start,
                    cleaned: trimmed,
                    preview: make_preview(&self.preview),
                    ignored_rules: std::mem::take(&mut self.current_ignores),
                });
                self.last_stmt_on_line = Some((statements.len() - 1, line));
            }
        } else {
            self.current_ignores.clear();
        }
        self.pending_ignores.clear();
        self.pending_ignores_line = None;
        self.cleaned.clear();
        self.preview.clear();
    }
}

/// Splits raw SQL into statements while stripping string literals, dollar-quoted bodies,
/// and comments, and attaching inline `-- parsql:ignore ...` rule suppressions.
fn split_sql_statements(sql: &str) -> Vec<SqlStatement> {
    let mut statements: Vec<SqlStatement> = Vec::new();
    let mut state = StmtScanState::default();
    let len = sql.len();
    let mut i = 0usize;
    let mut line = 1usize;

    while i < len {
        if let Some(comment) = skip_comment(sql, i, &mut line) {
            state.handle_comment(comment.start_line, line, comment.body, &mut statements);
            i = comment.next_pos;
            continue;
        }

        let ch = sql[i..].chars().next().expect("valid utf-8");
        let ch_len = ch.len_utf8();

        if ch == '$'
            && let Some(tag) = parse_dollar_quote_tag(sql, i)
        {
            state.ensure_started(line);
            i = consume_dollar_quoted(sql, i, tag, &mut line);
            state.cleaned.push_str(" $$ ");
            if state.preview.len() < 80 {
                state.preview.push_str("$$...$$");
            }
            continue;
        }

        if ch == '\'' {
            state.ensure_started(line);
            i = consume_single_quoted(sql, i, &mut line);
            state.cleaned.push_str(" '' ");
            if state.preview.len() < 80 {
                state.preview.push_str("'...'");
            }
            continue;
        }

        if ch == '"' {
            state.ensure_started(line);
            let start = i;
            i = consume_double_quoted(sql, i, &mut line);
            let ident = &sql[start..i];
            state.cleaned.push_str(ident);
            if state.preview.len() < 80 {
                state.preview.push_str(ident);
            }
            continue;
        }

        if ch == ';' {
            state.finish_statement(line, &mut statements);
            i += ch_len;
            continue;
        }

        if ch == '\n' {
            line += 1;
            if state.start_line.is_none()
                && state
                    .pending_ignores_line
                    .is_some_and(|prev| line > prev + 1)
            {
                state.pending_ignores.clear();
                state.pending_ignores_line = None;
            }
        }

        if ch.is_whitespace() {
            if !state.cleaned.is_empty() && !state.cleaned.ends_with(' ') {
                state.cleaned.push(' ');
            }
            if !state.preview.is_empty() && !state.preview.ends_with(' ') && state.preview.len() < 80
            {
                state.preview.push(' ');
            }
        } else {
            state.ensure_started(line);
            state.cleaned.push(ch);
            if state.preview.len() < 80 {
                state.preview.push(ch);
            }
        }

        i += ch_len;
    }

    state.finish_statement(line, &mut statements);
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
            let mut stmt_report = LintReport::new();
            lint_statement(&stmt, &words, dialect, has_no_tx_directive, &mut stmt_report);
            for issue in stmt_report.issues {
                if !stmt.ignored_rules.iter().any(|r| r == &issue.rule_id) {
                    report.push(issue);
                }
            }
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

    // DDL003: ALTER TABLE ... DROP [COLUMN] <col>
    if is_alter_table_drop_column(words) {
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

fn is_alter_table_drop_column(words: &[String]) -> bool {
    if words.first().map(String::as_str) != Some("ALTER")
        || words.get(1).map(String::as_str) != Some("TABLE")
    {
        return false;
    }
    if contains_subsequence(words, &["DROP", "COLUMN"]) {
        return true;
    }
    for idx in 3..words.len() {
        if words[idx] == "DROP" {
            if words[2..idx]
                .iter()
                .any(|w| matches!(w.as_str(), "ALTER" | "MODIFY"))
            {
                continue;
            }
            let mut target_idx = idx + 1;
            if words.get(target_idx).map(String::as_str) == Some("IF")
                && words.get(target_idx + 1).map(String::as_str) == Some("EXISTS")
            {
                target_idx += 2;
            }
            if let Some(next) = words.get(target_idx).map(String::as_str)
                && !matches!(
                    next,
                    "CONSTRAINT"
                        | "PRIMARY"
                        | "FOREIGN"
                        | "INDEX"
                        | "KEY"
                        | "CHECK"
                        | "PARTITION"
                        | "NOT"
                        | "DEFAULT"
                        | "EXPRESSION"
                        | "IDENTITY"
                )
            {
                return true;
            }
        }
    }
    false
}

fn is_alter_table_add_not_null_without_default(words: &[String]) -> bool {
    if words.first().map(String::as_str) != Some("ALTER")
        || words.get(1).map(String::as_str) != Some("TABLE")
    {
        return false;
    }
    if words.iter().any(|w| w == "DEFAULT") {
        return false;
    }
    let has_add_column = contains_subsequence(words, &["ADD", "COLUMN"])
        || (3..words.len()).any(|idx| {
            words[idx] == "ADD"
                && words.get(idx + 1).map(String::as_str).is_some_and(|next| {
                    !matches!(
                        next,
                        "CONSTRAINT"
                            | "PRIMARY"
                            | "UNIQUE"
                            | "FOREIGN"
                            | "CHECK"
                            | "INDEX"
                            | "KEY"
                            | "PARTITION"
                    )
                })
        });
    if !has_add_column {
        return false;
    }
    words.windows(2).enumerate().any(|(idx, win)| {
        win[0] == "NOT"
            && win[1] == "NULL"
            && idx
                .checked_sub(1)
                .and_then(|p| words.get(p))
                .map(String::as_str)
                != Some("IS")
    })
}

fn lint_data_and_alter_rules(
    stmt: &SqlStatement,
    words: &[String],
    first_word: Option<&str>,
    second_word: Option<&str>,
    report: &mut LintReport,
) {
    // DDL005: ALTER TABLE ... ADD [COLUMN] ... NOT NULL without DEFAULT
    if is_alter_table_add_not_null_without_default(words) {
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

    #[test]
    fn test_dollar_quoted_functions_do_not_split_or_trigger_false_positives() {
        let sql = "\
CREATE OR REPLACE FUNCTION cleanup_temp() RETURNS void AS $$
BEGIN
    DELETE FROM temp_sessions;
    DROP TABLE IF EXISTS temp_scratch;
    TRUNCATE temp_cache;
END;
$$ LANGUAGE plpgsql;

CREATE OR REPLACE FUNCTION tagged_fn() RETURNS void AS $fn$
BEGIN
    UPDATE counters SET hits = 0;
    CREATE INDEX idx_ignored ON counters(hits);
END;
$fn$ LANGUAGE plpgsql;

DROP TABLE actual_target;
";
        let stmts = split_sql_statements(sql);
        assert_eq!(stmts.len(), 3, "expected 3 statements, got {}", stmts.len());
        assert_eq!(stmts[2].start_line, 16);

        let rep = lint_sql(sql, LintDialect::Postgres);
        assert_eq!(rep.issues.len(), 1, "expected only 1 issue, got {:?}", rep.issues);
        assert_eq!(rep.issues[0].rule_id, "DDL001");
        assert_eq!(rep.issues[0].line, 16);
    }

    #[test]
    fn test_alter_table_without_column_keyword_ddl003_and_ddl005() {
        let risky = "
            ALTER TABLE users DROP legacy_col;
            ALTER TABLE users DROP IF EXISTS older_col;
            ALTER TABLE users ADD required_col TEXT NOT NULL;
        ";
        let rep = lint_sql(risky, LintDialect::Postgres);
        let ids: Vec<&str> = rep.issues.iter().map(|i| i.rule_id.as_str()).collect();
        assert_eq!(ids, vec!["DDL003", "DDL003", "DDL005"]);

        let safe = "
            ALTER TABLE users DROP CONSTRAINT fk_org;
            ALTER TABLE users ALTER COLUMN bio DROP NOT NULL;
            ALTER TABLE users ALTER bio DROP DEFAULT;
            ALTER TABLE users ADD CONSTRAINT chk_email CHECK (email IS NOT NULL);
            ALTER TABLE users ADD status TEXT NOT NULL DEFAULT 'active';
        ";
        let rep_safe = lint_sql(safe, LintDialect::Postgres);
        assert!(
            rep_safe.issues.is_empty(),
            "expected no issues, got {:?}",
            rep_safe.issues
        );
    }

    #[test]
    fn test_inline_parsql_ignore_suppression() {
        let sql = "\
-- parsql:ignore DDL001
DROP TABLE temp_a;
DROP TABLE temp_b; -- parsql:ignore DDL001
-- parsql:ignore DDL001, DDL004
CREATE INDEX idx_users_email ON users(email);
ALTER TABLE users -- parsql:ignore DDL003
    DROP legacy;
-- parsql:ignore DDL001

DROP TABLE not_ignored_after_blank;
DROP TABLE also_not_ignored;
";
        let rep = lint_sql(sql, LintDialect::Postgres);
        assert_eq!(
            rep.issues.len(),
            2,
            "expected 2 unignored issues, got {:?}",
            rep.issues
        );
        assert_eq!(rep.issues[0].rule_id, "DDL001");
        assert_eq!(rep.issues[0].line, 10);
        assert_eq!(rep.issues[1].rule_id, "DDL001");
        assert_eq!(rep.issues[1].line, 11);
    }
}
