//! Core dialect-aware traits, error types, and zero-overhead dynamic query primitives for `parsql`.

#![warn(missing_docs)]

pub mod dialect;
pub mod error;
pub mod query;
pub mod sql_lex;
pub mod traits;
mod tuples;

/// Re-exports of commonly used `parsql-core` types and traits.
pub mod prelude {
    pub use crate::dialect::{validate_identifier, Dialect, Postgres, Sqlite};
    pub use crate::error::{DbErrorKind, ParsqlError, ParsqlResult};
    pub use crate::query::{
        build_insert_many_returning_sql, build_insert_many_sql, ConstSqlBuf, CursorPage,
        FilterOp, Keyset, Pagination, SortDirection, SortSpec, SqlBuffer,
    };
    pub use crate::trace_sql;
    pub use crate::traits::{
        BoxedParam, DynamicQuery, FromRow, HasColumns, IntoOwnedParam, ParamBatch, ParamHolder,
        ParamRefs, ParamVal, Params, SqlCommand, SqlInsert, SqlParams, SqlQuery, UpdateParams,
    };
}

/// Logs an executed SQL query via `tracing::debug!` when the `tracing` feature is enabled.
///
/// Compiles to a zero-overhead no-op when the `tracing` feature is disabled.
#[cfg(feature = "tracing")]
#[doc(hidden)]
pub use tracing as __tracing;

/// Logs an executed SQL query via `tracing::debug!` when the `tracing` feature is enabled.
///
/// Compiles to a zero-overhead no-op when the `tracing` feature is disabled.
#[macro_export]
macro_rules! trace_sql {
    ($sql:expr) => {{
        #[cfg(feature = "tracing")]
        {
            $crate::__tracing::debug!(target: "parsql::sql", sql = %$sql);
        }
        #[cfg(not(feature = "tracing"))]
        {
            let _ = &$sql;
        }
    }};
    ($sql:expr, $($arg:tt)+) => {{
        #[cfg(feature = "tracing")]
        {
            $crate::__tracing::debug!(target: "parsql::sql", sql = %$sql, $($arg)+);
        }
        #[cfg(not(feature = "tracing"))]
        {
            let _ = &$sql;
        }
    }};
}

#[cfg(test)]
mod tests {
    use crate::dialect::{validate_identifier, Dialect, Postgres, Sqlite};
    use crate::error::ParsqlError;
    use crate::query::{FilterOp, Pagination, SortSpec, SqlBuffer};

    #[test]
    fn test_dialect_placeholders_and_identifiers() {
        let mut pg = String::new();
        Postgres::write_placeholder(&mut pg, 1);
        Postgres::write_placeholder(&mut pg, 12);
        assert_eq!(pg, "$1$12");

        let mut sq = String::new();
        Sqlite::write_placeholder(&mut sq, 1);
        Sqlite::write_placeholder(&mut sq, 12);
        assert_eq!(sq, "?1?12");

        let mut ident_buf = String::new();
        Postgres::write_quoted_ident(&mut ident_buf, "users").unwrap();
        assert_eq!(ident_buf, "\"users\"");

        let mut schema_ident_buf = String::new();
        Sqlite::write_quoted_ident(&mut schema_ident_buf, "public.users").unwrap();
        assert_eq!(schema_ident_buf, "\"public\".\"users\"");
    }

    #[test]
    fn test_validate_identifier_rejects_injection() {
        for valid in ["users", "_private", "public.users", "a1_b2.c_3"] {
            assert!(validate_identifier(valid).is_ok(), "expected valid: {valid}");
        }

        for invalid in [
            "",
            "users; DROP TABLE users",
            "\"users\"",
            "1abc",
            "a.b.c",
            "users.",
            ".users",
            "users u",
        ] {
            let err = validate_identifier(invalid).unwrap_err();
            assert!(
                matches!(err, ParsqlError::InvalidIdentifier(_)),
                "expected InvalidIdentifier for {invalid:?}, got {err:?}"
            );
        }
    }

