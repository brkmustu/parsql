# parsql-mcp

Read-only-by-default Model Context Protocol (`stdio` JSON-RPC 2.0) server for [`parsql`](https://crates.io/crates/parsql) v0.6.0.

## Exposed Tools (8)

- `inspect_schema` — Live PostgreSQL, ScramDB, or SQLite table/column/PK/index/FK inspection.
- `migration_status` — Applied/pending migration state, format, SHA-256 verification, and DDL lint summary.
- `migration_lint` — Run `DDL001`–`DDL009` checks on directory or inline SQL.
- `migration_create` — Scaffold `.up.sql` / `.down.sql` files and return lint diagnostics.
- `migration_dry_run` — Preview forward migrations or rollback plans safely.
- `migration_apply` — Apply pending migrations (disabled unless `allow_migrate = true` / `--allow-migrate`).
- `generate_parsql_code` — Generate v0.6.0 `FromRow`, `Insertable`, `Queryable`, `Updateable`, `Deletable`, and `Filterable` structs from live schemas.
- `explain_query` — Run read-only `EXPLAIN` / `EXPLAIN ANALYZE` inside `BEGIN READ ONLY` + `ROLLBACK` (PostgreSQL/ScramDB) or `PRAGMA query_only = ON` (SQLite).

## Exposed Resources (3)

- `parsql://schema`
- `parsql://migrations/status`
- `parsql://config` (with credential redaction)

See the [MCP Client Setup Guide](../docs/mcp-setup.md) for Cursor, Claude Code, and Antigravity configurations.

## License

Licensed under either of [Apache License, Version 2.0](../LICENSE-APACHE) or [MIT license](../LICENSE-MIT) at your option.
