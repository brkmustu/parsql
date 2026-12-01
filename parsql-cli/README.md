# parsql-cli

Unified CLI, Ratatui TUI v2 migration manager, schema introspector, DDL linter, and `parsql mcp` stdio server for [`parsql`](https://crates.io/crates/parsql) v0.6.1.

## Installation

```bash
cargo install parsql-cli
```

## Quick Commands

```bash
parsql                                       # Interactive Ratatui TUI v2
parsql version --json                        # Machine-readable CLI version output
parsql init .                                # Scaffold parsql.toml + migrations/
parsql --profile dev migrate status          # Status with format, SHA-256 & DDL lint summary
parsql migrate create create_users_table     # Create SQL/Rust migration files
parsql migrate lint --strict                 # Fail CI on DDL001-DDL009 errors
parsql migrate lint --format json --file migrations/001.up.sql
parsql migrate validate --format json        # JSON CI report (schema_version = 1)
parsql migrate run                           # Apply pending migrations (Parsql/SQLx/Diesel)
parsql migrate rollback --to <version>       # Rollback migrations
parsql schema --json                         # Introspect PostgreSQL, ScramDB, or SQLite schema
parsql schema dump --from-migrations ./migrations -o parsql-schema.json
parsql schema check -f parsql-schema.json --format json
parsql mcp --profile dev                     # Launch stdio MCP server (read-only by default)
```

## TUI v2 & Configuration Highlights

- Non-blocking background worker (`mpsc`) with live spinner and offline status fallback.
- Views (`1`–`4`): Migrations + split-pane UP/DOWN SQL preview (`u`/`d`), Schema Browser, DDL Lint Report, and Output Log.
- Multi-environment `[profiles.*]` switching (`/profile <name>` or `--profile`) and project-wide `[scope.tables]` policy in `parsql.toml`.

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/brkmustu/parsql/blob/master/LICENSE-APACHE) or [MIT license](https://github.com/brkmustu/parsql/blob/master/LICENSE-MIT) at your option.