    #[test]
    fn test_sql_buffer_where_chain_and_ilike_dialects() {
        let mut pg: SqlBuffer<Postgres> = SqlBuffer::with_capacity(128);
        pg.push_raw("SELECT \"id\", \"name\" FROM ");
        pg.push_ident("users").unwrap();
        assert_eq!(
            pg.push_where_condition("name", FilterOp::ILike).unwrap(),
            Some(1)
        );
        assert_eq!(
            pg.push_where_condition("deleted_at", FilterOp::IsNull)
                .unwrap(),
            None
        );
        assert_eq!(
            pg.push_where_condition("age", FilterOp::Gte).unwrap(),
            Some(2)
        );
        assert_eq!(pg.param_count(), 2);
        assert_eq!(
            pg.finish(),
            "SELECT \"id\", \"name\" FROM \"users\" WHERE \"name\" ILIKE $1 AND \"deleted_at\" IS NULL AND \"age\" >= $2"
        );

        let mut sq: SqlBuffer<Sqlite> = SqlBuffer::new();
        sq.push_raw("SELECT \"id\" FROM ");
        sq.push_ident("users").unwrap();
        assert_eq!(
            sq.push_where_condition("name", FilterOp::ILike).unwrap(),
            Some(1)
        );
        assert_eq!(
            sq.push_where_condition("active", FilterOp::Eq).unwrap(),
            Some(2)
        );
        assert_eq!(
            sq.finish(),
            "SELECT \"id\" FROM \"users\" WHERE LOWER(\"name\") LIKE LOWER(?1) AND \"active\" = ?2"
        );
    }

    #[test]
    fn test_sql_buffer_in_condition_empty_and_multi() {
        let mut empty_buf: SqlBuffer<Postgres> = SqlBuffer::new();
        empty_buf.push_raw("SELECT * FROM \"users\"");
        let empty_indices = empty_buf.push_in_condition("role", 0).unwrap();
        assert!(empty_indices.is_empty());
        assert_eq!(empty_buf.param_count(), 0);
        assert_eq!(empty_buf.finish(), "SELECT * FROM \"users\" WHERE 1 = 0");

        let mut multi_buf: SqlBuffer<Postgres> = SqlBuffer::new();
        multi_buf.push_raw("SELECT * FROM \"users\"");
        let _ = multi_buf
            .push_where_condition("active", FilterOp::Eq)
            .unwrap();
        let indices = multi_buf.push_in_condition("role", 3).unwrap();
        assert_eq!(indices, vec![2, 3, 4]);
        assert_eq!(multi_buf.param_count(), 4);
        assert_eq!(
            multi_buf.finish(),
            "SELECT * FROM \"users\" WHERE \"active\" = $1 AND \"role\" IN ($2, $3, $4)"
        );

        let mut err_buf: SqlBuffer<Sqlite> = SqlBuffer::new();
        let err = err_buf.push_where_condition("role", FilterOp::In).unwrap_err();
        assert!(matches!(err, ParsqlError::InvalidQuery(_)));
    }

    #[test]
    fn test_order_by_whitelist_and_pagination() {
        let mut buf: SqlBuffer<Postgres> = SqlBuffer::new();
        buf.push_raw("SELECT * FROM \"users\"");
        let sort_ok = SortSpec::desc("created_at");
        buf.push_order_by(&sort_ok, &["id", "name", "created_at"])
            .unwrap();
        buf.push_pagination(Pagination::page(3, 25));
        assert_eq!(
            buf.finish(),
            "SELECT * FROM \"users\" ORDER BY \"created_at\" DESC LIMIT 25 OFFSET 50"
        );

        let sort_bad = SortSpec::asc("password_hash");
        let mut bad_buf: SqlBuffer<Postgres> = SqlBuffer::new();
        let err = bad_buf
            .push_order_by(&sort_bad, &["id", "name"])
            .unwrap_err();
        assert!(matches!(err, ParsqlError::InvalidOrderBy { .. }));

        assert_eq!(Pagination::page(0, 10), Pagination::new(Some(10), Some(0)));
        assert_eq!(Pagination::page(1, 10), Pagination::new(Some(10), Some(0)));
        assert_eq!(Pagination::page(3, 10), Pagination::new(Some(10), Some(20)));
    }

    #[test]
    fn test_trace_sql_macro() {
        let sql = "SELECT 1";
        trace_sql!(sql);
        trace_sql!(sql, dialect = "postgres");
    }

