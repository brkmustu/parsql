# parsql-sqlite

Synchronous and optional async SQLite adapter (`rusqlite` + `prepare_cached`) for [`parsql`](https://crates.io/crates/parsql) v0.6.0.

## Installation

```toml
[dependencies]
parsql = { version = "0.6.0", features = ["sqlite"] }
# Optional async wrapper (AsyncSqlitePool / AsyncCrudOps + SqlitePragmas::hardened()):
# parsql = { version = "0.6.0", features = ["sqlite-async"] }
# or directly:
# parsql-sqlite = { version = "0.6.0", features = ["tokio"] }
```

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

Licensed under either of [Apache License, Version 2.0](../LICENSE-APACHE) or [MIT license](../LICENSE-MIT) at your option.
