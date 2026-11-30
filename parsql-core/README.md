# parsql-core

Core dialect-aware traits, error types, identifier validation, and zero-overhead dynamic query primitives for `parsql` v0.6.0.

## Highlights

- **Dialects:** `Postgres` (`$N` placeholders, native `ILIKE`) and `Sqlite` (`?N` placeholders, `LOWER(...) LIKE LOWER(...)`).
- **Static Traits:** `SqlQuery<D>`, `SqlCommand<D>`, `SqlInsert<D>`, `FromRow<Row>`, `SqlParams<Param>`, `UpdateParams<Param>`.
- **Dynamic Queries:** `FilterOp`, `SortDirection`, whitelisted `SortSpec`, `Pagination`, `SqlBuffer<D>`, and `DynamicQuery<D, Param>`.
- **SQL Injection Guard:** Strict `validate_identifier` validation for table, schema, and `ORDER BY` column names.
- **Tracing:** Optional `tracing` feature (`trace_sql!`).

## Usage

Most applications should depend on the root [`parsql`](https://crates.io/crates/parsql) crate or a backend adapter (`parsql-sqlite`, `parsql-postgres`, `parsql-tokio-postgres`, `parsql-deadpool-postgres`, `parsql-scramdb`).

```toml
[dependencies]
parsql-core = "0.6.0"
```

## License

Licensed under either of [Apache License, Version 2.0](../LICENSE-APACHE) or [MIT license](../LICENSE-MIT) at your option.