    #[test]
    fn test_build_insert_many_sql_dialects_and_errors() {
        use crate::query::build_insert_many_sql;

        let pg_sql = build_insert_many_sql::<Postgres>(
            "\"users\"",
            &["name", "email"],
            3,
            Some("ON CONFLICT (\"email\") DO NOTHING"),
        )
        .unwrap();
        assert_eq!(
            pg_sql,
            "INSERT INTO \"users\" (\"name\", \"email\") VALUES ($1, $2), ($3, $4), ($5, $6) ON CONFLICT (\"email\") DO NOTHING"
        );

        let sq_sql = build_insert_many_sql::<Sqlite>(
            "\"users\"",
            &["name", "email"],
            2,
            None,
        )
        .unwrap();
        assert_eq!(
            sq_sql,
            "INSERT INTO \"users\" (\"name\", \"email\") VALUES (?1, ?2), (?3, ?4)"
        );

        let empty_cols = build_insert_many_sql::<Postgres>("\"users\"", &[], 1, None).unwrap_err();
        assert!(matches!(empty_cols, ParsqlError::InvalidQuery(_)));

        let zero_rows =
            build_insert_many_sql::<Postgres>("\"users\"", &["name"], 0, None).unwrap_err();
        assert!(matches!(zero_rows, ParsqlError::InvalidQuery(_)));

        let bad_col =
            build_insert_many_sql::<Postgres>("\"users\"", &["name; DROP"], 1, None).unwrap_err();
        assert!(matches!(bad_col, ParsqlError::InvalidIdentifier(_)));
    }

    #[test]
    fn test_build_insert_many_returning_and_keyset_cursor_primitives() {
        use crate::query::{
            build_insert_many_returning_sql, CursorPage, Keyset, SortDirection, SqlBuffer,
        };

        let pg_ret = build_insert_many_returning_sql::<Postgres>(
            "\"users\"",
            &["name", "email"],
            2,
            Some("ON CONFLICT (\"email\") DO NOTHING"),
            "RETURNING \"id\", \"email\"",
        )
        .unwrap();
        assert_eq!(
            pg_ret,
            "INSERT INTO \"users\" (\"name\", \"email\") VALUES ($1, $2), ($3, $4) ON CONFLICT (\"email\") DO NOTHING RETURNING \"id\", \"email\""
        );

        let sq_ret = build_insert_many_returning_sql::<Sqlite>(
            "\"users\"",
            &["name"],
            2,
            None,
            "RETURNING \"id\"",
        )
        .unwrap();
        assert_eq!(
            sq_ret,
            "INSERT INTO \"users\" (\"name\") VALUES (?1), (?2) RETURNING \"id\""
        );

        assert!(matches!(
            build_insert_many_returning_sql::<Sqlite>("\"users\"", &["name"], 1, None, "   "),
            Err(ParsqlError::InvalidQuery(_))
        ));

        // 1-column ASC keyset on PostgreSQL
        let mut pg_buf: SqlBuffer<Postgres> = SqlBuffer::new();
        pg_buf.push_raw("SELECT \"id\" FROM \"users\"");
        let idx = pg_buf
            .push_keyset_condition(&["id"], SortDirection::Asc)
            .unwrap();
        assert_eq!(idx, vec![1]);
        pg_buf
            .push_keyset_order_by(&["id"], SortDirection::Asc)
            .unwrap();
        assert_eq!(
            pg_buf.finish(),
            "SELECT \"id\" FROM \"users\" WHERE \"id\" > $1 ORDER BY \"id\" ASC"
        );

        // 2-column composite DESC keyset on SQLite
        let mut sq_buf: SqlBuffer<Sqlite> = SqlBuffer::new();
        sq_buf.push_raw("SELECT \"id\" FROM \"posts\"");
        let _ = sq_buf
            .push_where_condition("tenant_id", FilterOp::Eq)
            .unwrap();
        let idx2 = sq_buf
            .push_keyset_condition(&["created_at", "id"], SortDirection::Desc)
            .unwrap();
        assert_eq!(idx2, vec![2, 3]);
        sq_buf
            .push_keyset_order_by(&["created_at", "id"], SortDirection::Desc)
            .unwrap();
        assert_eq!(
            sq_buf.finish(),
            "SELECT \"id\" FROM \"posts\" WHERE \"tenant_id\" = ?1 AND (\"created_at\", \"id\") < (?2, ?3) ORDER BY \"created_at\" DESC, \"id\" DESC"
        );

        let mut invalid_buf: SqlBuffer<Sqlite> = SqlBuffer::new();
        assert!(matches!(
            invalid_buf.push_keyset_condition(&[], SortDirection::Asc),
            Err(ParsqlError::InvalidQuery(_))
        ));
        assert!(matches!(
            invalid_buf.push_keyset_condition(&["id; DROP"], SortDirection::Asc),
            Err(ParsqlError::InvalidIdentifier(_))
        ));

        // Keyset + CursorPage slicing
        let ks_first: Keyset<i64> = Keyset::first(2);
        assert_eq!(ks_first.after, None);
        assert_eq!(ks_first.for_cursor_page().limit, 3);

        let page_full = CursorPage::from_fetched(vec![10i64, 20, 30], 2);
        assert!(page_full.has_more);
        assert_eq!(page_full.items, vec![10, 20]);
        assert_eq!(page_full.next_cursor(|v| *v), Some(20));

        let page_exact = CursorPage::from_fetched(vec![10i64, 20], 2);
        assert!(!page_exact.has_more);
        assert_eq!(page_exact.items, vec![10, 20]);
        assert_eq!(page_exact.next_cursor(|v| *v), None);

        let page_empty: CursorPage<i64> = CursorPage::from_fetched(vec![], 2);
        assert!(!page_empty.has_more);
        assert_eq!(page_empty.next_cursor(|v| *v), None);
    }

