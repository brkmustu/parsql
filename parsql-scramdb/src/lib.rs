//! # parsql-scramdb
//!
//! Asynchronous ScramDB adapter for `parsql` (PostgreSQL v3 wire protocol,
//! `scramdb://` URIs, `rustls` TLS, optional `deadpool-postgres` pooling,
//! `CREATE DATABASE ... CLONE` branching, and `ANODE` vector search).

pub mod branching;
pub mod client;
pub mod config;
pub mod vector;

#[cfg(feature = "pool")]
pub use client::create_pool;
pub use client::{connect, connect_url, ensure_database, ensure_database_with_maintenance_db};
pub use config::{normalize_scramdb_url, parse_ssl_mode, ScramDbConfig, ScramDbSslMode};
pub use parsql_core;
pub use parsql_tokio_postgres::macros::*;
pub use parsql_tokio_postgres::{
    count, crud_ops, delete, exec, exists, fetch, fetch_all, fetch_exists, fetch_one_opt,
    fetch_optional, fetch_scalar, fetch_scalar_opt, fetch_scalars, filter, insert, insert_many,
    insert_many_returning, insert_returning, macros, select, select_all, traits, transactional,
    update, update_optimistic, update_returning, update_returning_opt, with_transaction,
    with_transaction_with, Client, NoTls, PgRow, PgToSql, Transaction,
};
pub use vector::{
    build_anode_index_sql, create_anode_index, format_vector_literal, vector_search,
    DistanceMetric, VectorSearchQuery,
};

#[cfg(feature = "pool")]
pub use parsql_deadpool_postgres::{
    traits::CrudOps as PoolCrudOps, transactional as pool_transactional,
    with_transaction as pool_with_transaction, with_transaction_with as pool_with_transaction_with,
    Pool, PoolClient, PoolError, Transaction as PoolTransaction,
};

/// Pooled (`deadpool-postgres`) ScramDB helpers with consistent [`PoolTransaction`] and [`PoolCrudOps`]
/// types matching [`create_pool`].
#[cfg(feature = "pool")]
pub mod pool {
    pub use crate::branching::{
        build_create_branch_at_sql, build_create_branch_sql, build_drop_branch_sql,
    };
    pub use crate::client::create_pool;
    pub use crate::config::{normalize_scramdb_url, parse_ssl_mode, ScramDbConfig, ScramDbSslMode};
    pub use crate::vector::{
        build_anode_index_sql, format_vector_literal, DistanceMetric, VectorSearchQuery,
    };
    pub use parsql_deadpool_postgres::prelude::*;

    async fn checkout(pool: &Pool) -> ParsqlResult<PoolClient> {
        pool.get()
            .await
            .map_err(|e| ParsqlError::ConnectionPool(e.to_string()))
    }

    /// Creates a zero-copy clone branch `branch` from `source` using a pooled connection.
    pub async fn create_branch(pool: &Pool, branch: &str, source: &str) -> ParsqlResult<()> {
        let client = checkout(pool).await?;
        crate::branching::create_branch(&client, branch, source).await
    }

    /// Creates a PITR clone branch `branch` from `source` at `timestamp` using a pooled connection.
    pub async fn create_branch_at(
        pool: &Pool,
        branch: &str,
        source: &str,
        timestamp: &str,
    ) -> ParsqlResult<()> {
        let client = checkout(pool).await?;
        crate::branching::create_branch_at(&client, branch, source, timestamp).await
    }

    /// Drops a branch database using a pooled connection.
    pub async fn drop_branch(pool: &Pool, branch: &str) -> ParsqlResult<()> {
        let client = checkout(pool).await?;
        crate::branching::drop_branch(&client, branch).await
    }

    /// Drops a branch database if it exists using a pooled connection.
    pub async fn drop_branch_if_exists(pool: &Pool, branch: &str) -> ParsqlResult<()> {
        let client = checkout(pool).await?;
        crate::branching::drop_branch_if_exists(&client, branch).await
    }

