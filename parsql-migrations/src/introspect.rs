//! Live schema introspection for `PostgreSQL` and `SQLite` databases.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

#[cfg(any(feature = "sqlite", feature = "postgres"))]
use crate::error::{MigrationError, Result};

const fn default_schema_version() -> u32 {
    1
}

/// Introspected schema of an entire database (or `PostgreSQL` schema).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseSchema {
    /// Snapshot format version for offline compile-time verification (`1`).
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// Backend dialect (`sqlite` or `postgresql`).
    pub dialect: String,
    /// Ordered list of user tables.
    pub tables: Vec<TableSchema>,
}

/// Structural drift report comparing a live [`DatabaseSchema`] against an expected snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SchemaDiff {
    /// `(actual_dialect, expected_dialect)` when dialects differ.
    pub dialect_mismatch: Option<(String, String)>,
    /// Tables present in expected snapshot but missing from the live database.
    pub missing_tables: Vec<String>,
    /// Tables present in the live database but not in the expected snapshot.
    pub extra_tables: Vec<String>,
    /// Human-readable column mismatches (missing, extra, type/nullability/PK changes).
    pub column_diffs: Vec<String>,
    /// Human-readable index mismatches.
    pub index_diffs: Vec<String>,
    /// Human-readable foreign key mismatches.
    pub fk_diffs: Vec<String>,
}

impl SchemaDiff {
    /// Returns `true` when there is no schema drift.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.dialect_mismatch.is_none()
            && self.missing_tables.is_empty()
            && self.extra_tables.is_empty()
            && self.column_diffs.is_empty()
            && self.index_diffs.is_empty()
            && self.fk_diffs.is_empty()
    }
}

impl fmt::Display for SchemaDiff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_empty() {
            return write!(f, "No schema drift detected.");
        }
        if let Some((ref actual, ref expected)) = self.dialect_mismatch {
            writeln!(f, "Dialect mismatch: live='{actual}', snapshot='{expected}'")?;
        }
        for t in &self.missing_tables {
            writeln!(f, "Missing table in live DB: {t}")?;
        }
        for t in &self.extra_tables {
            writeln!(f, "Extra table in live DB: {t}")?;
        }
        for c in &self.column_diffs {
            writeln!(f, "Column diff: {c}")?;
        }
        for i in &self.index_diffs {
            writeln!(f, "Index diff: {i}")?;
        }
        for fk in &self.fk_diffs {
            writeln!(f, "Foreign key diff: {fk}")?;
        }
        Ok(())
    }
}

impl DatabaseSchema {
    /// Compares `self` (live database schema) against an `expected` snapshot, returning [`SchemaDiff`].
    #[must_use]
    pub fn diff(&self, expected: &Self) -> SchemaDiff {
        let mut diff = SchemaDiff::default();
        if !self.dialect.eq_ignore_ascii_case(&expected.dialect) {
            diff.dialect_mismatch = Some((self.dialect.clone(), expected.dialect.clone()));
        }

        let live_tables: BTreeMap<String, &TableSchema> = self
            .tables
            .iter()
            .map(|t| (t.name.to_ascii_lowercase(), t))
            .collect();
        let expected_tables: BTreeMap<String, &TableSchema> = expected
            .tables
            .iter()
            .map(|t| (t.name.to_ascii_lowercase(), t))
            .collect();

        for (key, exp_tbl) in &expected_tables {
            if !live_tables.contains_key(key) {
                diff.missing_tables.push(exp_tbl.name.clone());
            }
        }
        for (key, live_tbl) in &live_tables {
            if !expected_tables.contains_key(key) {
                diff.extra_tables.push(live_tbl.name.clone());
            }
        }

        for (key, exp_tbl) in &expected_tables {
            let Some(live_tbl) = live_tables.get(key) else {
                continue;
            };
            diff_table_columns(&mut diff, live_tbl, exp_tbl);
            diff_table_indexes(&mut diff, live_tbl, exp_tbl);
            diff_table_fks(&mut diff, live_tbl, exp_tbl);
        }

        diff
    }
}