    #[test]
    fn test_params_variants_and_write_params() {
        use crate::error::ParsqlResult;
        use crate::traits::{BoxedParam, ParamBatch, ParamVal, Params, SqlParams};

        let empty: Params<'_, i32> = Params::Empty;
        assert!(empty.is_empty());
        assert_eq!(empty.len(), 0);
        assert_eq!(empty.as_refs().len(), 0);
        assert_eq!(Params::<i32>::default().len(), 0);

        let a = 1i32;
        let b = 2i32;
        let n2: Params<'_, i32> = Params::N2([&a, &b]);
        assert!(!n2.is_empty());
        assert_eq!(n2.len(), 2);
        let n2_refs = n2.as_refs();
        assert_eq!(*n2_refs[0], 1);
        assert_eq!(*n2_refs[1], 2);

        let vals: [i32; 16] = std::array::from_fn(|i| i32::try_from(i).expect("index < 16"));
        let n16: Params<'_, i32> = Params::N16(std::array::from_fn(|i| &vals[i]));
        assert_eq!(n16.len(), 16);
        assert_eq!(*n16.as_refs()[15], 15);

        let from_empty = Params::from(Vec::<&i32>::new());
        assert!(matches!(from_empty, Params::Empty));
        let from_vec = Params::from(vec![&a, &b]);
        assert!(matches!(from_vec, Params::Heap(_)));
        assert_eq!(from_vec.len(), 2);

        let owned = Params::Owned(vec![
            ParamVal::Ref(&a),
            ParamVal::Owned(Box::new(BoxedParam::new(99i32, |v| v))),
            ParamVal::Ref(&b),
        ]);
        assert_eq!(owned.len(), 3);
        let owned_refs = owned.as_refs();
        assert_eq!(
            owned_refs.iter().map(|v| **v).collect::<Vec<_>>(),
            vec![1, 99, 2]
        );

        struct DummyEntity(i32, i32);
        impl SqlParams<i32> for DummyEntity {
            fn params(&self) -> ParsqlResult<Params<'_, i32>> {
                Ok(Params::N2([&self.0, &self.1]))
            }
        }