    /// Creates a ScramDB `ANODE` vector index on `table(column)` using a pooled connection.
    pub async fn create_anode_index(
        pool: &Pool,
        table: &str,
        column: &str,
        index_name: Option<&str>,
        metric: DistanceMetric,
    ) -> ParsqlResult<()> {
        let client = checkout(pool).await?;
        crate::vector::create_anode_index(&client, table, column, index_name, metric).await
    }

    /// Executes a [`VectorSearchQuery`] using a pooled connection and maps rows via [`FromRow`].
    pub async fn vector_search<R>(
        pool: &Pool,
        query: &VectorSearchQuery,
        embedding: &[f32],
    ) -> ParsqlResult<Vec<R>>
    where
        R: FromRow<PgRow>,
        R::Error: Into<ParsqlError>,
    {
        let client = checkout(pool).await?;
        crate::vector::vector_search(&client, query, embedding).await
    }
}

/// Convenient ScramDB prelude exporting core CRUD, traits, macros, config, branching, and vector search helpers.
pub mod prelude {
    pub use crate::branching::{
        create_branch, create_branch_at, drop_branch, drop_branch_if_exists,
    };
    #[cfg(feature = "pool")]
    pub use crate::client::create_pool;
    pub use crate::client::{
        connect, connect_url, ensure_database, ensure_database_with_maintenance_db,
    };
    pub use crate::config::{normalize_scramdb_url, ScramDbConfig, ScramDbSslMode};
    pub use crate::vector::{
        create_anode_index, format_vector_literal, vector_search, DistanceMetric,
        VectorSearchQuery,
    };
    #[cfg(feature = "pool")]
    pub use crate::{
        pool_transactional, pool_with_transaction, pool_with_transaction_with, Pool, PoolClient,
        PoolCrudOps, PoolError, PoolTransaction,
    };
    pub use parsql_core;
    pub use parsql_core::prelude::*;
    pub use parsql_tokio_postgres::crud_ops::{
        count, delete, exec, exists, fetch, fetch_all, fetch_exists, fetch_one_opt,
        fetch_optional, fetch_scalar, fetch_scalar_opt, fetch_scalars, filter, insert, insert_many,
        insert_many_returning, insert_returning, select, select_all, update, update_optimistic,
        update_returning, update_returning_opt,
    };
    pub use parsql_tokio_postgres::macros::*;
    pub use parsql_tokio_postgres::traits::{
        CrudOps, DbErrorKind, DynamicQuery, FromRow, ParamBatch, ParamRefs, Params, ParsqlError,
        ParsqlResult, Postgres, SqlCommand, SqlInsert, SqlParams, SqlQuery, UpdateParams,
    };
    pub use parsql_tokio_postgres::transaction_ops::{with_transaction, with_transaction_with};
    pub use parsql_tokio_postgres::transactional;
    pub use parsql_tokio_postgres::{Client, NoTls, PgRow, PgToSql, Transaction};
}

#[cfg(test)]
mod tests {
    use crate::branching::{
        build_create_branch_at_sql, build_create_branch_sql, build_drop_branch_sql,
    };
    use crate::prelude::*;
    use crate::{build_anode_index_sql, parse_ssl_mode};

    #[derive(FromRow)]
    #[allow(dead_code)]
    struct ItemRow {
        id: i64,
        title: String,
    }

    #[derive(Insertable, SqlParams)]
    #[table("items")]
    #[on_conflict("title", do_update = "title")]
    #[returning("id")]
    struct UpsertItem {
        title: String,
    }

    #[derive(Filterable, Default)]
    #[table("items")]
    #[result(ItemRow)]
    #[order_by_allowed("id", "title")]
    struct ItemFilter {
        #[filter(op = "ilike")]
        title: Option<String>,
        #[sort]
        sort: Option<SortSpec>,
    }

