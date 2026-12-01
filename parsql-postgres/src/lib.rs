//! # parsql-postgres
//!
//! Synchronous PostgreSQL integration for `parsql`.

pub mod crud_ops;
pub mod macros;
pub mod traits;
pub mod transaction_ops;

pub use parsql_core;
#[doc(hidden)]
pub mod __private {
    pub use parsql_macros;
}
pub use postgres::types::ToSql as PgToSql;
pub use postgres::{Client, NoTls, Row as PgRow, Transaction};

pub use crud_ops::{
    count, delete, exec, exists, fetch, fetch_all, fetch_exists, fetch_one_opt, fetch_optional,
    fetch_scalar, fetch_scalar_opt, fetch_scalars, filter, get_by_query, insert, insert_many,
    insert_many_returning, insert_returning, select, select_all, update, update_optimistic,
    update_returning, update_returning_opt,
};
pub use macros::*;
pub use transaction_ops as transactional;

/// Convenient synchronous PostgreSQL prelude exporting core traits, macros, and row/param aliases.
pub mod prelude {
    pub use crate::crud_ops::{
        count, delete, exec, exists, fetch, fetch_all, fetch_exists, fetch_one_opt,
        fetch_optional, fetch_scalar, fetch_scalar_opt, fetch_scalars, filter, get_by_query,
        insert, insert_many, insert_many_returning, insert_returning, select, select_all, update,
        update_optimistic, update_returning, update_returning_opt,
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
    struct PgUser {
        id: i32,
        name: String,
    }

    #[derive(FromRow)]
    #[from_row(by_index)]
    #[allow(dead_code)]
    struct PgUserByIndex {
        id: i32,
        name: String,
    }

    #[derive(SqlParams)]
    #[allow(dead_code)]
    struct PgManyParams17 {
        p1: i32,
        p2: i32,
        p3: i32,
        p4: i32,
        p5: i32,
        p6: i32,
        p7: i32,
        p8: i32,
        p9: i32,
        p10: i32,
        p11: i32,
        p12: i32,
        p13: i32,
        p14: i32,
        p15: i32,
        p16: i32,
        p17: i32,
    }

    #[derive(Insertable, SqlParams)]
    #[table("public.users")]
    #[on_conflict("email", do_update = "name")]
    #[returning("id")]
    struct UpsertUser {
        name: String,
        email: String,
    }

    #[derive(Queryable, SqlParams)]
    #[table("users")]
    #[result(PgUser)]
    #[where_clause("id = :id::bigint AND (name ILIKE :q OR email ILIKE :q)")]
    struct SearchUser {
        id: i32,
        q: String,
    }

    #[derive(Updateable, UpdateParams)]
    #[table("users")]
    #[update("name")]
    #[where_clause("id = :id")]
    struct UpdateUser {
        id: i32,
        name: String,
    }

    #[derive(Deletable, SqlParams)]
    #[table("users")]
    #[allow_full_table]
    struct DeleteAllUsers;

    #[derive(Filterable, Default)]
    #[table("users")]
    #[result(PgUser)]
    #[order_by_allowed("id", "name")]
    struct PgUserFilter {
        #[filter(op = "ilike")]
        name: Option<String>,
        #[filter(op = "in")]
        id: Option<Vec<i32>>,
        #[sort]
        sort: Option<SortSpec>,
        #[paginate]
        page: Option<Pagination>,
    }

    #[test]
    fn test_postgres_sql_and_params_generation() {
        assert_eq!(
            <UpsertUser as SqlCommand<Postgres>>::SQL,
            "INSERT INTO \"public\".\"users\" (\"name\", \"email\") VALUES ($1, $2) ON CONFLICT (\"email\") DO UPDATE SET \"name\" = EXCLUDED.\"name\" RETURNING \"id\""
        );
        assert_eq!(
            <SearchUser as SqlQuery<Postgres>>::SQL,
            "SELECT * FROM \"users\" WHERE id = $1::bigint AND (name ILIKE $2 OR email ILIKE $2)"
        );
        assert_eq!(
            <UpdateUser as SqlCommand<Postgres>>::SQL,
            "UPDATE \"users\" SET \"name\" = $1 WHERE id = $2"
        );
        assert_eq!(
            <DeleteAllUsers as SqlCommand<Postgres>>::SQL,
            "DELETE FROM \"users\""
        );

        let search = SearchUser {
            id: 7,
            q: "%bob%".into(),
        };
        let search_params = SqlParams::params(&search).unwrap();
        assert!(matches!(search_params, Params::N2(_)));
        assert_eq!(search_params.len(), 2);

        fn assert_send_sync<T: Send + Sync>(_: &T) {}
        assert_send_sync(&search_params);
        let empty_params = SqlParams::params(&DeleteAllUsers).unwrap();
        assert!(matches!(empty_params, Params::Empty));

        let many = PgManyParams17 {
            p1: 1,
            p2: 2,
            p3: 3,
            p4: 4,
            p5: 5,
            p6: 6,
            p7: 7,
            p8: 8,
            p9: 9,
            p10: 10,
            p11: 11,
            p12: 12,
            p13: 13,
            p14: 14,
            p15: 15,
            p16: 16,
            p17: 17,
        };
        assert_eq!(SqlParams::params(&many).unwrap().len(), 17);
        let mut buf = ParamBatch::default();
        SqlParams::write_params(&many, &mut buf).unwrap();
        assert_eq!(buf.len(), 17);

        let upd = UpdateUser {
            id: 7,
            name: "Bob".into(),
        };
        let upd_params = UpdateParams::params(&upd).unwrap();
        assert!(matches!(upd_params, Params::N2(_)));
        assert_eq!(upd_params.len(), 2);

        let filter = PgUserFilter {
            name: Some("%a%".into()),
            id: Some(vec![1, 2]),
            sort: Some(SortSpec::desc("name")),
            page: Some(Pagination::page(2, 10)),
        };
        let (sql, params) = filter.build_query().unwrap();
        assert_eq!(
            sql,
            "SELECT * FROM \"users\" WHERE \"name\" ILIKE $1 AND \"id\" IN ($2, $3) ORDER BY \"name\" DESC LIMIT 10 OFFSET 10"
        );
        assert_eq!(params.len(), 3);

        let bad = PgUserFilter {
            sort: Some(SortSpec::asc("password_hash")),
            ..Default::default()
        };
        assert!(matches!(bad.build_query(), Err(ParsqlError::InvalidOrderBy { .. })));

        // Count & Exists SQL generation on Filterable
        let (count_sql, count_params) = filter.build_count_query().unwrap();
        assert_eq!(
            count_sql,
            "SELECT COUNT(*) FROM \"users\" WHERE \"name\" ILIKE $1 AND \"id\" IN ($2, $3)"
        );
        assert_eq!(count_params.len(), 3);

        let (exists_sql, exists_params) = filter.build_exists_query().unwrap();
        assert_eq!(
            exists_sql,
            "SELECT 1 FROM \"users\" WHERE \"name\" ILIKE $1 AND \"id\" IN ($2, $3) LIMIT 1"
        );
        assert_eq!(exists_params.len(), 3);
    }

    #[derive(serde::Serialize, serde::Deserialize)]
    struct PgMeta {
        tier: String,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum PgStatus {
        Ready,
    }

    impl PgStatus {
        fn as_str(&self) -> &'static str {
            "ready"
        }

        fn parse(s: &str) -> std::result::Result<Self, String> {
            match s {
                "ready" => Ok(Self::Ready),
                other => Err(format!("bad status: {other}")),
            }
        }
    }

    #[derive(Insertable, SqlParams, FromRow)]
    #[table("pg_devices")]
    struct PgDevice {
        id: String,
        #[column(try_from = "String", parse = "PgStatus::parse", into = "PgStatus::as_str")]
        status: PgStatus,
        #[column(json)]
        meta: PgMeta,
    }

    #[derive(Updateable, UpdateParams)]
    #[table("jobs")]
    #[update("name")]
    #[update_expr("retry_count = retry_count + 1")]
    #[update_expr("weight = weight + :delta")]
    #[where_clause("id = :id")]
    struct PgUpdateExpr<'a> {
        id: i32,
        name: &'a str,
        delta: i32,
    }

