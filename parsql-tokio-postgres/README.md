# parsql-tokio-postgres

Asynchronous PostgreSQL adapter (`tokio-postgres`) for [`parsql`](https://crates.io/crates/parsql) v0.6.1.

## Installation

```toml
[dependencies]
parsql = { version = "0.6.1", features = ["tokio-postgres"] }
tokio = { version = "1", features = ["full"] }
```

## Highlights

- Full async `CrudOps` + `transactional` (`insert_many_returning`, `fetch_scalars`, `tx_fetch_scalars`, `update_optimistic`, `update_returning`, `Keyset<K>` / `CursorPage<T>`).
- `CachedClient` wrapper over `tokio_postgres::Client` with internal `prepare_cached` statement caching.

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

async fn demo(client: &Client) -> ParsqlResult<()> {
    let user = client.fetch(&GetUser { id: 1 }).await?;
    println!("{user:?}");
    Ok(())
}
```

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/brkmustu/parsql/blob/master/LICENSE-APACHE) or [MIT license](https://github.com/brkmustu/parsql/blob/master/LICENSE-MIT) at your option.