    #[test]
    fn test_scramdb_crud_and_filter_sql_generation() {
        assert_eq!(
            <UpsertItem as SqlCommand<Postgres>>::SQL,
            "INSERT INTO \"items\" (\"title\") VALUES ($1) ON CONFLICT (\"title\") DO UPDATE SET \"title\" = EXCLUDED.\"title\" RETURNING \"id\""
        );
        let filter = ItemFilter {
            title: Some("%vec%".into()),
            sort: Some(SortSpec::asc("id")),
        };
        let (sql, params) = filter.build_query().unwrap();
        assert_eq!(
            sql,
            "SELECT * FROM \"items\" WHERE \"title\" ILIKE $1 ORDER BY \"id\" ASC"
        );
        assert_eq!(params.len(), 1);
    }

    #[test]
    fn test_scramdb_config_and_url_normalization() {
        let cfg = ScramDbConfig::new();
        assert_eq!(cfg.host, "localhost");
        assert_eq!(cfg.port, 5432);
        assert_eq!(cfg.user, "scramdb");
        assert_eq!(cfg.dbname, "scramdb");
        assert!(cfg.to_connection_string().contains("user=scramdb"));

        let branch_cfg = ScramDbConfig::new()
            .host("db.internal")
            .port(5433)
            .branch("feature_vec")
            .ssl_mode(ScramDbSslMode::Require);
        let conn_str = branch_cfg.to_connection_string();
        assert!(conn_str.contains("host=db.internal"));
        assert!(conn_str.contains("port=5433"));
        assert!(conn_str.contains("dbname=feature_vec"));
        assert!(conn_str.contains("sslmode=require"));

        assert_eq!(
            normalize_scramdb_url("scramdb://scramdb@localhost:5432/analytics"),
            "postgresql://scramdb@localhost:5432/analytics"
        );
        assert_eq!(
            parse_ssl_mode("scramdb://localhost/dev?sslmode=verify-full"),
            ScramDbSslMode::VerifyFull
        );
    }

    #[test]
    fn test_branching_sql_builders_and_safety() {
        assert_eq!(
            build_create_branch_sql("dev_branch", "prod").unwrap(),
            "CREATE DATABASE \"dev_branch\" CLONE \"prod\""
        );
        assert_eq!(
            build_create_branch_at_sql("pitr_branch", "prod", "2026-11-01 00:00:00").unwrap(),
            "CREATE DATABASE \"pitr_branch\" FROM \"prod\" AT TIMESTAMP '2026-11-01 00:00:00'"
        );
        assert_eq!(
            build_drop_branch_sql("dev_branch", true).unwrap(),
            "DROP DATABASE IF EXISTS \"dev_branch\""
        );
        assert!(build_create_branch_sql("dev; DROP TABLE users", "prod").is_err());
        assert!(build_create_branch_at_sql("dev", "prod", "2026-11-01'; --").is_err());
    }

    #[test]
    fn test_vector_literal_and_anode_query_generation() {
        assert_eq!(
            format_vector_literal(&[0.5, 1.25, -0.5]).unwrap(),
            "[0.5,1.25,-0.5]"
        );
        assert!(format_vector_literal(&[]).is_err());
        assert!(format_vector_literal(&[f32::NAN]).is_err());
        assert!(format_vector_literal(&[f32::INFINITY]).is_err());

        let idx_sql =
            build_anode_index_sql("items", "embedding", Some("idx_items_vec"), DistanceMetric::Cosine)
                .unwrap();
        assert_eq!(
            idx_sql,
            "CREATE INDEX \"idx_items_vec\" ON \"items\" USING anode (\"embedding\" vector_cosine_ops)"
        );

        let search_sql = VectorSearchQuery::new("items", "embedding")
            .select_columns(&["id", "title"])
            .metric(DistanceMetric::L2)
            .where_clause("active = true")
            .limit(5)
            .build_sql(1)
            .unwrap();
        assert_eq!(
            search_sql,
            "SELECT \"id\", \"title\" FROM \"items\" WHERE active = true ORDER BY \"embedding\" <-> $1::text::vector LIMIT 5"
        );
    }