        let entity = DummyEntity(10, 20);
        let mut batch = ParamBatch::with_capacity(6);
        entity.write_params(&mut batch).unwrap();
        batch.push_owned(Box::new(BoxedParam::new(30i32, |v| v)));
        entity.write_params(&mut batch).unwrap();
        let batch_refs = batch.as_refs();
        assert_eq!(
            batch_refs.iter().map(|v| **v).collect::<Vec<_>>(),
            vec![10, 20, 30, 10, 20]
        );
    }

    #[test]
    fn test_error_classification_and_require_affected() {
        use crate::error::DbErrorKind;

        let uniq = ParsqlError::from_pg_sqlstate("23505", Some("users_email_key"), "duplicate");
        assert!(uniq.is_unique_violation());
        assert!(uniq.is_conflict());
        assert!(!uniq.is_retryable());
        assert_eq!(uniq.sqlstate(), Some("23505"));
        assert_eq!(uniq.constraint(), Some("users_email_key"));
        assert_eq!(uniq.kind(), Some(DbErrorKind::UniqueViolation));

        let fk = ParsqlError::from_pg_sqlstate("23503", None, "fk");
        assert!(fk.is_foreign_key_violation());

        let ser = ParsqlError::from_pg_sqlstate("40001", None, "serialization");
        assert!(ser.is_retryable());

        assert!(ParsqlError::NotFound.is_not_found());
        assert!(ParsqlError::require_affected(1, "update rev").is_ok());
        let conflict = ParsqlError::require_affected(0, "revision mismatch").unwrap_err();
        assert!(conflict.is_conflict());
        assert_eq!(conflict.kind(), Some(DbErrorKind::Conflict));
    }

    #[test]
    fn test_const_sql_buf_and_has_columns() {
        use crate::dialect::Sqlite;
        use crate::query::ConstSqlBuf;
        use crate::traits::{HasColumns, SqlQuery};

        struct DummyRow;
        impl HasColumns for DummyRow {
            const COLUMNS: &'static str = "\"id\", \"name\"";
            const COLUMN_NAMES: &'static [&'static str] = &["id", "name"];
        }

        struct DummyQuery;
        impl SqlQuery<Sqlite> for DummyQuery {
            type Result = DummyRow;
            const SQL: &'static str = {
                const PREFIX: &str = "SELECT ";
                const SUFFIX: &str = " FROM \"users\" WHERE \"id\" = ?1";
                const LEN: usize = PREFIX.len() + DummyRow::COLUMNS.len() + SUFFIX.len();
                const BUF: ConstSqlBuf<LEN> = ConstSqlBuf::new()
                    .push_str(PREFIX)
                    .push_str(DummyRow::COLUMNS)
                    .push_str(SUFFIX);
                BUF.as_str()
            };
        }

        assert_eq!(
            DummyQuery::SQL,
            "SELECT \"id\", \"name\" FROM \"users\" WHERE \"id\" = ?1"
        );
        assert_eq!(DummyRow::COLUMN_NAMES, &["id", "name"]);

        const EMPTY_BUF: ConstSqlBuf<8> = ConstSqlBuf::new();
        assert!(EMPTY_BUF.is_empty());
        assert_eq!(EMPTY_BUF.len(), 0);
        assert_eq!(EMPTY_BUF.as_str(), "");
    }

    #[test]
    fn test_into_owned_param_conversions() {
        use std::borrow::Cow;

        use crate::traits::IntoOwnedParam;

        fn assert_static<T: 'static>(_val: T) {}

        let s = "hello";
        let own_s: String = s.into_owned_param();
        assert_eq!(own_s, "hello");
        assert_static(own_s);

        let string_buf = String::from("world");
        let moved: String = string_buf.into_owned_param();
        assert_eq!(moved, "world");

        let cow_s: Cow<'_, str> = Cow::Borrowed("cow");
        assert_eq!(cow_s.into_owned_param(), "cow");

        let slice: &[u8] = b"abc";
        let vec_bytes: Vec<u8> = slice.into_owned_param();
        assert_eq!(vec_bytes, b"abc");

        let opt_borrowed: Option<&str> = Some("opt");
        let opt_owned: Option<String> = opt_borrowed.into_owned_param();
        assert_eq!(opt_owned.as_deref(), Some("opt"));
        assert_static(opt_owned);

        let opt_string = Some(String::from("ref_opt"));
        let opt_ref_owned: Option<String> = (&opt_string).into_owned_param();
        assert_eq!(opt_ref_owned.as_deref(), Some("ref_opt"));

        let opt_str = Some("ref_opt_str");
        let opt_str_owned: Option<String> = (&opt_str).into_owned_param();
        assert_eq!(opt_str_owned.as_deref(), Some("ref_opt_str"));

        let b = true;
        assert!(b.into_owned_param());
        assert!((&b).into_owned_param());
        assert_eq!(42i64.into_owned_param(), 42);
    }
}
