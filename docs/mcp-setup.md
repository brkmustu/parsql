# `parsql-mcp` Setup Guide

`parsql-mcp` runs inside the `parsql` CLI binary (`parsql mcp`) over `stdio` JSON-RPC 2.0, giving AI coding agents schema-aware context, safe DDL linting, read-only query plan inspection, and verified `parsql` v0.6.1 Rust code generation.

## Security Model (Read-Only by Default)

- By default, `parsql mcp` allows **read-only inspection** (`inspect_schema`, `migration_status`, `migration_lint`, `migration_dry_run`, `explain_query`, `generate_parsql_code`) plus **local file scaffolding** (`migration_create`).
- `migration_apply` is **disabled** unless you explicitly pass `--allow-migrate`.
- `EXPLAIN ANALYZE` in `explain_query` is **disabled** unless you pass `--allow-analyze` (`allow_analyze = false` by default).
- Per-call `database_url` overrides are **disabled** unless you pass `--allow-url-override` (`allow_url_override = false` by default).
- `explain_query` executes inside `BEGIN READ ONLY` + `ROLLBACK` on PostgreSQL/ScramDB (and `PRAGMA query_only = ON` on SQLite) and blocks mutating or stacked SQL statements.
- `parsql://config` automatically redacts passwords from connection URLs and reports `allow_analyze` / `allow_url_override` flags.

---

## Building the Binary

```bash
cargo install parsql-cli
# or from a local checkout:
cargo install --path parsql-cli
# or run from source workspace:
cargo build --release -p parsql-cli
```

---

## Client Configurations

### 1. Cursor (`.cursor/mcp.json`)

```json
{
  "mcpServers": {
    "parsql": {
      "command": "parsql",
      "args": ["mcp", "--config", "parsql.toml", "--profile", "dev"],
      "env": {
        "DATABASE_URL": "postgresql://postgres:postgres@localhost:5432/app"
      }
    }
  }
}
```

### 2. Claude Code (`claude mcp add` or `.mcp.json`)

```bash
claude mcp add parsql -- parsql mcp --config parsql.toml --profile dev
```

Or `.mcp.json` in your repository root:

```json
{
  "mcpServers": {
    "parsql": {
      "command": "parsql",
      "args": ["mcp", "--database-url", "scramdb://scramdb@localhost:5432/scramdb"]
    }
  }
}
```

### 3. Antigravity / VS Code MCP Settings

```json
{
  "mcpServers": {
    "parsql": {
      "command": "parsql",
      "args": ["mcp", "--profile", "dev"],
      "cwd": "/path/to/your/rust-project"
    }
  }
}
```

To allow an agent in local dev to apply migrations directly, add `--allow-migrate`:

```json
"args": ["mcp", "--profile", "dev", "--allow-migrate"]
```

---

## Exposed MCP Tools (8)

| Tool | Purpose | Mutates DB? |
| --- | --- | --- |
| `inspect_schema` | Live tables, columns, PKs, indexes, foreign keys | No |
| `migration_status` | Applied/pending status, checksums, DDL lint counts | No |
| `migration_lint` | Scan migrations directory or inline SQL (`DDL001`–`DDL009`) | No |
| `migration_create` | Create `.up.sql` / `.down.sql` + run linter | Local files only |
| `migration_dry_run` | Preview pending migrations or rollback plan | No |
| `migration_apply` | Run pending migrations (requires `--allow-migrate`) | Yes (opt-in) |
| `generate_parsql_code` | Generate v0.6.1 structs & derives for a live table | No |
| `explain_query` | Run read-only `EXPLAIN` / `EXPLAIN ANALYZE` (`--allow-analyze`) | No (rolled back) |

## Exposed MCP Resources (3)

- `parsql://schema` — Live introspected schema JSON.
- `parsql://migrations/status` — Migration status JSON.
- `parsql://config` — Effective migration config, active profile, masked DB URL, and `allow_analyze` / `allow_url_override` flags.
