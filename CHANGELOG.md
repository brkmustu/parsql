# Changelog

All notable changes to the `parsql` workspace are documented in this file.

## [0.6.0] - 2026-11-30

### Added
- **Zero-Copy `<'a>` Parameter & Filter Lifetimes:** `SqlParams`, `UpdateParams`, `Filterable`, `CrudOps`, `transactional`, and inline SQL macros now accept `&'a str` / `&'a [T]` borrowed fields without `.to_string()` cloning.
- **Compile-Time Inline SQL (`sql_query!` & `sql_exec!`) + Scalar / Existence / Count Primitives:**
  - Added struct-free compile-time-verified `:param` inline macros (`sql_query!`, `sql_exec!`), `CrudOps::execute`, `fetch_scalar`, `fetch_scalar_opt`, `fetch_one_opt`, `fetch_exists`, and `Filterable` `CrudOps::count` / `CrudOps::exists` (`build_count_query` / `build_exists_query`) without requiring `FromRow` on the filter result type.
  - Added `IntoOwnedParam` in `parsql-core` plus `sql_query!(owned "...")` / `sql_exec!(owned "...")` and per-binding `owned` modifiers so `&str` / `&[u8]` / `Option<&str>` values move directly into `'static` queries (e.g., `AsyncSqlitePool::spawn_blocking`) without manual `.to_string()` boilerplate.
  - Type-inferred `fetch_scalar`, `fetch_scalar_opt`, `tx_fetch_scalar`, and `tx_fetch_scalar_opt` across all backends (`sqlite`, `postgres`, `tokio-postgres`, `deadpool-postgres`, `scramdb`, and `AsyncCrudOps`) decode `P::Result` directly without turbofish (`conn.fetch_scalar_opt(&sql_query!("..." => i64, ...))`).
- **Explicit & Aliased Column Projection (`Entity::COLUMNS`, `:cols(Entity)`, `:cols(alias.Entity)`, `#[select_columns]`):**
  - `#[derive(FromRow)]` generates `Entity::COLUMNS`, `Entity::COLUMN_NAMES`, and `HasColumns` (opt-out with `#[from_row(skip_columns)]`).
  - Added `const fn` helpers `ConstSqlBuf::prefixed_columns_len` and `ConstSqlBuf::push_prefixed_columns` in `parsql-core` to compute exact compile-time buffer lengths and format `{alias}."{col}"` lists (escaping embedded `"` as `""`) with zero `unsafe` and zero runtime overhead.
  - `sql_query!` and `sql_exec!` support both unaliased `:cols(Entity)` and aliased `:cols(alias.Entity)` / `:cols(alias.path::to::Entity)` projections, and `Queryable` / `Filterable` structs support `#[select_columns]` / `#[select_columns("alias")]`, eliminating residual `SELECT *` queries.
- **Positional Tuple `FromRow` (`1..=12` columns, `parsql-core`):**
  - Added opt-in `tokio-postgres` and `sqlite` features in `parsql-core` (enabled automatically by `parsql-postgres`, `parsql-tokio-postgres`, `parsql-deadpool-postgres`, `parsql-scramdb`, and `parsql-sqlite`) implementing `FromRow` for `(T0,)` through `(T0, ..., T11)` so ad-hoc multi-column queries work directly without temporary single-use structs.
- **Struct Field Transforms (`#[column(...)]`) & `#[derive(SqlEnum)]`:**
  - Added `#[column(json)]` (`serde_json` encode/decode), `#[column(bool_int)]` (`INTEGER 0/1` ↔ `bool` / `Option<bool>`), and `#[column(try_from = "...", parse = "...", into = "...")]` (with `Option<T>` support) across `FromRow`, `SqlParams`, and `UpdateParams`.
  - Added `#[derive(SqlEnum)]` & `#[column(sql_enum)]` for unit enums (`as_str`, `parse_sql`, `Display`, `FromStr`, `AsRef<str>`, `TryFrom<&str/String>`, `IntoOwnedParam`) with `#[sql_enum(rename_all = "...")]` (`snake_case` default) and per-variant `#[sql_enum(rename = "...")]`, working across `FromRow`, `Insertable`, `Updateable`, `SqlParams`, `sql_query!(owned ...)`, and snapshot `schema-check`.