fn diff_table_columns(diff: &mut SchemaDiff, live: &TableSchema, expected: &TableSchema) {
    let live_cols: BTreeMap<String, &ColumnSchema> = live
        .columns
        .iter()
        .map(|c| (c.name.to_ascii_lowercase(), c))
        .collect();
    let exp_cols: BTreeMap<String, &ColumnSchema> = expected
        .columns
        .iter()
        .map(|c| (c.name.to_ascii_lowercase(), c))
        .collect();

    for (key, exp_c) in &exp_cols {
        match live_cols.get(key) {
            None => diff
                .column_diffs
                .push(format!("{}.{}: missing in live DB", expected.name, exp_c.name)),
            Some(live_c) => {
                if !live_c.data_type.eq_ignore_ascii_case(&exp_c.data_type) {
                    diff.column_diffs.push(format!(
                        "{}.{}: type live='{}' != snapshot='{}'",
                        expected.name, exp_c.name, live_c.data_type, exp_c.data_type
                    ));
                }
                if live_c.nullable != exp_c.nullable {
                    diff.column_diffs.push(format!(
                        "{}.{}: nullable live={} != snapshot={}",
                        expected.name, exp_c.name, live_c.nullable, exp_c.nullable
                    ));
                }
                if live_c.is_primary_key != exp_c.is_primary_key {
                    diff.column_diffs.push(format!(
                        "{}.{}: pk live={} != snapshot={}",
                        expected.name, exp_c.name, live_c.is_primary_key, exp_c.is_primary_key
                    ));
                }
            }
        }
    }
    for (key, live_c) in &live_cols {
        if !exp_cols.contains_key(key) {
            diff
                .column_diffs
                .push(format!("{}.{}: extra in live DB", live.name, live_c.name));
        }
    }
}

fn diff_table_indexes(diff: &mut SchemaDiff, live: &TableSchema, expected: &TableSchema) {
    let live_idx: BTreeMap<String, &IndexSchema> = live
        .indexes
        .iter()
        .map(|i| (i.name.to_ascii_lowercase(), i))
        .collect();
    let exp_idx: BTreeMap<String, &IndexSchema> = expected
        .indexes
        .iter()
        .map(|i| (i.name.to_ascii_lowercase(), i))
        .collect();

    for (key, exp_i) in &exp_idx {
        match live_idx.get(key) {
            None => diff
                .index_diffs
                .push(format!("{}.{}: missing index in live DB", expected.name, exp_i.name)),
            Some(live_i) => {
                if live_i.is_unique != exp_i.is_unique || live_i.columns != exp_i.columns {
                    diff.index_diffs.push(format!(
                        "{}.{}: definition mismatch",
                        expected.name, exp_i.name
                    ));
                }
            }
        }
    }
    for (key, live_i) in &live_idx {
        if !exp_idx.contains_key(key) {
            diff
                .index_diffs
                .push(format!("{}.{}: extra index in live DB", live.name, live_i.name));
        }
    }
}

fn diff_table_fks(diff: &mut SchemaDiff, live: &TableSchema, expected: &TableSchema) {
    for exp_fk in &expected.foreign_keys {
        if !live.foreign_keys.contains(exp_fk) {
            diff.fk_diffs.push(format!(
                "{}.{} -> {}.{}: missing foreign key in live DB",
                expected.name, exp_fk.column, exp_fk.referenced_table, exp_fk.referenced_column
            ));
        }
    }
    for live_fk in &live.foreign_keys {
        if !expected.foreign_keys.contains(live_fk) {
            diff.fk_diffs.push(format!(
                "{}.{} -> {}.{}: extra foreign key in live DB",
                live.name, live_fk.column, live_fk.referenced_table, live_fk.referenced_column
            ));
        }
    }
}

/// Introspected metadata for a single table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableSchema {
    /// Schema name (`main` on `SQLite`, `public` etc. on `PostgreSQL`).
    pub schema: String,
    /// Table name.
    pub name: String,
    /// Ordered columns.
    pub columns: Vec<ColumnSchema>,
    /// Indexes defined on the table.
    pub indexes: Vec<IndexSchema>,
    /// Foreign key constraints on the table.
    pub foreign_keys: Vec<ForeignKeySchema>,
}

/// Introspected metadata for a table column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnSchema {
    /// Column name.
    pub name: String,
    /// Raw database column type name (e.g. `INTEGER`, `TEXT`, `bigint`).
    pub data_type: String,
    /// Whether the column accepts `NULL`.
    pub nullable: bool,
    /// Optional default expression.
    pub default_value: Option<String>,
    /// Whether this column is part of the primary key.
    pub is_primary_key: bool,
}

