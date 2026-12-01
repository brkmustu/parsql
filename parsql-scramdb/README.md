# parsql-scramdb

Asynchronous **ScramDB** adapter (`scramdb://`, PostgreSQL v3 wire protocol, `rustls` TLS, optional `deadpool-postgres` pool, zero-copy/PITR database branching, and `ANODE` vector similarity search) for [`parsql`](https://crates.io/crates/parsql) v0.6.1.

## Installation

```toml
[dependencies]
parsql = { version = "0.6.1", features = ["scramdb"] }
# Optional pooling: features = ["scramdb-pool"]
```

## Features

- **`scramdb://` URI, `ScramDbConfig` & TLS (`rustls`):** `ScramDbConfig::from_url("scramdb://scramdb@localhost:5432/scramdb?sslmode=prefer")` with pool tuning (`.max_pool_size`, `.wait_timeout`, `.statement_cache_capacity(0)`), `ensure_database`, `connect`, `connect_url`, and optional `create_pool` (`pool` feature, re-exporting `Pool`, `PoolCrudOps`, and `pool_transactional` directly in `parsql_scramdb::prelude`).
- **CRUD, Transactions & Dynamic Filters:** Full `parsql-tokio-postgres` / `parsql-core` macro & query surface (`Insertable`, `Queryable`, `Updateable`, `Deletable`, `Filterable`, `insert_many_returning`, `fetch_scalars`, `tx_fetch_scalars`, `Keyset<K>` / `CursorPage<T>`, `transactional`).
- **Database Branching:** `create_branch`, `create_branch_at` (PITR), `drop_branch`, `drop_branch_if_exists`, plus `.branch("dev")` connection routing.
- **ANODE Vector Search:** `DistanceMetric::{L2, InnerProduct, Cosine}`, `create_anode_index`, `VectorSearchQuery`, and `vector_search`.

## Quick Example

```rust
use parsql::scramdb::prelude::*;

async fn run(client: &Client) -> ParsqlResult<()> {
    create_anode_index(client, "docs", "embedding", None, DistanceMetric::Cosine).await?;
    create_branch(client, "preview", "scramdb").await?;
    Ok(())
}
```

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/brkmustu/parsql/blob/master/LICENSE-APACHE) or [MIT license](https://github.com/brkmustu/parsql/blob/master/LICENSE-MIT) at your option.