- **Update, Upsert, Partial Update, Optimistic Locking & Typed `RETURNING`:**
  - Added `#[update_expr("...")]` on `Updateable` / `UpdateParams` (supports parameterless expressions like `retry_count = retry_count + 1` and `:param` placeholders) and `do_update_expr = "..."` on `#[on_conflict(...)]`.
  - Added Partial `Updateable` (`#[coalesce]` / `#[column(coalesce)]`) on `Option<T>` fields to emit `"col" = COALESCE($N, "col")` (or `?N`), preserving existing column values when `None`.
  - Added Optimistic Concurrency Locking (`#[version]` + `update_optimistic` / `tx_update_optimistic`): marking a field with `#[version]` on `Updateable` / `UpdateParams` automatically appends `SET "col" = "col" + 1` and `WHERE/AND "col" = $N` (or `?N`), mapping zero affected rows to `ParsqlError::Conflict`.
  - Added `#[returning("col1, col2")]` and optional `#[result(Ty)]` to `#[derive(Updateable)]` and `#[derive(Deletable)]` (and optional `#[result(Ty)]` to `#[derive(Insertable)]`), emitting `impl SqlQuery<Postgres>` and `impl SqlQuery<Sqlite>` alongside `SqlCommand`, plus `update_returning` (`ParsqlError::NotFound` on zero rows) and `update_returning_opt` (`Ok(None)` on zero rows) across `CrudOps`, crate roots, `prelude` modules, `transactional` (`tx_update_returning` / `tx_update_returning_opt`), and `AsyncCrudOps` / `AsyncSqlitePool`.
- **Opt-In 3-Mode Compile-Time Schema Verification (`schema-check` / `schema-check-live`):**
  - `off` (default, zero extra dependencies or overhead),
  - `snapshot` (`PARSQL_SCHEMA_CHECK=snapshot` validates tables, columns, `FROM`/`JOIN` table aliases, `ON`/`WHERE`/`ORDER BY`/`GROUP BY` column references, `RETURNING` projections on `INSERT`/`UPDATE`/`DELETE`, `#[update_expr]` LHS columns, `ON CONFLICT (...) DO UPDATE SET`, nullability, tuple `FromRow`, and SQL↔Rust type compatibility against a versioned `parsql-schema.json` using Cargo-tracked `include_bytes!`, offline/CI/rust-analyzer safe),
  - `live` (`PARSQL_SCHEMA_CHECK=live` with `schema-check-sqlite` / `schema-check-postgres` / `schema-check-live` validates full `JOIN`/`CTE`/expression queries directly against `DATABASE_URL` via `prepare`).
- **Optional Async SQLite & Pragmas (`sqlite-async` / `parsql-sqlite` `tokio` feature):**
  - Added `AsyncSqlitePool` / `AsyncSqliteConn` and `AsyncCrudOps` backed by `tokio::task::spawn_blocking` and `transaction(...)`.
  - Added `SqlitePragmas::hardened()` (`WAL`, `NORMAL`, `foreign_keys = ON`, `busy_timeout = 5000`, `secure_delete = ON`, `temp_store = MEMORY`), `AsyncSqlitePool::open_with_pragmas`, `open_in_memory_with_pragmas`, and `batch_execute`.
- **Portable Error Classification (`DbErrorKind`):**
  - Added `DbErrorKind`, `ParsqlError::Constraint`, `Conflict`, `Serialization`, helper predicates (`is_unique_violation`, `is_conflict`, `is_retryable`, `kind()`, `sqlstate()`, `constraint()`), `ParsqlError::from_pg_sqlstate`, and `ParsqlError::require_affected`.
- **Codec Feature Forwarding (`uuid`, `chrono`, `json`):**
  - Added opt-in feature forwarding on `parsql`, `parsql-postgres`, `parsql-tokio-postgres`, `parsql-deadpool-postgres`, and `parsql-scramdb`.
- **`parsql-core`:**
  - Unified dialect-safe core traits (`SqlQuery<D>`, `SqlCommand<D>`, `SqlInsert<D>`, `DynamicQuery<D, Param>`, `FromRow<Row>`, `SqlParams<Param>`, `UpdateParams<Param>`), dynamic filter/sort/pagination builder (`FilterOp`, `SortSpec`, `Pagination`, `SqlBuffer`, `ConstSqlBuf`), injection-safe identifier validation, `ParsqlError`, and `trace_sql!`.
