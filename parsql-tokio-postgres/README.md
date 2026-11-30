# parsql-tokio-postgres

Asynchronous PostgreSQL adapter (`tokio-postgres`) for [`parsql`](https://crates.io/crates/parsql) v0.6.0.

## Installation

```toml
[dependencies]
parsql = { version = "0.6.0", features = ["tokio-postgres"] }
tokio = { version = "1", features = ["full"] }
```

## Quick Example

```rust
use parsql::tokio_postgres::prelude::*;

#[derive(FromRow, Debug)]
struct User {
    id: i64,
    email: String,
}

#[derive(Queryable, SqlParams)]
#[table("users")]
#[result(User)]
#[where_clause("id = :id")]
struct GetUser {
    id: i64,
}

async fn demo(client: &Client) -> Result<()> {
    let user = client.fetch(&GetUser { id: 1 }).await?;
    println!("{user:?}");
    Ok(())
}
```

## License

Licensed under either of [Apache License, Version 2.0](../LICENSE-APACHE) or [MIT license](../LICENSE-MIT) at your option.