/// Introspected metadata for a table index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexSchema {
    /// Index name.
    pub name: String,
    /// Indexed columns in order.
    pub columns: Vec<String>,
    /// Whether the index enforces uniqueness.
    pub is_unique: bool,
}

/// Introspected metadata for a foreign key constraint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForeignKeySchema {
    /// Local column name.
    pub column: String,
    /// Referenced target table.
    pub referenced_table: String,
    /// Referenced target column.
    pub referenced_column: String,
}

/// Introspects tables, columns, indexes, and foreign keys from an open `SQLite` connection.
///
/// # Errors
/// Returns an error if any `SQLite` metadata query fails.
#[cfg(feature = "sqlite")]
pub fn introspect_sqlite(conn: &rusqlite::Connection) -> Result<DatabaseSchema> {
    let mut table_stmt = conn
        .prepare(
            "SELECT name FROM sqlite_master \
             WHERE type = 'table' AND name NOT LIKE 'sqlite_%' \
             ORDER BY name",
        )
        .map_err(|e| MigrationError::database(e.to_string()))?;

    let table_names: Vec<String> = table_stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| MigrationError::database(e.to_string()))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| MigrationError::database(e.to_string()))?;

    let mut tables = Vec::with_capacity(table_names.len());
    for table_name in table_names {
        let escaped = table_name.replace('"', "\"\"");

        // Columns via PRAGMA table_info
        let mut col_stmt = conn
            .prepare(&format!("PRAGMA table_info(\"{escaped}\")"))
            .map_err(|e| MigrationError::database(e.to_string()))?;
        let columns = col_stmt
            .query_map([], |row| {
                let not_null: i64 = row.get(3)?;
                let pk: i64 = row.get(5)?;
                Ok(ColumnSchema {
                    name: row.get(1)?,
                    data_type: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    nullable: not_null == 0 && pk == 0,
                    default_value: row.get(4)?,
                    is_primary_key: pk > 0,
                })
            })
            .map_err(|e| MigrationError::database(e.to_string()))?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| MigrationError::database(e.to_string()))?;

        // Indexes via PRAGMA index_list + PRAGMA index_info
        let mut idx_stmt = conn
            .prepare(&format!("PRAGMA index_list(\"{escaped}\")"))
            .map_err(|e| MigrationError::database(e.to_string()))?;
        let raw_indexes: Vec<(String, bool)> = idx_stmt
            .query_map([], |row| {
                let name: String = row.get(1)?;
                let unique: i64 = row.get(2)?;
                Ok((name, unique != 0))
            })
            .map_err(|e| MigrationError::database(e.to_string()))?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| MigrationError::database(e.to_string()))?;

        let mut indexes = Vec::with_capacity(raw_indexes.len());
        for (idx_name, is_unique) in raw_indexes {
            let escaped_idx = idx_name.replace('"', "\"\"");
            let mut info_stmt = conn
                .prepare(&format!("PRAGMA index_info(\"{escaped_idx}\")"))
                .map_err(|e| MigrationError::database(e.to_string()))?;
            let idx_cols = info_stmt
                .query_map([], |row| row.get::<_, Option<String>>(2))
                .map_err(|e| MigrationError::database(e.to_string()))?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| MigrationError::database(e.to_string()))?
                .into_iter()
                .flatten()
                .collect();
            indexes.push(IndexSchema {
                name: idx_name,
                columns: idx_cols,
                is_unique,
            });
        }

        // Foreign keys via PRAGMA foreign_key_list
        let mut fk_stmt = conn
            .prepare(&format!("PRAGMA foreign_key_list(\"{escaped}\")"))
            .map_err(|e| MigrationError::database(e.to_string()))?;
        let foreign_keys = fk_stmt
            .query_map([], |row| {
                Ok(ForeignKeySchema {
                    referenced_table: row.get(2)?,
                    column: row.get(3)?,
                    referenced_column: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
                })
            })
            .map_err(|e| MigrationError::database(e.to_string()))?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| MigrationError::database(e.to_string()))?;

        tables.push(TableSchema {
            schema: "main".to_string(),
            name: table_name,
            columns,
            indexes,
            foreign_keys,
        });
    }

    Ok(DatabaseSchema {
        schema_version: 1,
        dialect: "sqlite".to_string(),
        tables,
    })
}

