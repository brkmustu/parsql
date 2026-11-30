//! ScramDB database branching helpers (`CREATE DATABASE ... CLONE`, PITR, and branch drop).

use parsql_core::dialect::{validate_identifier, Dialect, Postgres};
use parsql_core::error::{ParsqlError, Result};
use parsql_core::trace_sql;
use tokio_postgres::Client;

fn validate_timestamp_literal(timestamp: &str) -> Result<()> {
    if timestamp.is_empty()
        || !timestamp
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | ':' | ' ' | '.' | '+' | 'T' | 'Z'))
    {
        return Err(ParsqlError::InvalidIdentifier(timestamp.to_string()));
    }
    Ok(())
}

/// Builds `CREATE DATABASE "<branch>" CLONE "<source>"`.
pub fn build_create_branch_sql(branch: &str, source: &str) -> Result<String> {
    validate_identifier(branch)?;
    validate_identifier(source)?;
    let mut sql = String::from("CREATE DATABASE ");
    Postgres::write_quoted_ident(&mut sql, branch)?;
    sql.push_str(" CLONE ");
    Postgres::write_quoted_ident(&mut sql, source)?;
    Ok(sql)
}

/// Builds `CREATE DATABASE "<branch>" FROM "<source>" AT TIMESTAMP '<timestamp>'`.
pub fn build_create_branch_at_sql(
    branch: &str,
    source: &str,
    timestamp: &str,
) -> Result<String> {
    validate_identifier(branch)?;
    validate_identifier(source)?;
    validate_timestamp_literal(timestamp)?;
    let mut sql = String::from("CREATE DATABASE ");
    Postgres::write_quoted_ident(&mut sql, branch)?;
    sql.push_str(" FROM ");
    Postgres::write_quoted_ident(&mut sql, source)?;
    sql.push_str(" AT TIMESTAMP '");
    sql.push_str(timestamp);
    sql.push('\'');
    Ok(sql)
}

/// Builds `DROP DATABASE [IF EXISTS ]"<branch>"`.
pub fn build_drop_branch_sql(branch: &str, if_exists: bool) -> Result<String> {
    validate_identifier(branch)?;
    let mut sql = String::from("DROP DATABASE ");
    if if_exists {
        sql.push_str("IF EXISTS ");
    }
    Postgres::write_quoted_ident(&mut sql, branch)?;
    Ok(sql)
}

/// Creates a zero-copy clone branch `branch` from `source`.
pub async fn create_branch(client: &Client, branch: &str, source: &str) -> Result<()> {
    let sql = build_create_branch_sql(branch, source)?;
    trace_sql!(&sql, dialect = "scramdb");
    client
        .batch_execute(&sql)
        .await
        .map_err(|e| ParsqlError::Database(e.to_string()))
}

/// Creates a point-in-time recovery (PITR) clone branch `branch` from `source` at `timestamp`.
pub async fn create_branch_at(
    client: &Client,
    branch: &str,
    source: &str,
    timestamp: &str,
) -> Result<()> {
    let sql = build_create_branch_at_sql(branch, source, timestamp)?;
    trace_sql!(&sql, dialect = "scramdb");
    client
        .batch_execute(&sql)
        .await
        .map_err(|e| ParsqlError::Database(e.to_string()))
}

/// Drops a branch database.
pub async fn drop_branch(client: &Client, branch: &str) -> Result<()> {
    let sql = build_drop_branch_sql(branch, false)?;
    trace_sql!(&sql, dialect = "scramdb");
    client
        .batch_execute(&sql)
        .await
        .map_err(|e| ParsqlError::Database(e.to_string()))
}

/// Drops a branch database if it exists.
pub async fn drop_branch_if_exists(client: &Client, branch: &str) -> Result<()> {
    let sql = build_drop_branch_sql(branch, true)?;
    trace_sql!(&sql, dialect = "scramdb");
    client
        .batch_execute(&sql)
        .await
        .map_err(|e| ParsqlError::Database(e.to_string()))
}