- **`parsql-scramdb`:**
  - First-class asynchronous ScramDB adapter supporting `scramdb://` URIs, `rustls` TLS (`disable` / `prefer` / `require` / `verify-ca` / `verify-full`), optional `deadpool-postgres` pooling (`pool` feature, with `PoolCrudOps`, `PoolTransaction`, `pool_transactional`, and `parsql_scramdb::pool::*`), `ScramDbConfig` pool tuning (`.max_pool_size`, `.wait_timeout`, `.create_timeout`, `.recycle_timeout`, `.statement_cache_capacity(0)`), `target_dbname()`, `with_dbname_override()`, `ensure_database` / `ensure_database_with_maintenance_db`, copy-on-write & PITR branching (`create_branch`, `create_branch_at`, `drop_branch`), and pgvector/`ANODE` similarity search (`create_anode_index`, `VectorSearchQuery`, `vector_search`).
- **`parsql-migrations`:**
  - Unified `MigrationEngine`, multi-format loader (`Parsql`, `Sqlx`, `Diesel`), `-- parsql:no-transaction` directive, lightweight lexical DDL safety linter (`DDL001`–`DDL009` + `LintDialect::ScramDb` `SCRAM001`–`SCRAM003`, `MigrationEngine::lint_since`), PostgreSQL/ScramDB/SQLite schema introspector (with `pg_indexes` fallback), offline DDL-to-snapshot generation (`introspect_from_migrations`, `parse_ddl_schema`, `parse_ddl_schemas`), `DatabaseSchema::schema_version` + `DatabaseSchema::diff` / `SchemaDiff`, `rustls` TLS connector, advisory locking, pure-Rust SHA-256 checksum enforcement, `_sqlx_migrations` → `parsql_migrations` adoption bridge (`adopt_sqlx`, `adopt_sqlx_sqlite_pool`), `SqlFileMigration::embedded` / `with_down_sql`, `AsyncMigrationRunner` (PostgreSQL + `migrations-sqlite-async` SQLite/`AsyncSqlitePool` with concurrent startup contention/race resilience), root `parsql::migrations` re-export, and opt-in features `migrations`, `migrations-sqlite`, `migrations-sqlite-async`, `migrations-postgres`, `migrations-async`, `migrations-pool`, `migrations-tls`.
- **`parsql-cli`:**
  - Upgraded Ratatui TUI v2 (non-blocking worker thread, split-pane UP/DOWN SQL preview, Schema Browser, DDL Lint Report, Output Log, busy spinner), environment `[profiles.*]` (`--profile` / `PARSQL_PROFILE`), `parsql migrate lint [--strict] [--dir <DIR>] [--since <VERSION>] [--dialect scramdb]`, `parsql migrate adopt-sqlx`, `parsql schema [--json]`, `parsql schema dump [-o parsql-schema.json] [--from-migrations] [--dialect ...]`, `parsql schema check [-f parsql-schema.json] [--from-migrations] [--dialect ...]`, and `parsql mcp`.
- **`parsql-mcp`:**
  - Read-only-by-default stdio JSON-RPC 2.0 MCP server exposing 8 tools (`inspect_schema`, `migration_status`, `migration_lint`, `migration_create`, `migration_dry_run`, opt-in `migration_apply`, `generate_parsql_code`, `explain_query`) and 3 resources (`parsql://schema`, `parsql://migrations/status`, `parsql://config`).
- **Local Registry Publishing Tooling:**
  - Added `scripts/publish-local-registry.py` to stage and publish all 11 workspace crates to `~/.cargo/local-registry` with workspace inheritance resolution.

### Changed (Breaking)
- Renamed the prelude error alias from `Result<T>` to `ParsqlResult<T>` across all backend `prelude` modules so `std::result::Result` and `anyhow::Result` are never shadowed.
- Switched `SqlParams::params` and `UpdateParams::params` to return `ParsqlResult<Params<'_, Param>>` (zero heap allocation up to 16 parameters via `Params::Empty` / `N1`..`N16`, `Params::Heap` above 16, `Params::Owned` when serialized via `#[column(json / into)]`), and added `ParamBatch` + `write_params(&self, out: &mut ParamBatch<'_, Param>)`.
- Added `build_count_query` and `build_exists_query` to `DynamicQuery<D, Param>`.
- Replaced legacy `get` / `get_all` / `tx_get` / `tx_get_all` methods with `fetch`, `fetch_optional`, `fetch_all`, `select`, `select_all`, and `filter` (`CrudOps` / `transactional`).
- Replaced legacy `$` and `?` placeholders in `#[where_clause(...)]` / `#[having(...)]` with named `:param` placeholders verified at compile time.
- Made `parsql` feature-unification safe across single-backend (`parsql::prelude::*`) and multi-backend (`parsql::<backend>::prelude::*`) workspaces.
- Removed `regex` from `parsql-macros` in favor of a single-pass tokenizer, upgraded `parsql-macros` to `syn` 3, deduplicated `webpki-roots` (`1.0`), added optional `#[from_row(by_index)]` positional decoding, trimmed unused direct dependencies from `parsql-cli`, and tuned `[profile.release]` (`lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`).