/// Introspects tables, columns, indexes, and foreign keys from a `PostgreSQL` client.
///
/// Defaults to the `public` schema when `schema_filter` is `None`.
///
/// # Errors
/// Returns an error if any `PostgreSQL` catalog query fails.
#[cfg(feature = "postgres")]
pub fn introspect_postgres(
    client: &mut postgres::Client,
    schema_filter: Option<&str>,
) -> Result<DatabaseSchema> {
    let target_schema = schema_filter.unwrap_or("public");

    let table_rows = client
        .query(
            "SELECT table_schema, table_name \
             FROM information_schema.tables \
             WHERE table_type = 'BASE TABLE' AND table_schema = $1 \
             ORDER BY table_name",
            &[&target_schema],
        )
        .map_err(|e| MigrationError::database(e.to_string()))?;

    let mut tables = Vec::with_capacity(table_rows.len());
    for trow in table_rows {
        let schema: String = trow.get(0);
        let table_name: String = trow.get(1);
        tables.push(introspect_postgres_table(client, schema, table_name)?);
    }

    Ok(DatabaseSchema {
        schema_version: 1,
        dialect: "postgresql".to_string(),
        tables,
    })
}

#[cfg(feature = "postgres")]
fn introspect_postgres_table(
    client: &mut postgres::Client,
    schema: String,
    table_name: String,
) -> Result<TableSchema> {
    let pk_rows = client
        .query(
            "SELECT kcu.column_name \
             FROM information_schema.table_constraints tc \
             JOIN information_schema.key_column_usage kcu \
               ON tc.constraint_name = kcu.constraint_name \
              AND tc.table_schema = kcu.table_schema \
             WHERE tc.constraint_type = 'PRIMARY KEY' \
               AND tc.table_schema = $1 AND tc.table_name = $2",
            &[&schema, &table_name],
        )
        .map_err(|e| MigrationError::database(e.to_string()))?;
    let pk_cols: Vec<String> = pk_rows.into_iter().map(|r| r.get(0)).collect();

    let col_rows = client
        .query(
            "SELECT column_name, data_type, is_nullable, column_default \
             FROM information_schema.columns \
             WHERE table_schema = $1 AND table_name = $2 \
             ORDER BY ordinal_position",
            &[&schema, &table_name],
        )
        .map_err(|e| MigrationError::database(e.to_string()))?;

    let columns = col_rows
        .into_iter()
        .map(|r| {
            let col_name: String = r.get(0);
            let nullable_str: String = r.get(2);
            let is_primary_key = pk_cols.contains(&col_name);
            ColumnSchema {
                name: col_name,
                data_type: r.get(1),
                nullable: nullable_str == "YES",
                default_value: r.get(3),
                is_primary_key,
            }
        })
        .collect();

    let indexes = introspect_postgres_indexes(client, &schema, &table_name)?;

    let fk_rows = client
        .query(
            "SELECT kcu.column_name, ccu.table_name, ccu.column_name \
             FROM information_schema.table_constraints tc \
             JOIN information_schema.key_column_usage kcu \
               ON tc.constraint_name = kcu.constraint_name \
              AND tc.table_schema = kcu.table_schema \
             JOIN information_schema.constraint_column_usage ccu \
               ON ccu.constraint_name = tc.constraint_name \
              AND ccu.table_schema = tc.table_schema \
             WHERE tc.constraint_type = 'FOREIGN KEY' \
               AND tc.table_schema = $1 AND tc.table_name = $2 \
             ORDER BY kcu.ordinal_position",
            &[&schema, &table_name],
        )
        .map_err(|e| MigrationError::database(e.to_string()))?;

    let foreign_keys = fk_rows
        .into_iter()
        .map(|r| ForeignKeySchema {
            column: r.get(0),
            referenced_table: r.get(1),
            referenced_column: r.get(2),
        })
        .collect();

    Ok(TableSchema {
        schema,
        name: table_name,
        columns,
        indexes,
        foreign_keys,
    })
}