    #[cfg(feature = "pool")]
    #[test]
    fn test_create_pool_builds_offline() {
        use std::time::Duration;

        let cfg = ScramDbConfig::from_url("scramdb://scramdb@localhost:5432/analytics?sslmode=disable")
            .max_pool_size(16)
            .wait_timeout(Duration::from_secs(5))
            .create_timeout(Duration::from_secs(5))
            .recycle_timeout(Duration::from_secs(5))
            .statement_cache_capacity(0);
        assert_eq!(cfg.target_dbname().as_deref(), Some("analytics"));
        let maint = cfg.with_dbname_override("scramdb");
        assert_eq!(maint.target_dbname().as_deref(), Some("scramdb"));
        assert_eq!(
            maint.to_connection_string(),
            "postgresql://scramdb@localhost:5432/scramdb?sslmode=disable"
        );

        let pool = create_pool(&cfg);
        assert!(pool.is_ok());

        fn assert_pool_crud_ops<T: PoolCrudOps>() {}
        assert_pool_crud_ops::<Pool>();
        assert_pool_crud_ops::<PoolClient>();
        assert_pool_crud_ops::<PoolTransaction<'_>>();
        let _: Option<PoolTransaction<'_>> = None;
        let _: Option<crate::pool::Transaction<'_>> = None;
        let _: fn(&mut PgRow) -> ParsqlResult<()> = |_| Ok(());
        let q = crate::macros::sql_query!("SELECT 1 FROM items WHERE id = :id" => i64, id = 1i64);
        assert_eq!(SqlParams::params(&q).unwrap().len(), 1);

        fn assert_send<F: std::future::Future + Send>(_: F) {}
        let _check_pool_wrappers = |pool: &Pool, client: &PoolClient| {
            let vq = VectorSearchQuery::new("items", "embedding");
            assert_send(crate::pool::create_branch(pool, "b", "main"));
            assert_send(crate::pool::create_branch_at(
                pool,
                "b",
                "main",
                "2026-11-01 00:00:00",
            ));
            assert_send(crate::pool::drop_branch(pool, "b"));
            assert_send(crate::pool::drop_branch_if_exists(pool, "b"));
            assert_send(crate::pool::create_anode_index(
                pool,
                "items",
                "embedding",
                None,
                DistanceMetric::Cosine,
            ));
            assert_send(crate::pool::vector_search::<ItemRow>(pool, &vq, &[0.1, 0.2]));
            assert_send(PoolCrudOps::fetch_all(
                client,
                &crate::macros::sql_query!("SELECT id, title FROM items" => ItemRow),
            ));
        };
    }
}

#[cfg(test)]
mod zero_import_scramdb_hygiene {
    use crate::{
        sql_exec, sql_query, Deletable, Filterable, FromRow, Insertable, Queryable, SqlEnum,
        SqlParams, UpdateParams, Updateable,
    };

    #[derive(SqlEnum, Debug, Clone, Copy, PartialEq, Eq)]
    enum ScramState {
        Active,
        Disabled,
    }

    #[derive(FromRow)]
    #[allow(dead_code)]
    struct ScramEntity {
        id: i64,
        #[column(sql_enum)]
        state: ScramState,
    }

