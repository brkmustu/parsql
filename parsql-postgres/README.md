# parsql-postgres

Synchronous PostgreSQL adapter (`postgres` crate) for [`parsql`](https://crates.io/crates/parsql) v0.6.1.

## Installation

```toml
[dependencies]
parsql = { version = "0.6.1", features = ["postgres"] }
# or directly:
# parsql-postgres = "0.6.1"
```

## Features

- `CrudOps` methods: `insert`, `insert_returning`, `insert_many`, `insert_many_returning`, `update`, `update_optimistic`, `update_returning`, `delete`, `fetch`, `fetch_optional`, `fetch_all`, `fetch_scalar`, `fetch_scalar_opt`, `fetch_scalars`, `fetch_one_opt`, `fetch_exists`, `filter`, `count`, `exists`, `select`, `select_all`.
- Transactional support via `parsql::postgres::prelude::transactional` (`tx_insert_many_returning`, `tx_fetch_scalars`, `tx_update_optimistic`, `tx_update_returning`, etc.).
- Compile-time named parameters (`:id`, `:email`) automatically lowered to PostgreSQL `$N` placeholders, plus `#[scope]` compile-time tenant isolation.
- `ON CONFLICT` upserts, whitelisted dynamic `Filterable` sorting/pagination, and `Keyset<K>` / `CursorPage<T>` cursor pagination.

## Quick Example

```rust
use parsql::postgres::prelude::*;

#[derive(FromRow, Debug)]
struct User {
    id: i32,
    email: String,
}

#[derive(Queryable, SqlParams)]
#[table("users")]
#[result(User)]
#[where_clause("id = :id")]
struct GetUser {
    id: i32,
}

fn demo(client: &mut Client) -> ParsqlResult<()> {
    let user = client.fetch(&GetUser { id: 1 })?;
    println!("{user:?}");
    Ok(())
}
```

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/brkmustu/parsql/blob/master/LICENSE-APACHE) or [MIT license](https://github.com/brkmustu/parsql/blob/master/LICENSE-MIT) at your option.
