//! # parsql-macros
//!
//! Feature-agnostic procedural macros for the `parsql` SQL toolkit.

use proc_macro::TokenStream;

#[cfg(test)]
mod compile_fail_tests;
mod crate_path;
mod deletable;
mod filterable;
mod from_row;
mod ident;
mod inline_sql;
mod insertable;
mod queryable;
mod schema_check;
mod scope_policy;
mod sql_enum;
mod sql_params;
mod tokenizer;
mod update_params;
mod updateable;

/// Derive macro for mapping unit enums to and from SQL text columns.
#[proc_macro_derive(SqlEnum, attributes(sql_enum))]
pub fn derive_sql_enum(input: TokenStream) -> TokenStream {
    sql_enum::derive_sql_enum_impl(input)
}

/// Derive macro for generating dialect-aware static `UPDATE` commands.
#[proc_macro_derive(
    Updateable,
    attributes(
        table,
        where_clause,
        update,
        update_expr,
        returning,
        result,
        column,
        version,
        coalesce,
        allow_full_table,
        allow_unscoped,
        scope
    )
)]
pub fn derive_updateable(input: TokenStream) -> TokenStream {
    updateable::derive_updateable_impl(input)
}

/// Derive macro for generating dialect-aware static `INSERT` commands and batch metadata.
#[proc_macro_derive(Insertable, attributes(table, returning, result, on_conflict, column))]
pub fn derive_insertable(input: TokenStream) -> TokenStream {
    insertable::derive_insertable_impl(input)
}

/// Derive macro for generating dialect-aware static `SELECT` queries.
#[proc_macro_derive(
    Queryable,
    attributes(
        table,
        result,
        where_clause,
        select,
        select_columns,
        join,
        group_by,
        order_by,
        having,
        limit,
        offset,
        distinct,
        column,
        allow_unscoped,
        scope
    )
)]
pub fn derive_queryable(input: TokenStream) -> TokenStream {
    queryable::derive_queryable_impl(input)
}

/// Derive macro for generating dialect-aware static `DELETE` commands.
#[proc_macro_derive(
    Deletable,
    attributes(
        table,
        where_clause,
        returning,
        result,
        column,
        allow_full_table,
        allow_unscoped,
        scope
    )
)]
pub fn derive_deletable(input: TokenStream) -> TokenStream {
    deletable::derive_deletable_impl(input)
}

/// Derive macro for binding SQLite query/command parameters (`SqlParams<dyn SqliteToSql>`).
#[proc_macro_derive(SqlParamsSqlite, attributes(where_clause, having, column, scope))]
pub fn derive_sql_params_sqlite(input: TokenStream) -> TokenStream {
    sql_params::derive_sql_params_sqlite_impl(input)
}

/// Derive macro for binding PostgreSQL query/command parameters (`SqlParams<dyn PgToSql + Sync>`).
#[proc_macro_derive(SqlParamsPostgres, attributes(where_clause, having, column, scope))]
pub fn derive_sql_params_postgres(input: TokenStream) -> TokenStream {
    sql_params::derive_sql_params_postgres_impl(input)
}

/// Derive macro for binding SQLite `UPDATE` parameters (`UpdateParams<dyn SqliteToSql + 'p>`).
#[proc_macro_derive(
    UpdateParamsSqlite,
    attributes(update, update_expr, where_clause, column, version, coalesce, scope)
)]
pub fn derive_update_params_sqlite(input: TokenStream) -> TokenStream {
    update_params::derive_update_params_sqlite_impl(input)
}

/// Derive macro for binding PostgreSQL `UPDATE` parameters (`UpdateParams<dyn PgToSql + Sync + 'p>`).
#[proc_macro_derive(
    UpdateParamsPostgres,
    attributes(update, update_expr, where_clause, column, version, coalesce, scope)
)]
pub fn derive_update_params_postgres(input: TokenStream) -> TokenStream {
    update_params::derive_update_params_postgres_impl(input)
}

/// Derive macro for mapping `rusqlite::Row` (`SqliteRow`) into a Rust struct.
#[proc_macro_derive(FromRowSqlite, attributes(column, from_row, table, schema_table))]
pub fn derive_from_row_sqlite(input: TokenStream) -> TokenStream {
    from_row::derive_from_row_sqlite_impl(input)
}

/// Derive macro for mapping `postgres::Row` / `tokio_postgres::Row` (`PgRow`) into a Rust struct.
#[proc_macro_derive(FromRowPostgres, attributes(column, from_row, table, schema_table))]
pub fn derive_from_row_postgres(input: TokenStream) -> TokenStream {
    from_row::derive_from_row_postgres_impl(input)
}

/// Derive macro for building dynamic SQLite queries (`DynamicQuery<Sqlite, dyn SqliteToSql>`).
#[proc_macro_derive(
    FilterableSqlite,
    attributes(
        table,
        result,
        select,
        select_columns,
        join,
        order_by_allowed,
        default_order_by,
        distinct,
        filter,
        sort,
        paginate,
        keyset,
        skip,
        column,
        allow_unscoped,
        scope
    )
)]
pub fn derive_filterable_sqlite(input: TokenStream) -> TokenStream {
    filterable::derive_filterable_sqlite_impl(input)
}

/// Derive macro for building dynamic PostgreSQL queries (`DynamicQuery<Postgres, dyn PgToSql + Sync>`).
#[proc_macro_derive(
    FilterablePostgres,
    attributes(
        table,
        result,
        select,
        select_columns,
        join,
        order_by_allowed,
        default_order_by,
        distinct,
        filter,
        sort,
        paginate,
        keyset,
        skip,
        column,
        allow_unscoped,
        scope
    )
)]
pub fn derive_filterable_postgres(input: TokenStream) -> TokenStream {
    filterable::derive_filterable_postgres_impl(input)
}

/// Inline compile-time-verified SQL query macro for SQLite (`SqlQuery<Sqlite>` + `SqlParams`).
#[proc_macro]
pub fn sql_query_sqlite(input: TokenStream) -> TokenStream {
    inline_sql::expand_inline_query_impl(input, true)
}

/// Inline compile-time-verified SQL query macro for PostgreSQL (`SqlQuery<Postgres>` + `SqlParams`).
#[proc_macro]
pub fn sql_query_postgres(input: TokenStream) -> TokenStream {
    inline_sql::expand_inline_query_impl(input, false)
}

/// Inline compile-time-verified SQL command macro for SQLite (`SqlCommand<Sqlite>` + `SqlParams`).
#[proc_macro]
pub fn sql_exec_sqlite(input: TokenStream) -> TokenStream {
    inline_sql::expand_inline_exec_impl(input, true)
}

/// Inline compile-time-verified SQL command macro for PostgreSQL (`SqlCommand<Postgres>` + `SqlParams`).
#[proc_macro]
pub fn sql_exec_postgres(input: TokenStream) -> TokenStream {
    inline_sql::expand_inline_exec_impl(input, false)
}