    #[derive(Insertable, SqlParams)]
    #[table("chunks")]
    #[on_conflict("id", do_update = "payload", do_update_expr = "synced = GREATEST(chunks.synced, excluded.synced)")]
    struct PgConflictExpr<'a> {
        id: &'a str,
        payload: &'a str,
        synced: i32,
    }

    #[test]
    fn test_postgres_lifetimes_transforms_inline_sql_and_exprs() {
        assert_eq!(
            <PgUpdateExpr<'_> as SqlCommand<Postgres>>::SQL,
            "UPDATE \"jobs\" SET \"name\" = $1, retry_count = retry_count + 1, weight = weight + $2 WHERE id = $3"
        );
        assert_eq!(
            <PgConflictExpr<'_> as SqlCommand<Postgres>>::SQL,
            "INSERT INTO \"chunks\" (\"id\", \"payload\", \"synced\") VALUES ($1, $2, $3) ON CONFLICT (\"id\") DO UPDATE SET \"payload\" = EXCLUDED.\"payload\", synced = GREATEST(chunks.synced, excluded.synced)"
        );

        let upd = PgUpdateExpr {
            id: 9,
            name: "borrowed",
            delta: 2,
        };
        let upd_params = UpdateParams::params(&upd).unwrap();
        assert_eq!(upd_params.len(), 3);

        let dev = PgDevice {
            id: "d1".into(),
            status: PgStatus::Ready,
            meta: PgMeta {
                tier: "pro".into(),
            },
        };
        let dev_params = SqlParams::params(&dev).unwrap();
        assert!(matches!(dev_params, Params::Owned(_)));
        assert_eq!(dev_params.as_refs().len(), 3);

        let inline_q = sql_query!("SELECT id, name FROM users WHERE id = :id" => PgUser, id = 42i32);
        assert_eq!(
            dyn_inline_marker::Helper::sql_of(&inline_q),
            "SELECT id, name FROM users WHERE id = $1"
        );
        let inline_e = sql_exec!("DELETE FROM users WHERE id = :id", id = 42i32);
        assert_eq!(SqlParams::params(&inline_e).unwrap().len(), 1);

        // HasColumns & :cols(...) projection + #[select_columns] + #[column(bool_int)]
        assert_eq!(PgUser::COLUMNS, "\"id\", \"name\"");
        assert_eq!(PgUser::COLUMN_NAMES, &["id", "name"]);

        let cols_q = sql_query!(
            "SELECT :cols(PgUser) FROM users WHERE id = :id" => PgUser,
            id = 42i32
        );
        assert_eq!(
            dyn_inline_marker::Helper::sql_of(&cols_q),
            "SELECT \"id\", \"name\" FROM users WHERE id = $1"
        );

        #[derive(Queryable, SqlParams)]
        #[table("users")]
        #[result(PgUser)]
        #[select_columns]
        #[where_clause("id = :id")]
        struct ProjectedPgUser {
            id: i32,
        }
        assert_eq!(
            <ProjectedPgUser as SqlQuery<Postgres>>::SQL,
            "SELECT \"id\", \"name\" FROM \"users\" WHERE id = $1"
        );

        #[derive(SqlParams, FromRow)]
        struct PgBoolInt {
            #[column(bool_int)]
            flag: bool,
        }
        let b = PgBoolInt { flag: true };
        assert_eq!(SqlParams::params(&b).unwrap().as_refs().len(), 1);

        // Filterable #[select_columns], #[select_columns("u")], and sql_query!(owned ...)
        #[derive(Filterable, Default)]
        #[table("users")]
        #[result(PgUser)]
        #[select_columns]
        #[distinct]
        struct PgProjectedFilter {
            id: Option<i32>,
        }
        let pf = PgProjectedFilter { id: Some(1) };
        let (pf_sql, _) = pf.build_query().unwrap();
        assert_eq!(
            pf_sql,
            "SELECT DISTINCT \"id\", \"name\" FROM \"users\" WHERE \"id\" = $1"
        );
        let (pf_count_sql, _) = pf.build_count_query().unwrap();
        assert_eq!(
            pf_count_sql,
            "SELECT COUNT(*) FROM (SELECT DISTINCT \"id\", \"name\" FROM \"users\" WHERE \"id\" = $1) AS __parsql_count"
        );

        #[derive(Filterable, Default)]
        #[table("users u")]
        #[result(PgUser)]
        #[select_columns("u")]
        struct PgAliasedFilter {
            #[filter(column = "u.id")]
            id: Option<i32>,
        }
        let af = PgAliasedFilter { id: Some(2) };
        let (af_sql, _) = af.build_query().unwrap();
        assert_eq!(
            af_sql,
            "SELECT \"u\".\"id\", \"u\".\"name\" FROM \"users\" AS \"u\" WHERE \"u\".\"id\" = $1"
        );

        let name_ref = "alice";
        let owned_q = sql_query!(
            owned "SELECT id FROM users WHERE name = :name" => i32,
            name = name_ref
        );
        fn assert_static_q<T: 'static>(_v: T) {}
        assert_static_q(owned_q);
    }

    mod dyn_inline_marker {
        use parsql_core::dialect::Postgres;
        use parsql_core::traits::SqlQuery;

        pub struct Helper;
        impl Helper {
            pub fn sql_of<Q: SqlQuery<Postgres>>(_: &Q) -> &'static str {
                Q::SQL
            }
        }
    }

    mod hygienic_inline_only {
        pub fn test_no_prelude_calls() {
            let q = crate::sql_query!("SELECT id FROM users WHERE id = :id" => i32, id = 7i32);
            let e = crate::sql_exec!("UPDATE users SET name = :name WHERE id = :id", name = "A", id = 7i32);
            let _ = (&q, &e);
        }
    }

    #[test]
    fn test_sql_enum_version_optimistic_returning_and_hygienic_macros() {
        hygienic_inline_only::test_no_prelude_calls();

        #[derive(SqlEnum, Debug, Clone, Copy, PartialEq, Eq)]
        #[sql_enum(rename_all = "SCREAMING_SNAKE_CASE")]
        enum PgRole {
            SuperAdmin,
            Member,
        }
        assert_eq!(PgRole::SuperAdmin.as_str(), "SUPER_ADMIN");
        assert_eq!(PgRole::parse_sql("MEMBER").unwrap(), PgRole::Member);

        #[derive(Updateable, UpdateParams)]
        #[table("pg_items")]
        #[update("title, role")]
        #[where_clause("id = :id")]
        struct UpdatePgItem {
            id: i64,
            title: String,
            #[column(sql_enum)]
            role: PgRole,
            #[version]
            version: i64,
        }
        assert_eq!(
            <UpdatePgItem as SqlCommand<Postgres>>::SQL,
            "UPDATE \"pg_items\" SET \"title\" = $1, \"role\" = $2, \"version\" = \"version\" + 1 WHERE (id = $3) AND \"version\" = $4"
        );
        let upd = UpdatePgItem {
            id: 42,
            title: "Hello".into(),
            role: PgRole::SuperAdmin,
            version: 3,
        };
        assert_eq!(UpdateParams::params(&upd).unwrap().len(), 4);

        let ret_q = sql_query!(
            owned "UPDATE users SET name = :name WHERE id = :id RETURNING :cols(PgUser)" => PgUser,
            name = "Bob",
            id = 1i32
        );
        assert_eq!(
            dyn_inline_marker::Helper::sql_of(&ret_q),
            "UPDATE users SET name = $1 WHERE id = $2 RETURNING \"id\", \"name\""
        );

        #[derive(Updateable, UpdateParams)]
        #[table("users")]
        #[update("name")]
        #[where_clause("id = :id")]
        #[returning("id, name")]
        #[result(PgUser)]
        struct UpdatePgUserRet<'a> {
            id: i32,
            name: &'a str,
        }
        assert_eq!(
            <UpdatePgUserRet<'_> as SqlQuery<Postgres>>::SQL,
            "UPDATE \"users\" SET \"name\" = $1 WHERE id = $2 RETURNING \"id\", \"name\""
        );

        let _check_sync_signatures = |client: &mut Client, tx: &mut Transaction<'_>| -> ParsqlResult<()> {
            let _: PgUser = update_returning(client, &UpdatePgUserRet { id: 1, name: "a" })?;
            let _: Option<PgUser> = update_returning_opt(client, &UpdatePgUserRet { id: 1, name: "b" })?;
            let _: PgUser = transactional::tx_update_returning(tx, &UpdatePgUserRet { id: 1, name: "c" })?;
            let _: Option<PgUser> =
                transactional::tx_update_returning_opt(tx, &UpdatePgUserRet { id: 1, name: "d" })?;
            Ok(())
        };
    }
}

#[cfg(test)]
mod zero_import_postgres_hygiene {
    use crate::{sql_exec, sql_query, FromRow, SqlEnum};

    #[derive(SqlEnum, Debug, Clone, Copy, PartialEq, Eq)]
    enum PgHygState {
        Open,
        Closed,
    }

    #[derive(FromRow)]
    #[allow(dead_code)]
    struct PgHygRow {
        id: i64,
        #[column(sql_enum)]
        state: PgHygState,
    }

    #[test]
    fn test_postgres_macros_compile_without_prelude() {
        let q = sql_query!("SELECT :cols(PgHygRow) FROM pg_hyg WHERE id = :id" => PgHygRow, id = 1i64);
        let e = sql_exec!("DELETE FROM pg_hyg WHERE id = :id", id = 1i64);
        let _ = (PgHygState::Open.as_str(), q, e);
    }
}
