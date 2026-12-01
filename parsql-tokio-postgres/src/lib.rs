//! # parsql-tokio-postgres
//!
//! Asynchronous PostgreSQL integration for `parsql` using `tokio-postgres`.

pub mod cached;
pub mod crud_ops;
pub mod macros;
pub mod traits;
pub mod transaction_ops;

pub use cached::CachedClient;
pub use parsql_core;
#[doc(hidden)]
pub mod __private {
    pub use parsql_macros;
}
pub use tokio_postgres::types::ToSql as PgToSql;
pub use tokio_postgres::{Client, NoTls, Row as PgRow, Transaction};

pub use crud_ops::{
    count, delete, exec, exists, fetch, fetch_all, fetch_exists, fetch_one_opt, fetch_optional,
    fetch_scalar, fetch_scalar_opt, fetch_scalars, filter, insert, insert_many,
    insert_many_returning, insert_returning, select, select_all, update, update_optimistic,
    update_returning, update_returning_opt,
};
pub use macros::*;
pub use transaction_ops as transactional;

/// Convenient asynchronous `tokio-postgres` prelude exporting core traits, macros, and row/param aliases.
pub mod prelude {
    pub use crate::cached::CachedClient;
    pub use crate::crud_ops::{
        count, delete, exec, exists, fetch, fetch_all, fetch_exists, fetch_one_opt,
        fetch_optional, fetch_scalar, fetch_scalar_opt, fetch_scalars, filter, insert, insert_many,
        insert_many_returning, insert_returning, select, select_all, update, update_optimistic,
        update_returning, update_returning_opt,
    };
    pub use crate::macros::*;
    pub use crate::traits::{
        CrudOps, DbErrorKind, DynamicQuery, FromRow, ParamBatch, ParamRefs, Params, ParsqlError,
        ParsqlResult, Postgres, SqlCommand, SqlInsert, SqlParams, SqlQuery, UpdateParams,
    };
    pub use crate::transactional;
    pub use crate::{Client, NoTls, PgRow, PgToSql, Transaction};
    pub use parsql_core;
    pub use parsql_core::prelude::*;
}

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    #[derive(FromRow)]
    #[allow(dead_code)]
    struct UserRow {
        id: i64,
        name: String,
    }

    #[derive(Queryable, SqlParams)]
    #[table("users")]
    #[result(UserRow)]
    #[where_clause("id = :id")]
    struct GetUser {
        id: i64,
    }

    #[derive(Filterable, Default)]
    #[table("users")]
    #[result(UserRow)]
    #[order_by_allowed("id")]
    struct UserFilter {
        #[filter(op = "ilike")]
        name: Option<String>,
        #[sort]
        sort: Option<SortSpec>,
    }

    #[test]
    fn test_tokio_postgres_sql_generation() {
        assert_eq!(
            <GetUser as SqlQuery<Postgres>>::SQL,
            "SELECT * FROM \"users\" WHERE id = $1"
        );
        let q = UserFilter {
            name: Some("%ali%".into()),
            sort: Some(SortSpec::asc("id")),
        };
        let (sql, params) = q.build_query().unwrap();
        assert_eq!(
            sql,
            "SELECT * FROM \"users\" WHERE \"name\" ILIKE $1 ORDER BY \"id\" ASC"
        );
        assert_eq!(params.len(), 1);
    }

    #[derive(Updateable, UpdateParams)]
    #[table("users")]
    #[update("name")]
    #[where_clause("id = :id")]
    #[returning("id, name")]
    #[result(UserRow)]
    struct UpdateUserReturning<'a> {
        id: i64,
        name: &'a str,
    }

    #[derive(Deletable, SqlParams)]
    #[table("users")]
    #[where_clause("id = :id")]
    #[returning("id, name")]
    #[result((i64, String))]
    struct DeleteUserReturning {
        id: i64,
    }

    #[test]
    fn test_tokio_postgres_returning_macros_and_send_futures() {
        assert_eq!(
            <UpdateUserReturning<'_> as SqlQuery<Postgres>>::SQL,
            "UPDATE \"users\" SET \"name\" = $1 WHERE id = $2 RETURNING \"id\", \"name\""
        );
        assert_eq!(
            <DeleteUserReturning as SqlQuery<Postgres>>::SQL,
            "DELETE FROM \"users\" WHERE id = $1 RETURNING \"id\", \"name\""
        );

        fn assert_send<F: std::future::Future + Send>(_: F) {}

        async fn one_step_ops(client: &Client, tx: &Transaction<'_>) -> ParsqlResult<()> {
            let _: UserRow = fetch(
                client,
                &sql_query!("SELECT id, name FROM users WHERE id = :id" => UserRow, id = 1i64),
            )
            .await?;
            let _: u64 = exec(
                client,
                &sql_exec!("DELETE FROM users WHERE id = :id", id = 1i64),
            )
            .await?;
            let _: UserRow = update_returning(
                client,
                &UpdateUserReturning {
                    id: 1,
                    name: "alice",
                },
            )
            .await?;
            let _: Option<UserRow> = update_returning_opt(
                client,
                &UpdateUserReturning {
                    id: 1,
                    name: "bob",
                },
            )
            .await?;
            let _: Option<(i64, String)> = fetch_optional(client, &DeleteUserReturning { id: 1 }).await?;
            let _: UserRow = transactional::tx_update_returning(
                tx,
                &UpdateUserReturning {
                    id: 1,
                    name: "carol",
                },
            )
            .await?;
            let _: Option<UserRow> = transactional::tx_update_returning_opt(
                tx,
                &UpdateUserReturning {
                    id: 1,
                    name: "dave",
                },
            )
            .await?;
            Ok(())
        }

        let _check = |client: &Client, tx: &Transaction<'_>| {
            assert_send(one_step_ops(client, tx));
        };
    }
}
