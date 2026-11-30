//! Simple `PostgreSQL` adapter for the migration system.

use crate::{
    error::{MigrationError, Result},
    traits_simple::{MigrationConnection, MigrationRecord},
};
use parsql_core::dialect::validate_identifier;
use postgres::Client;

/// `PostgreSQL` connection wrapper for migrations.
pub struct PostgresMigrationConnection<'a> {
    client: &'a mut Client,
}

impl<'a> PostgresMigrationConnection<'a> {
    /// Create a new `PostgreSQL` migration connection.
    pub fn new(client: &'a mut Client) -> Self {
        Self { client }
    }
}

impl MigrationConnection for PostgresMigrationConnection<'_> {
    fn execute(&mut self, sql: &str) -> Result<()> {
        self.client
            .batch_execute(sql)
            .map_err(|e| MigrationError::database(e.to_string()))?;
        Ok(())
    }

    fn execute_with_result(&mut self, sql: &str) -> Result<u64> {
        let count = self
            .client
            .execute(sql, &[])
            .map_err(|e| MigrationError::database(e.to_string()))?;
        Ok(count)
    }

    #[allow(clippy::unnecessary_literal_bound)]
    fn database_type(&self) -> &str {
        "postgresql"
    }

    fn acquire_lock(&mut self, lock_id: i64) -> Result<()> {
        let sql = crate::runner_simple::format_advisory_lock_sql(lock_id);
        match self.client.query_one(&sql, &[]) {
            Ok(_) => Ok(()),
            Err(e) if is_pg_advisory_unsupported(&e) => Ok(()),
            Err(e) => Err(MigrationError::LockError(e.to_string())),
        }
    }

    fn release_lock(&mut self, lock_id: i64) -> Result<()> {
        let sql = crate::runner_simple::format_advisory_unlock_sql(lock_id);
        match self.client.query_one(&sql, &[]) {
            Ok(_) => Ok(()),
            Err(e) if is_pg_advisory_unsupported(&e) => Ok(()),
            Err(e) => Err(MigrationError::LockError(e.to_string())),
        }
    }

    fn query_migrations(&mut self, table_name: &str) -> Result<Vec<MigrationRecord>> {
        validate_identifier(table_name)
            .map_err(|e| MigrationError::Custom(e.to_string()))?;

        let table_exists: bool = self
            .client
            .query_one(
                "SELECT EXISTS(SELECT 1 FROM information_schema.tables WHERE table_schema = CURRENT_SCHEMA() AND table_name = $1)",
                &[&table_name],
            )
            .map_err(|e| MigrationError::database(e.to_string()))?
            .get(0);

        if !table_exists {
            return Ok(Vec::new());
        }

        let sql = format!(
            "SELECT version, name, applied_at, checksum, execution_time_ms \
             FROM \"{table_name}\" \
             ORDER BY version"
        );

        let rows = self
            .client
            .query(&sql, &[])
            .map_err(|e| MigrationError::database(e.to_string()))?;

        let migrations = rows
            .into_iter()
            .map(|row| {
                let applied_at: std::time::SystemTime = row.get(2);
                let applied_at = chrono::DateTime::<chrono::Utc>::from(applied_at);

                MigrationRecord {
                    version: row.get(0),
                    name: row.get(1),
                    applied_at,
                    checksum: row.get(3),
                    execution_time_ms: row.get(4),
                }
            })
            .collect();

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

fn is_pg_advisory_unsupported(err: &postgres::Error) -> bool {
    err.as_db_error()
        .is_some_and(|db| matches!(db.code().code(), "0A000" | "42883"))
}

/// Extension trait for `postgres::Client`.
pub trait PostgresConnectionExt {
    /// Create a migration connection from this `PostgreSQL` client.
    fn migration_connection(&mut self) -> PostgresMigrationConnection<'_>;
}

impl PostgresConnectionExt for Client {
    fn migration_connection(&mut self) -> PostgresMigrationConnection<'_> {
        PostgresMigrationConnection::new(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_postgres_connection_type() {
        fn _test_connection_type(client: &mut Client) {
            let _conn = PostgresMigrationConnection::new(client);
        }
    }
}