### Fixed & Hardened
- **Full Derive & Inline Macro Scope Hygiene (`parsql-macros` + `parsql::__private` + `parsql-scramdb`):**
  - Added a zero-dependency `Cargo.toml` / crate-identity resolver (`crate_path.rs`) so all derive macros (`FromRow`, `SqlEnum`, `Insertable`, `Queryable`, `Updateable`, `Deletable`, `SqlParams`, `UpdateParams`, `Filterable`) and inline SQL macros (`sql_query!`, `sql_exec!`) resolve `parsql_core`, `PgRow`, `PgToSql`, `SqliteRow`, and `SqliteToSql` via explicit crate paths without requiring `use parsql::prelude::*;` or importing `PgRow`/`SqliteRow`/`parsql_core` into module scope.
  - Added `parsql::__private` re-exports for unified `parsql` crate consumers, re-exported all derive and inline macros at `parsql-scramdb` root (`parsql::scramdb::*`), and routed multi-backend `parsql::prelude::{sql_query_*, sql_exec_*}` through hygienic backend wrappers.
- **Clean `Cargo.lock` for `uuid` / `chrono` / `json` Features:**
  - Simplified root `parsql/Cargo.toml` and `parsql-scramdb/Cargo.toml` feature forwarding so enabling `uuid`, `chrono`, or `json` with `scramdb-pool` (or `tokio-postgres` / `deadpool-postgres`) activates `tokio-postgres/with-*` directly without pulling unused `parsql-postgres` or synchronous `postgres` entries into downstream `Cargo.lock` files.
- **`Infallible` `FromRow` Transform Warning Fix:**
  - Added `#[allow(unreachable_code)]` inside `FromRow` `parse` / `try_from` decoders so `Infallible` converters compile cleanly under `-D warnings`.
- **Offline Schema Check v2 Hardening (`parsql-macros/src/schema_check.rs`):**
  - Added quote- and parenthesis-aware top-level SQL keyword/comma scanning, `DELETE ... USING` support, `ORDER BY CASE WHEN ...` and projection `AS <alias>` ordering support, correlated `EXISTS(...)` / `UPDATE ... SET col = (SELECT ...)` validation, SQLite implicit `rowid` / `_rowid_` / `oid` acceptance, and tuple `FromRow` column nullability & type compatibility checks.
- **Migrations & DDL Parser Hardening (`parsql-migrations`):**
  - Fixed `migrations-pool` / `tokio-postgres` feature-gate (`From<tokio_postgres::Error>` when `postgres` feature is disabled).
  - Switched PostgreSQL/ScramDB migration advisory locks (`async_runner.rs` & `postgres_simple.rs`) to bare integer literals (`SELECT pg_advisory_lock(12345)`) with `0A000`/`42883` fallback for ScramDB compatibility, and added bounded backoff retries for transient catalog/serialization contention (`40001`, `40P01`, `55P03`, `pg_type_typname_nsp_index`, `pg_class_relname_nsp_index`) and checksum-verified resolution of concurrent migration version races (`23505`).
  - Replaced the external `sha2` crate in `parsql-migrations` with a verified pure-Rust FIPS 180-4 SHA-256 implementation (`sha2 0.11` dependency eliminated).
  - Hardened offline DDL parser (`ddl_schema.rs`) to skip `ALTER TABLE ... DROP CONSTRAINT` cleanly without disturbing table columns.
  - Backticked technical identifiers (`PostgreSQL`, `SQLite`) in `parsql-migrations/src/tls.rs` and `parsql-migrations/src/async_runner.rs` so `cargo clippy -p parsql --all-targets --all-features -- -D warnings` passes cleanly with `migrations-tls`.
