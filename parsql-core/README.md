# parsql-core

Core dialect-aware traits, error types, identifier validation, and zero-overhead dynamic query primitives for `parsql` v0.6.1.

## Highlights

- **Dialects:** `Postgres` (`$N` placeholders, native `ILIKE`) and `Sqlite` (`?N` placeholders, `LOWER(...) LIKE LOWER(...)`).
- **Static & Batch Traits:** `SqlQuery<D>`, `SqlCommand<D>`, `SqlInsert<D>`, `FromRow<Row>`, `SqlParams<Param>`, `UpdateParams<Param>`, and `build_insert_many_returning_sql`.
- **Dynamic Queries & Keyset Pagination:** `FilterOp`, `SortDirection`, whitelisted `SortSpec`, `Pagination`, `Keyset<K>`, `CursorPage<T>`, `SqlBuffer<D>`, `ConstSqlBuf::prefixed_columns_len`, and `DynamicQuery<D, Param>`.
- **SQL Injection Guard & Lexer:** Strict `validate_identifier` validation for table, schema, and `ORDER BY` column names plus zero-dependency `sql_lex` comment/quote/dollar-quote scanning.
- **Tracing:** Optional `tracing` feature (`trace_sql!`).

## Usage

Most applications should depend on the root [`parsql`](https://crates.io/crates/parsql) crate or a backend adapter (`parsql-sqlite`, `parsql-postgres`, `parsql-tokio-postgres`, `parsql-deadpool-postgres`, `parsql-scramdb`).

```toml
[dependencies]
parsql-core = "0.6.1"
```

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/brkmustu/parsql/blob/master/LICENSE-APACHE) or [MIT license](https://github.com/brkmustu/parsql/blob/master/LICENSE-MIT) at your option.
