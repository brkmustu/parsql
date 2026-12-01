//! SQL dialect abstractions and identifier validation.

use std::fmt::Write as _;

use crate::error::{ParsqlError, Result};

/// Validates a SQL identifier (`table` or `schema.table`) against injection.
///
/// Rejects empty strings, more than two `.`-separated segments, and any segment
/// whose first character is not an ASCII letter or `_` or whose remaining
/// characters are not ASCII alphanumeric or `_`.
pub fn validate_identifier(ident: &str) -> Result<()> {
    if ident.is_empty() {
        return Err(ParsqlError::InvalidIdentifier(ident.to_string()));
    }

    let mut segment_count = 0usize;
    for segment in ident.split('.') {
        segment_count += 1;
        if segment_count > 2 || segment.is_empty() {
            return Err(ParsqlError::InvalidIdentifier(ident.to_string()));
        }

        let mut chars = segment.chars();
        let Some(first) = chars.next() else {
            return Err(ParsqlError::InvalidIdentifier(ident.to_string()));
        };
        if !(first.is_ascii_alphabetic() || first == '_') {
            return Err(ParsqlError::InvalidIdentifier(ident.to_string()));
        }
        if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(ParsqlError::InvalidIdentifier(ident.to_string()));
        }
    }

    Ok(())
}

/// Trait describing dialect-specific SQL syntax rules.
pub trait Dialect: Copy + Send + Sync + 'static {
    /// Human-readable dialect name (e.g. `"postgres"`, `"sqlite"`).
    const NAME: &'static str;

    /// Quote character used around SQL identifiers.
    const QUOTE_CHAR: char;

    /// Appends a 1-based parameter placeholder to `buf`.
    fn write_placeholder(buf: &mut String, index: usize);

    /// Validates and appends a quoted identifier (`"col"` or `"schema"."table"`).
    fn write_quoted_ident(buf: &mut String, ident: &str) -> Result<()> {
        validate_identifier(ident)?;
        for (i, segment) in ident.split('.').enumerate() {
            if i > 0 {
                buf.push('.');
            }
            buf.push(Self::QUOTE_CHAR);
            buf.push_str(segment);
            buf.push(Self::QUOTE_CHAR);
        }
        Ok(())
    }

    /// Returns `true` if the dialect supports `INSERT ... RETURNING`.
    fn supports_returning() -> bool {
        true
    }

    /// Returns `true` if the dialect natively supports `ILIKE`.
    fn supports_ilike() -> bool;

    /// Returns `true` if `OFFSET` without `LIMIT` requires emitting `LIMIT -1` first (e.g. SQLite).
    fn requires_limit_for_offset() -> bool {
        false
    }
}

/// PostgreSQL dialect (`$1`, `$2`, ..., native `ILIKE`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Postgres;

impl Dialect for Postgres {
    const NAME: &'static str = "postgres";
    const QUOTE_CHAR: char = '"';

    fn write_placeholder(buf: &mut String, index: usize) {
        let _ = write!(buf, "${index}");
    }

    fn supports_ilike() -> bool {
        true
    }
}

/// SQLite dialect (`?1`, `?2`, ..., `LOWER(...) LIKE LOWER(...)`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sqlite;

impl Dialect for Sqlite {
    const NAME: &'static str = "sqlite";
    const QUOTE_CHAR: char = '"';

    fn write_placeholder(buf: &mut String, index: usize) {
        let _ = write!(buf, "?{index}");
    }

    fn supports_ilike() -> bool {
        false
    }

    fn requires_limit_for_offset() -> bool {
        true
    }
}
