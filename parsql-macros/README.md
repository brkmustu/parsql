# parsql-macros

Procedural derive macros for the [`parsql`](https://crates.io/crates/parsql) v0.6.1 SQL toolkit.

## Macros

- `Queryable` — Static `SELECT` generation (`#[table("...")]`, `#[select("...")]`, `#[select_columns]` / `#[select_columns("alias")]`, `#[where_clause("... = :param")]`, `#[group_by("...")]`, `#[having("...")]`, `#[order_by("...")]`, `#[limit(...)]`, `#[offset(...)]`, `#[result(...)]`).
- `Insertable` — Static `INSERT` generation with optional `#[returning("id")]`, `#[on_conflict("email", do_update = "...", do_update_expr = "...")]` / `do_nothing`, and `SqlInsert` batch support.
- `Updateable` — Static `UPDATE` generation (`#[update("col1, col2")]`, repeatable `#[update_expr("retry_count = retry_count + 1")]`, `#[coalesce]`, `#[version]` optimistic locking, `#[where_clause("id = :id")]`, `#[allow_full_table]` safe-mutation opt-in).
- `Deletable` — Static `DELETE` generation (`#[where_clause("id = :id")]`, `#[allow_full_table]` safe-mutation opt-in).
- `FromRow` / `FromRowSqlite` / `FromRowPostgres` & `SqlEnum` — Row-to-struct mapping + `Entity::COLUMNS` / `HasColumns` (`#[column("...")]`, `#[column(json)]`, `#[column(bool_int)]`, `#[column(sql_enum)]`, `#[column(try_from = "String", parse = "...", into = "...")]`, `#[from_row(by_index, skip_columns)]`).
- `#[scope]` / `#[allow_unscoped]` & `parsql.toml [scope.tables]` — Zero-escape compile-time tenant/user isolation across `Queryable`, `Updateable`, `Deletable`, `Filterable`, and inline `sql_query!` (`scoped(...)` / `unscoped`).
- `SqlParams` / `SqlParamsSqlite` / `SqlParamsPostgres` — Compile-time `:param` parameter binding with zero-copy `<'a>` lifetimes.
- `UpdateParams` / `UpdateParamsSqlite` / `UpdateParamsPostgres` — Update + `update_expr` + `WHERE` parameter binding with `<'a>` lifetimes.
- `Filterable` / `FilterableSqlite` / `FilterablePostgres` — Runtime `Option<T>` predicates (`eq`, `ilike`, `in`, `is_null`), `<'a>` borrowed fields, `#[select_columns]` / `#[select_columns("alias")]`, `count` / `exists` queries, `#[keyset(...)]` cursor pagination, whitelisted `#[order_by_allowed(...)]`, `#[sort]`, `#[paginate]`, and `#[join(...)]`.
- `sql_query!` & `sql_exec!` (`sql_query_sqlite!`, `sql_query_postgres!`, `sql_exec_sqlite!`, `sql_exec_postgres!`) — Lightweight inline compile-time `:param`, `:cols(Entity)`, `scoped(...)`, `unscoped`, and `owned` queries/commands without boilerplate structs.
- Optional **`schema-check` / `schema-check-live`** features: opt-in compile-time schema validation driven by `PARSQL_SCHEMA_CHECK=off|snapshot|live`.

## Usage

Prefer importing macros via the backend crate preludes (`parsql::sqlite::prelude::*`, `parsql::postgres::prelude::*`, `parsql::scramdb::prelude::*`).

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/brkmustu/parsql/blob/master/LICENSE-APACHE) or [MIT license](https://github.com/brkmustu/parsql/blob/master/LICENSE-MIT) at your option.
