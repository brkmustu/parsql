# parsql

[![Version](https://img.shields.io/crates/v/parsql.svg)](https://crates.io/crates/parsql)
[![Documentation](https://docs.rs/parsql/badge.svg)](https://docs.rs/parsql)
[![License](https://img.shields.io/crates/l/parsql.svg)](https://github.com/brkmustu/parsql/blob/master/LICENSE)

**A cohesive, single-core Rust SQL toolkit (`v0.6.1`, MSRV `1.88`):**

1. **Zero-Escape Compile-Time User/Tenant Isolation (`#[scope]`, `scoped(...)`, `[scope.tables]`):** Enforce row-level tenant/user isolation across derive macros (`Queryable`, `Updateable`, `Deletable`, `Filterable`) and inline SQL (`sql_query!`, `sql_exec!`) right at `cargo check` — with zero runtime overhead.
2. **Zero-Overhead Micro-CRUD & Dynamic Filters** (`parsql-core` + `parsql-macros`) across SQLite, PostgreSQL, Tokio-Postgres (`CachedClient`), Deadpool-Postgres (`PoolClient`), and **ScramDB** (`scramdb://`, copy-on-write branching, and pgvector/`ANODE` similarity search) with opt-in compile-time `schema-check` (`off` / `snapshot` / `live`), `Entity::COLUMNS` / `:cols(Entity)` projection, safe mutation defaults (`#[allow_full_table]`), and `Filterable` `#[select_columns("alias")]`.
3. **TUI-First Migration Manager & DDL Safety Linter** (`parsql-cli` + `parsql-migrations`) with `ratatui` v2 split-pane UI, offline DDL + live schema introspection (`parsql schema dump --from-migrations` / `check`), schema-qualified `diff`, JSON CI outputs (`--format json`, `parsql version --json`), `rustls` TLS, advisory locks, concurrent startup retries, and optional `parsql::migrations` (`migrations-async`) re-export.
4. **AI-Native Stdio MCP Server** (`parsql mcp` / `parsql-mcp`) exposing live schema context, DDL lint checks, read-only `EXPLAIN` (opt-in `--allow-analyze` / `--allow-url-override`), and `parsql` Rust code generation directly to coding agents.

---

## Supported Backends

| Feature Flag | Crate | Driver / Protocol | Highlights |
| --- | --- | --- | --- |
| `sqlite` / `sqlite-async` | `parsql-sqlite` | `rusqlite` (`?N`) | `prepare_cached`, `SqlitePragmas::hardened()`, `AsyncSqlitePool` (`tokio`), dynamic filters |
| `postgres` | `parsql-postgres` | `postgres` (`$N`) | Sync CRUD, transactions, `ON CONFLICT`, `RETURNING` |
| `tokio-postgres` | `parsql-tokio-postgres` | `tokio-postgres` (`$N`) | Async CRUD, `Filterable`, batch insert chunks |
| `deadpool-postgres` | `parsql-deadpool-postgres` | `deadpool-postgres` (`$N`) | Pooled async CRUD + `prepare_cached` + transactions |
| `scramdb` / `scramdb-pool` | `parsql-scramdb` | PostgreSQL v3 wire (`scramdb://`) | `rustls` TLS, `ensure_database`, `pool` submodule, `CREATE DATABASE ... CLONE`, `ANODE` vectors |
| `migrations-async` / `migrations-sqlite-async` | `parsql-migrations` | Async PG & Sync/Async SQLite | `AsyncMigrationRunner` (`PG` + `AsyncSqlitePool`), `adopt-sqlx`, `ScramDb` lint, offline DDL snapshot |
| `schema-check` / `schema-check-live` | `parsql-macros` | Opt-in build check | `PARSQL_SCHEMA_CHECK=snapshot` (offline JSON) or `live` (`DATABASE_URL` `PREPARE`) |

```toml
[dependencies]
# Pick any backend: sqlite, sqlite-async, postgres, tokio-postgres, deadpool-postgres, scramdb, scramdb-pool
# Optional codecs: uuid, chrono, json
parsql = { version = "0.6.1", features = ["tokio-postgres"] }
```

*(Multi-backend workspaces are Cargo feature-unification safe: use `parsql::sqlite::prelude::*`, `parsql::postgres::prelude::*`, or `parsql::scramdb::prelude::*`. Standalone by default — pairs optionally with [`clrinf-parsql`](https://github.com/brkmustu/clrinf) for guardrail & outbox workflows.)*

---

## Zero-Escape Compile-Time User/Tenant Isolation (`#[scope]` & `[scope.tables]`)

Cross-tenant data leaks usually pass type-checking and slip into production because a developer forgot `AND user_id = :user_id` or left a filter field as `Option<T>`. In `parsql 0.6.1`, row-level isolation is enforced by the Rust compiler:

1. **Project-wide policy in `parsql.toml` (`[scope.tables]`):**

```toml
[scope.tables]
vaults = "user_id"
memberships = ["tenant_id", "user_id"]
```

Every `SELECT`, `UPDATE`, and `DELETE` touching a protected table — whether via inline `sql_query!` / `sql_exec!` or derive macros (`Queryable`, `Updateable`, `Deletable`, `Filterable`) — **fails to compile** unless every required scope column appears in a top-level `WHERE` (or joined `ON`) clause, or is explicitly marked `unscoped` / `#[allow_unscoped]`:

```rust
use parsql::sqlite::prelude::*;

// Derive enforcement: #[where_clause] must reference `user_id`
#[derive(Deletable, SqlParams)]
#[table("vaults")]
#[scope("user_id")]
#[where_clause("id = :id AND user_id = :user_id")]
struct DeleteVault { id: i64, user_id: i64 }

// Inline SQL enforcement: compile-time check ignores comments, string literals, and FILTER (WHERE ...)
let q = sql_query!(scoped("user_id") "SELECT id FROM vaults WHERE id = :id AND user_id = :user_id" => i64, id, user_id);

// Intentional admin/TTL cleanup opt-out
let cleanup = sql_exec!(unscoped "DELETE FROM vaults WHERE expires_at < :now", now);
```

Missing `user_id` fails immediately during `cargo check` with a direct diagnostic:

```text
error: Table 'vaults' requires scope column 'user_id' (configured in parsql.toml [scope.tables]): reference 'user_id' in WHERE clause or mark the query `unscoped`
```

And on `#[derive(Filterable)]`, scoped columns cannot be wrapped in `Option<T>` or mapped to `is_null` / `is_not_null`, preventing runtime bypasses where a missing filter silently widens a query across tenants.

---

## Micro-CRUD & Dynamic Filters Example

```rust
use parsql::sqlite::prelude::*;

#[derive(FromRow, Debug)]
struct User {
    id: i64,
    name: String,
    email: String,
    active: bool,
}

#[derive(Insertable, SqlParams)]
#[table("users")]
#[returning("id")]
struct InsertUser {
    name: String,
    email: String,
    active: bool,
}

#[derive(Filterable, Default)]
#[table("users")]
#[result(User)]
#[order_by_allowed("id", "name")]
#[default_order_by("id ASC")]
struct UserFilter {
    #[filter(op = "ilike")]
    name: Option<String>,
    active: Option<bool>,
    #[sort]
    sort: Option<SortSpec>,
    #[paginate]
    page: Option<Pagination>,
}

fn demo(conn: &Connection) -> ParsqlResult<()> {
    let id: i64 = conn.insert_returning(&InsertUser {
        name: "Alice".into(),
        email: "alice@example.com".into(),
        active: true,
    })?;

    let active_users = conn.filter(&UserFilter {
        name: Some("%ali%".into()),
        active: Some(true),
        sort: Some(SortSpec::asc("name")),
        page: Some(Pagination::page(1, 20)),
    })?;
    let total = conn.count(&UserFilter { active: Some(true), ..Default::default() })?;
    let active_count: i64 = conn.fetch_scalar(&sql_query!(
        "SELECT COUNT(*) FROM users WHERE active = :active" => i64,
        active = true
    ))?;
    println!("Inserted #{id}, matched {} / {total} (scalar {active_count})", active_users.len());
    Ok(())
}
```

### v0.6.1 Query & Ergonomics Highlights

- **Type-Safe Keyset / Cursor Pagination (`Keyset<K>`, `CursorPage<T>`, `#[keyset(...)]`):** Derive `#[keyset(column = "id", direction = "desc")]` or composite `#[keyset(columns = "created_at, id", direction = "desc")]` on `#[derive(Filterable)]`, query `limit + 1` rows without an extra `COUNT(*)`, and build `CursorPage::from_fetched(rows, limit, |row| ...)`.
- **Multi-Row `insert_many_returning` & `fetch_scalars` / `tx_fetch_scalars`:** Batch `INSERT ... RETURNING` decoding full `FromRow` structs and fetch single-column `Vec<T>` lists without manual `select_all` closures across all 5 backends.
- **Pooled & Cached Clients:** Use `parsql::tokio_postgres::CachedClient` for `prepare_cached` statement reuse over `tokio_postgres::Client`, and `CrudOps` directly on `deadpool_postgres::Client` (`PoolClient`).

### ScramDB Branching & ANODE Vector Search

```rust
use parsql::scramdb::prelude::*;

async fn scramdb_demo() -> ParsqlResult<()> {
    let cfg = ScramDbConfig::from_url("scramdb://scramdb@localhost:5432/scramdb?sslmode=disable");
    let client = connect(&cfg).await?;

    create_anode_index(&client, "documents", "embedding", None, DistanceMetric::Cosine).await?;

    let q = VectorSearchQuery::new("documents", "embedding")
        .select_columns(&["id", "title"])
        .metric(DistanceMetric::Cosine)
        .limit(5);
    let matches: Vec<Doc> = vector_search(&client, &q, &[0.1, 0.8, 0.2]).await?;

    create_branch(&client, "feature_preview", "scramdb").await?;
    Ok(())
}
```

---

## Migration CLI & Interactive TUI v2

Install or run the unified CLI:

```bash
cargo install parsql-cli
# or from a local checkout:
# cargo install --path parsql-cli

parsql                                    # Launch Ratatui v2 TUI
parsql --profile dev migrate status       # Status with format, SHA-256 & lint summary
parsql migrate lint --strict              # Static DDL safety checks (DDL001-DDL009)
parsql migrate lint --format json --file migrations/001.up.sql
parsql migrate validate --format json     # JSON CI report (schema_version = 1)
parsql version --json                     # Machine-readable CLI version output
parsql migrate run                        # Apply pending migrations (Parsql / SQLx / Diesel)
parsql schema --json                      # Introspect PostgreSQL, ScramDB, or SQLite schema
parsql schema dump --from-migrations ./migrations -o parsql-schema.json # Generate offline snapshot from SQL DDL
parsql schema check -f parsql-schema.json # Fail CI if live DB drifted from snapshot
parsql schema check --format json         # JSON drift diagnostic output
```

---

## AI-Native MCP Server (`parsql mcp`)

Start the stdio MCP server (read-only + local migration scaffolding by default; pass `--allow-migrate` for `migration_apply`, `--allow-analyze` for `EXPLAIN ANALYZE`, and `--allow-url-override` for per-call `database_url` overrides — all disabled by default):

```bash
parsql mcp --config parsql.toml --profile dev
```

See [MCP Client Setup Guide](docs/mcp-setup.md) for Cursor, Claude Code, and Antigravity configuration snippets and the full list of 8 MCP tools and 3 MCP resources.

---

## Examples & Documentation

- [SQLite Example](examples/sqlite-example/src/main.rs)
- [PostgreSQL Sync Example](examples/postgres-example/src/main.rs)
- [Tokio PostgreSQL Example](examples/tokio-postgres-example/src/main.rs)
- [Deadpool PostgreSQL Example](examples/deadpool-postgres-example/src/main.rs)
- [ScramDB Example](examples/scramdb-example/src/main.rs)
- [v0.6.0 Architecture & Roadmap](docs/v0.6-redesign-plan.md)
- [MCP Setup Guide](docs/mcp-setup.md)

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
