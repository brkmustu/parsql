# parsql-sqlite

Synchronous and optional async SQLite adapter (`rusqlite` + `prepare_cached`) for [`parsql`](https://crates.io/crates/parsql) v0.6.1.

## Installation

```toml
[dependencies]
parsql = { version = "0.6.1", features = ["sqlite"] }
# Optional async wrapper (AsyncSqlitePool / AsyncCrudOps + SqlitePragmas::hardened()):
# parsql = { version = "0.6.1", features = ["sqlite-async"] }
# or directly:
# parsql-sqlite = { version = "0.6.1", features = ["tokio"] }
```

## Highlights

- `CrudOps` & `AsyncCrudOps`: `insert`, `insert_returning`, `insert_many`, `insert_many_returning`, `fetch`, `fetch_optional`, `fetch_all`, `fetch_scalar`, `fetch_scalar_opt`, `fetch_scalars`, `filter`, `count`, `exists`, plus `tx_*` helpers.
- Type-safe `#[keyset(...)]` / `Keyset<K>` / `CursorPage<T>` cursor pagination and compile-time `#[scope]` / `[scope.tables]` row isolation.

## Quick Example

```rust
use parsql::sqlite::prelude::*;

#[derive(FromRow, Debug)]
struct User {
    id: i64,
    name: String,
    active: bool,
}

#[derive(Insertable, SqlParams)]
#[table("users")]
#[returning("id")]
struct InsertUser {
    name: String,
    active: bool,
}

#[derive(Queryable, SqlParams)]
#[table("users")]
#[result(User)]
#[where_clause("id = :id")]
struct GetUser {
    id: i64,
}

#[derive(Filterable, Default)]
#[table("users")]
#[result(User)]
#[order_by_allowed("id", "name")]
struct UserFilter {
    #[filter(op = "ilike")]
    name: Option<String>,
    active: Option<bool>,
    #[sort]
    sort: Option<SortSpec>,
}

fn demo(conn: &Connection) -> ParsqlResult<()> {
    let id: i64 = conn.insert_returning(&InsertUser { name: "Alice".into(), active: true })?;
    let user = conn.fetch(&GetUser { id })?;
    let matches = conn.filter(&UserFilter { name: Some("%ali%".into()), ..Default::default() })?;
    let total = conn.count(&UserFilter { active: Some(true), ..Default::default() })?;
    println!("Fetched {user:?}, filtered {} / {total}", matches.len());
    Ok(())
}
```

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/brkmustu/parsql/blob/master/LICENSE-APACHE) or [MIT license](https://github.com/brkmustu/parsql/blob/master/LICENSE-MIT) at your option.
