# parsql-postgres

Synchronous PostgreSQL adapter (`postgres` crate) for [`parsql`](https://crates.io/crates/parsql) v0.6.0.

## Installation

```toml
[dependencies]
parsql = { version = "0.6.0", features = ["postgres"] }
# or directly:
# parsql-postgres = "0.6.0"
```

## Features

- `CrudOps` methods: `insert`, `insert_returning`, `insert_many`, `update`, `delete`, `fetch`, `fetch_optional`, `fetch_all`, `filter`, `select`, `select_all`.
- Transactional support via `parsql::postgres::prelude::transactional`.
- Compile-time named parameters (`:id`, `:email`) automatically lowered to PostgreSQL `$N` placeholders.
- `ON CONFLICT` upserts and whitelisted dynamic `Filterable` sorting & pagination.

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

fn demo(client: &mut Client) -> Result<()> {
    let user = client.fetch(&GetUser { id: 1 })?;
    println!("{user:?}");
    Ok(())
}
```

## License

Licensed under either of [Apache License, Version 2.0](../LICENSE-APACHE) or [MIT license](../LICENSE-MIT) at your option.