#[cfg(feature = "postgres")]
fn introspect_postgres_indexes(
    client: &mut postgres::Client,
    schema: &str,
    table_name: &str,
) -> Result<Vec<IndexSchema>> {
    if let Ok(idx_rows) = client.query(
        "SELECT i.relname AS index_name, ix.indisunique, a.attname AS column_name \
         FROM pg_class t \
         JOIN pg_namespace ns ON ns.oid = t.relnamespace \
         JOIN pg_index ix ON t.oid = ix.indrelid \
         JOIN pg_class i ON i.oid = ix.indexrelid \
         JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY(ix.indkey) \
         WHERE ns.nspname = $1 AND t.relname = $2 \
         ORDER BY i.relname, a.attnum",
        &[&schema, &table_name],
    ) {
        let mut indexes: Vec<IndexSchema> = Vec::new();
        for r in idx_rows {
            let idx_name: String = r.get(0);
            let is_unique: bool = r.get(1);
            let col_name: String = r.get(2);
            if let Some(existing) = indexes.iter_mut().find(|idx| idx.name == idx_name) {
                existing.columns.push(col_name);
            } else {
                indexes.push(IndexSchema {
                    name: idx_name,
                    columns: vec![col_name],
                    is_unique,
                });
            }
        }
        return Ok(indexes);
    }

    // Fallback for PostgreSQL-compatible engines (such as ScramDB) where pg_index.indkey
    // cannot be passed to ANY(...) directly: inspect standard pg_indexes definitions.
    let pg_indexes_rows = client
        .query(
            "SELECT indexname, indexdef \
             FROM pg_indexes \
             WHERE schemaname = $1 AND tablename = $2 \
             ORDER BY indexname",
            &[&schema, &table_name],
        )
        .map_err(|e| MigrationError::database(e.to_string()))?;

    let indexes = pg_indexes_rows
        .into_iter()
        .map(|r| {
            let name: String = r.get(0);
            let def: String = r.get(1);
            let is_unique = def.to_ascii_uppercase().contains("UNIQUE INDEX");
            let columns = parse_indexdef_columns(&def);
            IndexSchema {
                name,
                columns,
                is_unique,
            }
        })
        .collect();

    Ok(indexes)
}

#[cfg(feature = "postgres")]
fn parse_indexdef_columns(indexdef: &str) -> Vec<String> {
    let Some(open) = indexdef.rfind('(') else {
        return Vec::new();
    };
    let Some(close) = indexdef[open + 1..].rfind(')') else {
        return Vec::new();
    };
    let inner = &indexdef[open + 1..open + 1 + close];
    inner
        .split(',')
        .filter_map(|part| {
            part.split_whitespace()
                .next()
                .map(|col| col.trim_matches('"').to_string())
        })
        .filter(|col| !col.is_empty())
        .collect()
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn test_introspect_sqlite_schema() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "
            CREATE TABLE users (
                id INTEGER PRIMARY KEY,
                email TEXT NOT NULL UNIQUE,
                bio TEXT DEFAULT ''
            );
            CREATE TABLE posts (
                id INTEGER PRIMARY KEY,
                user_id INTEGER NOT NULL REFERENCES users(id),
                title TEXT NOT NULL
            );
            CREATE INDEX idx_posts_user_id ON posts(user_id);
            ",
        )
        .unwrap();

        let schema = introspect_sqlite(&conn).unwrap();
        assert_eq!(schema.schema_version, 1);
        assert_eq!(schema.dialect, "sqlite");
        assert_eq!(schema.tables.len(), 2);

        let posts = schema.tables.iter().find(|t| t.name == "posts").unwrap();
        assert_eq!(posts.columns.len(), 3);
        assert!(posts.columns[0].is_primary_key);
        assert!(!posts.columns[1].nullable);
        assert_eq!(posts.foreign_keys.len(), 1);
        assert_eq!(posts.foreign_keys[0].column, "user_id");
        assert_eq!(posts.foreign_keys[0].referenced_table, "users");
        assert_eq!(posts.foreign_keys[0].referenced_column, "id");
        assert!(posts
            .indexes
            .iter()
            .any(|i| i.name == "idx_posts_user_id" && i.columns == vec!["user_id"]));

        // JSON roundtrip + diff() checks
        let json = serde_json::to_string(&schema).unwrap();
        let decoded: DatabaseSchema = serde_json::from_str(&json).unwrap();
        assert!(schema.diff(&decoded).is_empty());

        let mut modified = decoded;
        modified.tables[0].columns.push(ColumnSchema {
            name: "extra_col".to_string(),
            data_type: "TEXT".to_string(),
            nullable: true,
            default_value: None,
            is_primary_key: false,
        });
        let diff = schema.diff(&modified);
        assert!(!diff.is_empty());
        assert_eq!(diff.column_diffs.len(), 1);
    }
}
