# parsql-deadpool-postgres

Asynchronous connection-pooled PostgreSQL adapter (`deadpool-postgres` with `prepare_cached`) for [`parsql`](https://crates.io/crates/parsql) v0.6.1.

## Installation

```toml
[dependencies]
parsql = { version = "0.6.1", features = ["deadpool-postgres"] }
deadpool-postgres = "0.14"
tokio = { version = "1", features = ["full"] }
```

## Highlights

- Direct `CrudOps` support on both `deadpool_postgres::Pool` and checked-out `PoolClient` (`deadpool_postgres::Client`), plus `transactional` (`tx_*`).
- `insert_many_returning`, `fetch_scalars`, `tx_fetch_scalars`, `update_optimistic`, `update_returning`, and `Keyset<K>` / `CursorPage<T>` cursor pagination.

## Quick Example

```rust
use parsql::deadpool_postgres::prelude::*;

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

async fn demo(pool: &Pool) -> ParsqlResult<()> {
    let user = pool.fetch(&GetUser { id: 1 }).await?;
    println!("{user:?}");
    Ok(())
}
```

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/brkmustu/parsql/blob/master/LICENSE-APACHE) or [MIT license](https://github.com/brkmustu/parsql/blob/master/LICENSE-MIT) at your option.
