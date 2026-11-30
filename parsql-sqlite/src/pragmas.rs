//! Safe SQLite `PRAGMA` presets and connection hardening helpers.

use std::fmt::Write as _;

use parsql_core::error::{ParsqlError, ParsqlResult};
use rusqlite::Connection;

use crate::crud_ops::map_sqlite_err;

/// Validated SQLite `PRAGMA` configuration for sync [`Connection`] and async [`crate::AsyncSqlitePool`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SqlitePragmas {
    /// `PRAGMA journal_mode = ...` (`DELETE`, `TRUNCATE`, `PERSIST`, `MEMORY`, `WAL`, `OFF`).
    pub journal_mode: Option<String>,
    /// `PRAGMA synchronous = ...` (`OFF`, `NORMAL`, `FULL`, `EXTRA`).
    pub synchronous: Option<String>,
    /// `PRAGMA foreign_keys = ON | OFF`.
    pub foreign_keys: Option<bool>,
    /// `PRAGMA busy_timeout = <ms>`.
    pub busy_timeout_ms: Option<u32>,
    /// `PRAGMA secure_delete = ON | OFF`.
    pub secure_delete: Option<bool>,
    /// `PRAGMA temp_store = ...` (`DEFAULT`, `FILE`, `MEMORY`).
    pub temp_store: Option<String>,
    /// `PRAGMA cache_size = <pages_or_negative_kib>`.
    pub cache_size: Option<i32>,
}

impl SqlitePragmas {
    /// Creates an empty [`SqlitePragmas`] builder without modifying SQLite defaults.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns a production-hardened preset:
    /// - `busy_timeout = 5000`
    /// - `foreign_keys = ON`
    /// - `journal_mode = WAL`
    /// - `synchronous = NORMAL`
    /// - `secure_delete = ON`
    /// - `temp_store = MEMORY`
    #[must_use]
    pub fn hardened() -> Self {
        Self {
            journal_mode: Some("WAL".to_string()),
            synchronous: Some("NORMAL".to_string()),
            foreign_keys: Some(true),
            busy_timeout_ms: Some(5_000),
            secure_delete: Some(true),
            temp_store: Some("MEMORY".to_string()),
            cache_size: None,
        }
    }

    /// Sets `PRAGMA journal_mode`.
    #[must_use]
    pub fn journal_mode(mut self, mode: impl Into<String>) -> Self {
        self.journal_mode = Some(mode.into());
        self
    }

    /// Sets `PRAGMA synchronous`.
    #[must_use]
    pub fn synchronous(mut self, mode: impl Into<String>) -> Self {
        self.synchronous = Some(mode.into());
        self
    }

    /// Enables or disables `PRAGMA foreign_keys`.
    #[must_use]
    pub fn foreign_keys(mut self, enabled: bool) -> Self {
        self.foreign_keys = Some(enabled);
        self
    }

    /// Sets `PRAGMA busy_timeout` in milliseconds.
    #[must_use]
    pub fn busy_timeout_ms(mut self, ms: u32) -> Self {
        self.busy_timeout_ms = Some(ms);
        self
    }

    /// Enables or disables `PRAGMA secure_delete`.
    #[must_use]
    pub fn secure_delete(mut self, enabled: bool) -> Self {
        self.secure_delete = Some(enabled);
        self
    }

    /// Sets `PRAGMA temp_store`.
    #[must_use]
    pub fn temp_store(mut self, mode: impl Into<String>) -> Self {
        self.temp_store = Some(mode.into());
        self
    }

    /// Sets `PRAGMA cache_size`.
    #[must_use]
    pub fn cache_size(mut self, size: i32) -> Self {
        self.cache_size = Some(size);
        self
    }

    /// Validates all fields against SQLite `PRAGMA` allowlists and renders the SQL batch.
    pub fn to_sql(&self) -> ParsqlResult<String> {
        let mut sql = String::with_capacity(128);

        if let Some(ms) = self.busy_timeout_ms {
            let _ = writeln!(sql, "PRAGMA busy_timeout = {ms};");
        }
        if let Some(fk) = self.foreign_keys {
            let val = if fk { "ON" } else { "OFF" };
            let _ = writeln!(sql, "PRAGMA foreign_keys = {val};");
        }
        if let Some(ref mode) = self.journal_mode {
            let upper = mode.trim().to_ascii_uppercase();
            if !matches!(
                upper.as_str(),
                "DELETE" | "TRUNCATE" | "PERSIST" | "MEMORY" | "WAL" | "OFF"
            ) {
                return Err(ParsqlError::InvalidQuery(format!(
                    "invalid SQLite journal_mode '{mode}'"
                )));
            }
            let _ = writeln!(sql, "PRAGMA journal_mode = {upper};");
        }
        if let Some(ref sync) = self.synchronous {
            let upper = sync.trim().to_ascii_uppercase();
            if !matches!(upper.as_str(), "OFF" | "NORMAL" | "FULL" | "EXTRA") {
                return Err(ParsqlError::InvalidQuery(format!(
                    "invalid SQLite synchronous mode '{sync}'"
                )));
            }
            let _ = writeln!(sql, "PRAGMA synchronous = {upper};");
        }
        if let Some(sec) = self.secure_delete {
            let val = if sec { "ON" } else { "OFF" };
            let _ = writeln!(sql, "PRAGMA secure_delete = {val};");
        }
        if let Some(ref store) = self.temp_store {
            let upper = store.trim().to_ascii_uppercase();
            if !matches!(upper.as_str(), "DEFAULT" | "FILE" | "MEMORY") {
                return Err(ParsqlError::InvalidQuery(format!(
                    "invalid SQLite temp_store mode '{store}'"
                )));
            }
            let _ = writeln!(sql, "PRAGMA temp_store = {upper};");
        }
        if let Some(cache) = self.cache_size {
            let _ = writeln!(sql, "PRAGMA cache_size = {cache};");
        }

        Ok(sql)
    }

    /// Applies these validated `PRAGMA` settings to `conn`.
    pub fn apply(&self, conn: &Connection) -> ParsqlResult<()> {
        let sql = self.to_sql()?;
        if sql.is_empty() {
            return Ok(());
        }
        conn.execute_batch(&sql).map_err(map_sqlite_err)
    }
}
