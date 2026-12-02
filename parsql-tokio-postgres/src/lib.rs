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
pub use transaction_ops::{with_transaction, with_transaction_with};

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
    pub use crate::transaction_ops::{with_transaction, with_transaction_with};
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

    #[test]
    fn test_tokio_postgres_with_transaction_and_borrowed_ctx_send() {
        #[derive(Debug)]
        #[allow(dead_code)]
        enum DomainErr {
            Db(ParsqlError),
            Rejected,
        }

        impl From<ParsqlError> for DomainErr {
            fn from(err: ParsqlError) -> Self {
                Self::Db(err)
            }
        }

        struct AppState {
            org: String,
        }

        struct ReqPayload {
            name: String,
        }

        fn assert_send<F: std::future::Future + Send>(_: F) {}

        async fn run_basic(client: &mut Client) -> std::result::Result<i64, DomainErr> {
            with_transaction(client, |tx| {
                Box::pin(async move {
                    let count: i64 = tx
                        .fetch_scalar(&sql_query!("SELECT COUNT(*) FROM users" => i64))
                        .await?;
                    if count < 0 {
                        return Err(DomainErr::Rejected);
                    }
                    Ok(count)
                })
            })
            .await
        }

        async fn run_borrowed(
            client: &mut Client,
            state: &AppState,
            user_id: &str,
            payload: &ReqPayload,
        ) -> std::result::Result<UserRow, DomainErr> {
            let local_tag = format!("tag-{user_id}");
            with_transaction_with(
                client,
                (state, local_tag.as_str(), payload),
                |tx, (state, tag, payload)| {
                    Box::pin(async move {
                        let _ = (state.org.as_str(), *tag);
                        let row: UserRow = transactional::tx_fetch(
                            tx,
                            &sql_query!(
                                "SELECT id, name FROM users WHERE name = :name" => UserRow,
                                name = payload.name.as_str()
                            ),
                        )
                        .await?;
                        let _ = transactional::tx_exec(
                            tx,
                            &sql_exec!(
                                "UPDATE users SET name = :name WHERE id = :id",
                                name = *tag,
                                id = row.id
                            ),
                        )
                        .await?;
                        if state.org.is_empty() {
                            return Err(DomainErr::Rejected);
                        }
                        Ok(row)
                    })
                },
            )
            .await
        }

        let _check = |client: &mut Client, state: &AppState, user_id: &str, payload: &ReqPayload| {
            assert_send(run_basic(client));
            assert_send(run_borrowed(client, state, user_id, payload));
        };
    }
}
