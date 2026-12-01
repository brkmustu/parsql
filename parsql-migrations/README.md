# parsql-migrations

Unified database migration engine, lexical DDL safety linter (`DDL001`–`DDL009` + `LintDialect::ScramDb`), PostgreSQL/ScramDB/SQLite schema introspector, offline DDL snapshot builder, `rustls` TLS connector, and sync/async runners for [`parsql`](https://crates.io/crates/parsql) v0.6.1.

## Installation

```toml
[dependencies]
parsql-migrations = { version = "0.6.1", features = ["sqlite", "postgres", "tls"] }
# Optional async runners: features = ["sqlite-pool", "tokio-postgres", "deadpool-postgres", "tls"]
```

## Features

- **Multi-Format & Embedded Loader (`MigrationFormat`):** Reads Parsql (`{ver}_{name}.up.sql`/`.down.sql`), SQLx single-file (`{ver}_{name}.sql` with optional `-- migrate:up`/`-- migrate:down`), Diesel (`{ver}_{name}/up.sql`+`down.sql`), and embedded `SqlFileMigration::embedded(...)` migrations (`AsyncMigrationRunner` for SQLite `sqlite-pool`, `tokio-postgres`, and `deadpool-postgres`), plus `adopt_sqlx` bridge from `_sqlx_migrations`.
- **Safety Guarantees:** Advisory locking (`pg_advisory_lock` / SQLite `busy_timeout`), `-- parsql:no-transaction` directive for `CREATE INDEX CONCURRENTLY`, and `\r\n`-normalized SHA-256 checksum enforcement on `run` and `validate`.
- **DDL Linter (`lint_sql` / `lint_migration`):** Catches unguarded `DROP`, `TRUNCATE`, `DROP COLUMN`, blocking `CREATE INDEX`, `NOT NULL` without `DEFAULT`, `UPDATE`/`DELETE` without `WHERE`, `RENAME`, missing rollbacks, and `LintDialect::ScramDb` checks (`SCRAM001`–`SCRAM003`).
- **Schema Introspector & Multi-Schema Diff (`introspect_sqlite`, `introspect_postgres`, `introspect_from_migrations`, `DatabaseSchema::diff`):** Extracts tables, columns, PKs, indexes, and foreign keys, normalizes PostgreSQL type aliases (`BIGSERIAL`, `VARCHAR`, `TIMESTAMPTZ`), and detects drift cleanly across schemas.

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/brkmustu/parsql/blob/master/LICENSE-APACHE) or [MIT license](https://github.com/brkmustu/parsql/blob/master/LICENSE-MIT) at your option.