    #[derive(Insertable, SqlParams)]
    #[table("scram_entities")]
    struct NewScramEntity<'a> {
        label: &'a str,
        #[column(sql_enum)]
        state: ScramState,
    }

    #[derive(Queryable, SqlParams)]
    #[table("scram_entities")]
    #[result(ScramEntity)]
    #[where_clause("id = :id")]
    struct GetScramEntity {
        id: i64,
    }

    #[derive(Updateable, UpdateParams)]
    #[table("scram_entities")]
    #[update("label")]
    #[where_clause("id = :id")]
    struct RenameScramEntity<'a> {
        id: i64,
        label: &'a str,
        #[version]
        version: i64,
    }

    #[derive(Deletable, SqlParams)]
    #[table("scram_entities")]
    #[where_clause("id = :id")]
    struct DeleteScramEntity {
        id: i64,
    }

    #[derive(Filterable, Default)]
    #[table("scram_entities")]
    #[result(ScramEntity)]
    #[select_columns]
    struct ScramEntityFilter {
        label: Option<String>,
    }

    #[test]
    fn test_scramdb_macros_compile_without_prelude() {
        let new_ent = NewScramEntity {
            label: "node-1",
            state: ScramState::Active,
        };
        let get_ent = GetScramEntity { id: 1 };
        let ren_ent = RenameScramEntity {
            id: 1,
            label: "node-2",
            version: 1,
        };
        let del_ent = DeleteScramEntity { id: 1 };
        let filter = ScramEntityFilter {
            label: Some("node".to_string()),
        };
        let q = sql_query!(
            "SELECT :cols(ScramEntity) FROM scram_entities WHERE id = :id" => ScramEntity,
            id = 1i64
        );
        let tq = sql_query!(
            "SELECT id, label FROM scram_entities WHERE id = :id" => (i64, String),
            id = 1i64
        );
        let e = sql_exec!("DELETE FROM scram_entities WHERE id = :id", id = 1i64);
        let _ = (new_ent, get_ent, ren_ent, del_ent, filter, q, tq, e);
    }

    #[derive(Updateable, UpdateParams)]
    #[table("scram_entities")]
    #[update("label, state")]
    #[where_clause("id = :id")]
    struct PatchScramEntity<'a> {
        id: i64,
        #[coalesce]
        label: Option<&'a str>,
        #[column(sql_enum, coalesce)]
        state: Option<ScramState>,
    }

    #[test]
    fn test_scramdb_coalesce_update_and_tuple_from_row_compile() {
        assert_eq!(
            <PatchScramEntity<'_> as crate::traits::SqlCommand<crate::traits::Postgres>>::SQL,
            "UPDATE \"scram_entities\" SET \"label\" = COALESCE($1, \"label\"), \"state\" = COALESCE($2, \"state\") WHERE id = $3"
        );
        let patch = PatchScramEntity {
            id: 1,
            label: None,
            state: Some(ScramState::Disabled),
        };
        assert_eq!(crate::traits::UpdateParams::params(&patch).unwrap().len(), 3);

        fn assert_pg_tuple<T: crate::traits::FromRow<crate::PgRow, Error = crate::traits::ParsqlError>>() {}
        assert_pg_tuple::<(i64, String, Option<String>)>();
    }

    #[derive(Updateable, UpdateParams)]
    #[table("scram_entities")]
    #[update("label")]
    #[where_clause("id = :id")]
    #[returning("id, label")]
    #[result((i64, String))]
    struct UpdateScramReturning<'a> {
        id: i64,
        label: &'a str,
    }

    #[test]
    fn test_scramdb_update_returning_and_send_futures() {
        assert_eq!(
            <UpdateScramReturning<'_> as crate::traits::SqlQuery<crate::traits::Postgres>>::SQL,
            "UPDATE \"scram_entities\" SET \"label\" = $1 WHERE id = $2 RETURNING \"id\", \"label\""
        );

        fn assert_send<F: std::future::Future + Send>(_: F) {}

        async fn one_step(client: &crate::Client) -> crate::traits::ParsqlResult<()> {
            let _: (i64, String) = crate::update_returning(
                client,
                &UpdateScramReturning {
                    id: 1,
                    label: "n1",
                },
            )
            .await?;
            let _: Option<(i64, String)> = crate::update_returning_opt(
                client,
                &UpdateScramReturning {
                    id: 1,
                    label: "n2",
                },
            )
            .await?;
            let _: i64 = crate::fetch_scalar(
                client,
                &sql_query!("SELECT id FROM scram_entities WHERE id = :id" => i64, id = 1i64),
            )
            .await?;
            let _: ScramEntity = crate::fetch(
                client,
                &sql_query!("SELECT :cols(ScramEntity) FROM scram_entities WHERE id = :id" => ScramEntity, id = 1i64),
            )
            .await?;
            let _: u64 = crate::exec(
                client,
                &sql_exec!("DELETE FROM scram_entities WHERE id = :id", id = 1i64),
            )
            .await?;
            Ok(())
        }

        let _check = |client: &crate::Client| {
            assert_send(one_step(client));
        };
    }

    #[test]
    fn test_scramdb_with_transaction_and_borrowed_ctx_send() {
        #[derive(Debug)]
        #[allow(dead_code)]
        enum DomainErr {
            Db(crate::traits::ParsqlError),
            Denied,
        }

        impl From<crate::traits::ParsqlError> for DomainErr {
            fn from(err: crate::traits::ParsqlError) -> Self {
                Self::Db(err)
            }
        }

        struct ScramState {
            region: String,
        }

        struct ScramReq {
            label: String,
        }

        fn assert_send<F: std::future::Future + Send>(_: F) {}

        async fn run_client_tx(client: &mut crate::Client) -> std::result::Result<i64, DomainErr> {
            crate::with_transaction(client, |tx| {
                Box::pin(async move {
                    let count: i64 = crate::transactional::tx_fetch_scalar(
                        tx,
                        &sql_query!("SELECT COUNT(*) FROM scram_entities" => i64),
                    )
                    .await?;
                    Ok(count)
                })
            })
            .await
        }

        async fn run_client_tx_with(
            client: &mut crate::Client,
            state: &ScramState,
            user_id: &str,
            req: &ScramReq,
        ) -> std::result::Result<ScramEntity, DomainErr> {
            crate::with_transaction_with(
                client,
                (state, user_id, req),
                |tx, (state, user_id, req)| {
                    Box::pin(async move {
                        let _ = (state.region.as_str(), *user_id);
                        let ent: ScramEntity = crate::transactional::tx_fetch(
                            tx,
                            &sql_query!(
                                "SELECT :cols(ScramEntity) FROM scram_entities WHERE label = :label" => ScramEntity,
                                label = req.label.as_str()
                            ),
                        )
                        .await?;
                        if state.region.is_empty() {
                            return Err(DomainErr::Denied);
                        }
                        let _ = crate::transactional::tx_exec(
                            tx,
                            &sql_exec!(
                                "UPDATE scram_entities SET label = :label WHERE id = :id",
                                label = *user_id,
                                id = ent.id
                            ),
                        )
                        .await?;
                        Ok(ent)
                    })
                },
            )
            .await
        }

        let _check_client =
            |client: &mut crate::Client, state: &ScramState, user_id: &str, req: &ScramReq| {
                assert_send(run_client_tx(client));
                assert_send(run_client_tx_with(client, state, user_id, req));
            };

        #[cfg(feature = "pool")]
        {
            async fn run_pool_tx(pool: &crate::Pool) -> std::result::Result<i64, DomainErr> {
                crate::pool::with_transaction(pool, |tx| {
                    Box::pin(async move {
                        let count: i64 = crate::pool_transactional::tx_fetch_scalar(
                            tx,
                            &sql_query!("SELECT COUNT(*) FROM scram_entities" => i64),
                        )
                        .await?;
                        Ok(count)
                    })
                })
                .await
            }

            async fn run_pool_tx_with(
                pool: &crate::Pool,
                state: &ScramState,
                user_id: &str,
                req: &ScramReq,
            ) -> std::result::Result<ScramEntity, DomainErr> {
                crate::pool_with_transaction_with(
                    pool,
                    (state, user_id, req),
                    |tx, (state, user_id, req)| {
                        Box::pin(async move {
                            let ent: ScramEntity = crate::pool_transactional::tx_fetch(
                                tx,
                                &sql_query!(
                                    "SELECT :cols(ScramEntity) FROM scram_entities WHERE label = :label" => ScramEntity,
                                    label = req.label.as_str()
                                ),
                            )
                            .await?;
                            if state.region.is_empty() || user_id.is_empty() {
                                return Err(DomainErr::Denied);
                            }
                            Ok(ent)
                        })
                    },
                )
                .await
            }

            let _check_pool =
                |pool: &crate::Pool, state: &ScramState, user_id: &str, req: &ScramReq| {
                    assert_send(run_pool_tx(pool));
                    assert_send(run_pool_tx_with(pool, state, user_id, req));
                };
        }
    }
}
