//! Simple `SQLite` adapter for the migration system.

use crate::{
    error::{MigrationError, Result},
    traits_simple::{MigrationConnection, MigrationRecord},
};
use chrono::{DateTime, NaiveDateTime, Utc};
use parsql_core::dialect::validate_identifier;
use rusqlite::Connection;

/// `SQLite` connection wrapper for migrations.
pub struct SqliteMigrationConnection<'a> {
    conn: &'a mut Connection,
}

impl<'a> SqliteMigrationConnection<'a> {
    /// Create a new `SQLite` migration connection.
    pub fn new(conn: &'a mut Connection) -> Self {
        Self { conn }
    }

    /// Access the underlying `rusqlite::Connection`.
    #[must_use]
    pub fn inner(&self) -> &Connection {
        self.conn
    }
}

fn parse_sqlite_timestamp(raw: &str) -> DateTime<Utc> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return dt.with_timezone(&Utc);
    }
    if let Ok(naive) = NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S") {
        return DateTime::<Utc>::from_naive_utc_and_offset(naive, Utc);
    }
    Utc::now()
}

impl MigrationConnection for SqliteMigrationConnection<'_> {
    fn execute(&mut self, sql: &str) -> Result<()> {
        self.conn
            .execute_batch(sql)
            .map_err(|e| MigrationError::database(e.to_string()))?;
        Ok(())
    }

    fn execute_with_result(&mut self, sql: &str) -> Result<u64> {
        let count = self
            .conn
            .execute(sql, [])
            .map_err(|e| MigrationError::database(e.to_string()))?;
        Ok(u64::try_from(count).unwrap_or(u64::MAX))
    }

    #[allow(clippy::unnecessary_literal_bound)]
    fn database_type(&self) -> &str {
        "sqlite"
    }

    fn acquire_lock(&mut self, _lock_id: i64) -> Result<()> {
        self.conn
            .execute_batch("PRAGMA busy_timeout = 10000;")
            .map_err(|e| MigrationError::LockError(e.to_string()))?;
        Ok(())
    }

    fn query_migrations(&mut self, table_name: &str) -> Result<Vec<MigrationRecord>> {
        validate_identifier(table_name)
            .map_err(|e| MigrationError::Custom(e.to_string()))?;

        let table_exists: bool = self
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                [table_name],
                |row| row.get(0),
            )
            .map_err(|e| MigrationError::database(e.to_string()))?;

        if !table_exists {
            return Ok(Vec::new());
        }

        let sql = format!(
            "SELECT version, name, applied_at, checksum, execution_time_ms \
             FROM \"{table_name}\" \
             ORDER BY version"
        );

        let mut stmt = self
            .conn
            .prepare(&sql)
            .map_err(|e| MigrationError::database(e.to_string()))?;

        let migrations = stmt
            .query_map([], |row| {
                let applied_at_str: String = row.get(2)?;
                Ok(MigrationRecord {
                    version: row.get(0)?,
                    name: row.get(1)?,
                    applied_at: parse_sqlite_timestamp(&applied_at_str),
                    checksum: row.get(3)?,
                    execution_time_ms: row.get(4)?,
                })
            })
            .map_err(|e| MigrationError::database(e.to_string()))?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| MigrationError::database(e.to_string()))?;

        Ok(migrations)
    }

    fn begin_transaction(&mut self) -> Result<()> {
        self.execute("BEGIN")
    }

    fn commit_transaction(&mut self) -> Result<()> {
        self.execute("COMMIT")
    }

    fn rollback_transaction(&mut self) -> Result<()> {
        self.execute("ROLLBACK")
    }
}

/// Extension trait for `rusqlite::Connection`.
pub trait SqliteConnectionExt {
    /// Create a migration connection from this `SQLite` connection.
    fn migration_connection(&mut self) -> SqliteMigrationConnection<'_>;
}

impl SqliteConnectionExt for Connection {
    fn migration_connection(&mut self) -> SqliteMigrationConnection<'_> {
        SqliteMigrationConnection::new(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn test_sqlite_connection() {
        let mut conn = Connection::open_in_memory().unwrap();
        let mut migration_conn = conn.migration_connection();

        assert_eq!(migration_conn.database_type(), "sqlite");
        assert!(migration_conn
            .query_migrations("parsql_migrations")
            .unwrap()
            .is_empty());

        migration_conn
            .execute("CREATE TABLE test (id INTEGER PRIMARY KEY)")
            .unwrap();

        let count = migration_conn
            .execute_with_result("INSERT INTO test DEFAULT VALUES")
            .unwrap();
        assert_eq!(count, 1);
    }
}
