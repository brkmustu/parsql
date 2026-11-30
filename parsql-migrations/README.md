# parsql-migrations

Unified database migration engine, lexical DDL safety linter (`DDL001`–`DDL009`), PostgreSQL/ScramDB/SQLite schema introspector, `rustls` TLS connector, and sync/async runners for [`parsql`](https://crates.io/crates/parsql) v0.6.0.

## Installation

```toml
[dependencies]
parsql-migrations = { version = "0.6.0", features = ["sqlite", "postgres", "tls"] }
# Optional async runner: features = ["tokio-postgres", "deadpool-postgres", "tls"]
```

## Features

- **Multi-Format Loader (`MigrationFormat`):** Reads Parsql (`{ver}_{name}.up.sql`/`.down.sql`), SQLx single-file (`{ver}_{name}.sql` with optional `-- migrate:up`/`-- migrate:down`), and Diesel (`{ver}_{name}/up.sql`+`down.sql`) directories seamlessly.
- **Safety Guarantees:** Advisory locking (`pg_advisory_lock` / SQLite `busy_timeout`), `-- parsql:no-transaction` directive for `CREATE INDEX CONCURRENTLY`, and `\r\n`-normalized SHA-256 checksum enforcement on `run` and `validate`.
- **DDL Linter (`lint_sql` / `lint_migration`):** Catches unguarded `DROP`, `TRUNCATE`, `DROP COLUMN`, blocking `CREATE INDEX`, `NOT NULL` without `DEFAULT`, `UPDATE`/`DELETE` without `WHERE`, `RENAME`, and missing rollbacks.
- **Schema Introspector (`introspect_sqlite`, `introspect_postgres`):** Extracts tables, columns, PKs, indexes (with `pg_indexes` fallback for ScramDB), and foreign keys.

## License

Licensed under either of [Apache License, Version 2.0](../LICENSE-APACHE) or [MIT license](../LICENSE-MIT) at your option.
