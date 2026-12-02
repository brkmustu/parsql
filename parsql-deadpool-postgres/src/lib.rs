//! # parsql-deadpool-postgres
//!
//! Asynchronous PostgreSQL connection pool integration for `parsql` using `deadpool-postgres`.

pub mod crud_ops;
pub mod macros;
pub mod traits;
pub mod transaction_ops;

pub use deadpool_postgres::{Client as PoolClient, Pool, PoolError, Transaction};
pub use parsql_core;
#[doc(hidden)]
pub mod __private {
    pub use parsql_macros;
}
pub use tokio_postgres::types::ToSql as PgToSql;
pub use tokio_postgres::{NoTls, Row as PgRow};

pub use crud_ops::{
    count, delete, exec, exists, fetch, fetch_all, fetch_exists, fetch_one_opt, fetch_optional,
    fetch_scalar, fetch_scalar_opt, fetch_scalars, filter, insert, insert_many,
    insert_many_returning, insert_returning, select, select_all, update, update_optimistic,
    update_returning, update_returning_opt,
};
pub use macros::*;
pub use transaction_ops as transactional;
pub use transaction_ops::{with_transaction, with_transaction_with};

/// Convenient `deadpool-postgres` prelude exporting core traits, macros, and row/param aliases.
pub mod prelude {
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
    pub use crate::{NoTls, PgRow, PgToSql, Pool, PoolClient, PoolError, Transaction};
    pub use parsql_core;
    pub use parsql_core::prelude::*;
}

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    #[derive(FromRow)]
    #[allow(dead_code)]
    struct PoolUser {
        id: i64,
        email: String,
    }

    #[derive(Insertable, SqlParams)]
    #[table("users")]
    #[on_conflict("email", do_nothing)]
    struct InsertIgnoreUser {
        email: String,
    }

    #[derive(Filterable, Default)]
    #[table("users")]
    #[result(PoolUser)]
    #[order_by_allowed("id", "email")]
    struct PoolFilter {
        #[filter(op = "eq")]
        email: Option<String>,
        #[sort]
        sort: Option<SortSpec>,
    }

    #[test]
    fn test_deadpool_postgres_sql_generation() {
        assert_eq!(
            <InsertIgnoreUser as SqlCommand<Postgres>>::SQL,
            "INSERT INTO \"users\" (\"email\") VALUES ($1) ON CONFLICT (\"email\") DO NOTHING"
        );
        let f = PoolFilter {
            email: Some("a@b.com".into()),
            sort: Some(SortSpec::desc("email")),
        };
        let (sql, params) = f.build_query().unwrap();
        assert_eq!(
            sql,
            "SELECT * FROM \"users\" WHERE \"email\" = $1 ORDER BY \"email\" DESC"
        );
        assert_eq!(params.len(), 1);
    }

    #[derive(Updateable, UpdateParams)]
    #[table("users")]
    #[update("email")]
    #[where_clause("id = :id")]
    #[returning("id, email")]
    #[result(PoolUser)]
    struct UpdatePoolUserReturning<'a> {
        id: i64,
        email: &'a str,
    }

    #[test]
    fn test_deadpool_update_returning_and_send_futures() {
        assert_eq!(
            <UpdatePoolUserReturning<'_> as SqlQuery<Postgres>>::SQL,
            "UPDATE \"users\" SET \"email\" = $1 WHERE id = $2 RETURNING \"id\", \"email\""
        );

        fn assert_send<F: std::future::Future + Send>(_: F) {}

        async fn one_step_pool(pool: &Pool, tx: &Transaction<'_>) -> ParsqlResult<()> {
            let _: PoolUser = fetch(
                pool,
                &sql_query!("SELECT id, email FROM users WHERE id = :id" => PoolUser, id = 1i64),
            )
            .await?;
            let _: u64 = exec(
                pool,
                &sql_exec!("DELETE FROM users WHERE id = :id", id = 1i64),
            )
            .await?;
            let _: PoolUser = update_returning(
                pool,
                &UpdatePoolUserReturning {
                    id: 1,
                    email: "a@b.com",
                },
            )
            .await?;
            let _: Option<PoolUser> = update_returning_opt(
                pool,
                &UpdatePoolUserReturning {
                    id: 1,
                    email: "b@c.com",
                },
            )
            .await?;
            let _: PoolUser = transactional::tx_update_returning(
                tx,
                &UpdatePoolUserReturning {
                    id: 1,
                    email: "c@d.com",
                },
            )
            .await?;
            let _: Option<PoolUser> = transactional::tx_update_returning_opt(
                tx,
                &UpdatePoolUserReturning {
                    id: 1,
                    email: "d@e.com",
                },
            )
            .await?;
            Ok(())
        }

        let _check = |pool: &Pool, client: &PoolClient, tx: &Transaction<'_>| {
            assert_send(one_step_pool(pool, tx));
            assert_send(client.fetch(&sql_query!(
                "SELECT id, email FROM users WHERE id = :id" => PoolUser,
                id = 1i64
            )));
            assert_send(client.filter(&PoolFilter::default()));
            assert_send(client.count(&PoolFilter::default()));
            assert_send(client.exists(&PoolFilter::default()));
        };

        fn assert_crud_ops<T: CrudOps>() {}
        assert_crud_ops::<Pool>();
        assert_crud_ops::<PoolClient>();
        assert_crud_ops::<Transaction<'_>>();
    }

    #[test]
    fn test_deadpool_with_transaction_and_borrowed_ctx_send() {
        #[derive(Debug)]
        #[allow(dead_code)]
        enum DomainErr {
            Db(ParsqlError),
            Forbidden,
        }

        impl From<ParsqlError> for DomainErr {
            fn from(err: ParsqlError) -> Self {
                Self::Db(err)
            }
        }

        struct AppState {
            tenant: String,
        }

        struct UpdateReq {
            email: String,
        }

        fn assert_send<F: std::future::Future + Send>(_: F) {}

        async fn run_basic(pool: &Pool) -> std::result::Result<i64, DomainErr> {
            with_transaction(pool, |tx| {
                Box::pin(async move {
                    let count: i64 = transactional::tx_fetch_scalar(
                        tx,
                        &sql_query!("SELECT COUNT(*) FROM users" => i64),
                    )
                    .await?;
                    if count == 0 {
                        return Err(DomainErr::Forbidden);
                    }
                    Ok(count)
                })
            })
            .await
        }

        async fn run_borrowed(
            pool: &Pool,
            state: &AppState,
            user_id: &str,
            req: &UpdateReq,
        ) -> std::result::Result<PoolUser, DomainErr> {
            let local_tag = format!("tag-{user_id}");
            with_transaction_with(
                pool,
                (state, local_tag.as_str(), req),
                |tx, (state, tag, req)| {
                    Box::pin(async move {
                        let _ = (state.tenant.as_str(), *tag);
                        let row: PoolUser = tx
                            .fetch(&sql_query!(
                                "SELECT id, email FROM users WHERE email = :email" => PoolUser,
                                email = req.email.as_str()
                            ))
                            .await?;
                        let _updated = transactional::tx_exec(
                            tx,
                            &sql_exec!(
                                "UPDATE users SET email = :email WHERE id = :id",
                                email = *tag,
                                id = row.id
                            ),
                        )
                        .await?;
                        if state.tenant.is_empty() {
                            return Err(DomainErr::Forbidden);
                        }
                        Ok(row)
                    })
                },
            )
            .await
        }

        let _check = |pool: &Pool, state: &AppState, user_id: &str, req: &UpdateReq| {
            assert_send(run_basic(pool));
            assert_send(run_borrowed(pool, state, user_id, req));
        };
    }
}
