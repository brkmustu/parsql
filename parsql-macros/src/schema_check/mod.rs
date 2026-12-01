#[cfg_attr(not(feature = "schema-check"), allow(dead_code))]
pub(crate) struct UpdateableCheck<'a> {
    pub(crate) table_raw: &'a str,
    pub(crate) update_cols: &'a [String],
    pub(crate) update_expr_cols: &'a [String],
    pub(crate) where_clause: Option<&'a str>,
    pub(crate) returning_cols: &'a [String],
    pub(crate) scoped_cols: &'a [(String, proc_macro2::Span)],
    pub(crate) fields: &'a [crate::ident::FieldInfo],
    pub(crate) span: proc_macro2::Span,
}

#[cfg_attr(not(feature = "schema-check"), allow(dead_code))]
pub(crate) struct QueryableCheck<'a> {
    pub(crate) table_raw: &'a str,
    pub(crate) select_clause: &'a str,
    pub(crate) has_joins: bool,
    pub(crate) has_custom_select: bool,
    pub(crate) where_clause: Option<&'a str>,
    pub(crate) scoped_cols: &'a [(String, proc_macro2::Span)],
    pub(crate) span: proc_macro2::Span,
}

#[cfg(feature = "schema-check")]
pub(crate) mod live;
#[cfg(feature = "schema-check")]
pub(crate) mod snapshot;
#[cfg(feature = "schema-check")]
pub(crate) mod sql_parser;
#[cfg(feature = "schema-check")]
pub(crate) mod type_check;

#[cfg(feature = "schema-check")]
mod enabled {
    use std::sync::Arc;

    use proc_macro2::{Span, TokenStream};
    use syn::Type;

    use super::live::{
        is_postgres_url, load_live_schema, prepare_live_postgres, prepare_live_sqlite,
        resolve_live_url,
    };
    use super::snapshot::{
        build_snapshot_tracker, load_snapshot, resolve_snapshot_path, SnapshotSchema,
    };
    use super::sql_parser::check_inline_sql_against_snapshot;
    use super::type_check::{
        check_deletable_against, check_filterable_against, check_from_row_against,
        check_insertable_against, check_queryable_against, check_updateable_against,
    };
    use super::{QueryableCheck, UpdateableCheck};
    use crate::ident::FieldInfo;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum SchemaCheckMode {
        Off,
        Snapshot,
        Live,
    }

    enum ActiveContext {
        Off,
        Snapshot {
            schema: Arc<SnapshotSchema>,
            tracker: TokenStream,
        },
        Live {
            url: String,
            is_pg_url: bool,
            schema: Arc<SnapshotSchema>,
        },
    }

    fn detect_mode(span: Span) -> syn::Result<SchemaCheckMode> {
        let Ok(raw) = std::env::var("PARSQL_SCHEMA_CHECK") else {
            return Ok(SchemaCheckMode::Off);
        };
        let norm = raw.trim().to_ascii_lowercase();
        match norm.as_str() {
            "" | "off" | "0" | "false" => Ok(SchemaCheckMode::Off),
            "snapshot" => Ok(SchemaCheckMode::Snapshot),
            "live" => Ok(SchemaCheckMode::Live),
            other => Err(syn::Error::new(
                span,
                format!(
                    "invalid PARSQL_SCHEMA_CHECK='{other}': expected 'off', 'snapshot', or 'live'"
                ),
            )),
        }
    }

    fn load_context(span: Span) -> syn::Result<ActiveContext> {
        match detect_mode(span)? {
            SchemaCheckMode::Off => Ok(ActiveContext::Off),
            SchemaCheckMode::Snapshot => {
                let path = resolve_snapshot_path(span)?;
                let schema = load_snapshot(&path, span)?;
                let tracker = build_snapshot_tracker(&path);
                Ok(ActiveContext::Snapshot { schema, tracker })
            }
            SchemaCheckMode::Live => {
                let url = resolve_live_url(span)?;
                let is_pg = is_postgres_url(&url);
                let schema = load_live_schema(&url, is_pg, span)?;
                Ok(ActiveContext::Live {
                    url,
                    is_pg_url: is_pg,
                    schema,
                })
            }
        }
    }

    pub(crate) fn validate_insertable(
        table_raw: &str,
        fields: &[FieldInfo],
        on_conflict_targets: &[String],
        on_conflict_update_cols: &[String],
        returning_cols: &[String],
        span: Span,
    ) -> syn::Result<TokenStream> {
        match load_context(span)? {
            ActiveContext::Off => Ok(TokenStream::new()),
            ActiveContext::Snapshot { schema, tracker } => {
                check_insertable_against(
                    &schema,
                    table_raw,
                    fields,
                    on_conflict_targets,
                    on_conflict_update_cols,
                    returning_cols,
                    span,
                )?;
                Ok(tracker)
            }
            ActiveContext::Live { schema, .. } => {
                check_insertable_against(
                    &schema,
                    table_raw,
                    fields,
                    on_conflict_targets,
                    on_conflict_update_cols,
                    returning_cols,
                    span,
                )?;
                Ok(TokenStream::new())
            }
        }
    }

    pub(crate) fn validate_updateable(spec: &UpdateableCheck<'_>) -> syn::Result<TokenStream> {
        match load_context(spec.span)? {
            ActiveContext::Off => Ok(TokenStream::new()),
            ActiveContext::Snapshot { schema, tracker } => {
                check_updateable_against(&schema, spec)?;
                Ok(tracker)
            }
            ActiveContext::Live { schema, .. } => {
                check_updateable_against(&schema, spec)?;
                Ok(TokenStream::new())
            }
        }
    }

    pub(crate) fn validate_deletable(
        table_raw: &str,
        where_clause: Option<&str>,
        returning_cols: &[String],
        scoped_cols: &[(String, Span)],
        span: Span,
    ) -> syn::Result<TokenStream> {
        match load_context(span)? {
            ActiveContext::Off => Ok(TokenStream::new()),
            ActiveContext::Snapshot { schema, tracker } => {
                check_deletable_against(
                    &schema,
                    table_raw,
                    where_clause,
                    returning_cols,
                    scoped_cols,
                    span,
                )?;
                Ok(tracker)
            }
            ActiveContext::Live { schema, .. } => {
                check_deletable_against(
                    &schema,
                    table_raw,
                    where_clause,
                    returning_cols,
                    scoped_cols,
                    span,
                )?;
                Ok(TokenStream::new())
            }
        }
    }

    pub(crate) fn validate_queryable(spec: &QueryableCheck<'_>) -> syn::Result<TokenStream> {
        match load_context(spec.span)? {
            ActiveContext::Off => Ok(TokenStream::new()),
            ActiveContext::Snapshot { schema, tracker } => {
                check_queryable_against(&schema, spec)?;
                Ok(tracker)
            }
            ActiveContext::Live { schema, .. } => {
                check_queryable_against(&schema, spec)?;
                Ok(TokenStream::new())
            }
        }
    }

    pub(crate) fn validate_filterable(
        table_raw: &str,
        has_joins: bool,
        filter_cols: &[(String, Span)],
        order_by_allowed: &[String],
        scoped_cols: &[(String, Span)],
        span: Span,
    ) -> syn::Result<TokenStream> {
        match load_context(span)? {
            ActiveContext::Off => Ok(TokenStream::new()),
            ActiveContext::Snapshot { schema, tracker } => {
                check_filterable_against(
                    &schema,
                    table_raw,
                    has_joins,
                    filter_cols,
                    order_by_allowed,
                    scoped_cols,
                    span,
                )?;
                Ok(tracker)
            }
            ActiveContext::Live { schema, .. } => {
                check_filterable_against(
                    &schema,
                    table_raw,
                    has_joins,
                    filter_cols,
                    order_by_allowed,
                    scoped_cols,
                    span,
                )?;
                Ok(TokenStream::new())
            }
        }
    }

    pub(crate) fn validate_from_row(
        table_opt: Option<(&str, Span)>,
        fields: &[FieldInfo],
        span: Span,
    ) -> syn::Result<TokenStream> {
        let Some((table_raw, t_span)) = table_opt else {
            return Ok(TokenStream::new());
        };
        match load_context(span)? {
            ActiveContext::Off => Ok(TokenStream::new()),
            ActiveContext::Snapshot { schema, tracker } => {
                check_from_row_against(&schema, table_raw, fields, t_span)?;
                Ok(tracker)
            }
            ActiveContext::Live { schema, .. } => {
                check_from_row_against(&schema, table_raw, fields, t_span)?;
                Ok(TokenStream::new())
            }
        }
    }

    pub(crate) fn validate_inline_sql(
        sql_pg: &str,
        sql_sq: &str,
        is_sqlite: bool,
        _is_query: bool,
        result_ty: Option<&Type>,
        span: Span,
    ) -> syn::Result<TokenStream> {
        match load_context(span)? {
            ActiveContext::Off => Ok(TokenStream::new()),
            ActiveContext::Snapshot { schema, tracker } => {
                let sql = if is_sqlite { sql_sq } else { sql_pg };
                check_inline_sql_against_snapshot(&schema, sql, result_ty, span)?;
                Ok(tracker)
            }
            ActiveContext::Live { url, is_pg_url, .. } => {
                if is_sqlite && !is_pg_url {
                    prepare_live_sqlite(&url, sql_sq, span)?;
                } else if !is_sqlite && is_pg_url {
                    prepare_live_postgres(&url, sql_pg, span)?;
                }
                Ok(TokenStream::new())
            }
        }
    }
}

#[cfg(not(feature = "schema-check"))]
mod disabled {
    use proc_macro2::{Span, TokenStream};

    use super::{QueryableCheck, UpdateableCheck};
    use crate::ident::FieldInfo;

    #[inline]
    pub(crate) fn validate_insertable(
        _table_raw: &str,
        _fields: &[FieldInfo],
        _on_conflict_targets: &[String],
        _on_conflict_update_cols: &[String],
        _returning_cols: &[String],
        _span: Span,
    ) -> syn::Result<TokenStream> {
        Ok(TokenStream::new())
    }

    #[inline]
    pub(crate) fn validate_updateable(_spec: &UpdateableCheck<'_>) -> syn::Result<TokenStream> {
        Ok(TokenStream::new())
    }

    #[inline]
    pub(crate) fn validate_deletable(
        _table_raw: &str,
        _where_clause: Option<&str>,
        _returning_cols: &[String],
        _scoped_cols: &[(String, Span)],
        _span: Span,
    ) -> syn::Result<TokenStream> {
        Ok(TokenStream::new())
    }

    #[inline]
    pub(crate) fn validate_queryable(_spec: &QueryableCheck<'_>) -> syn::Result<TokenStream> {
        Ok(TokenStream::new())
    }

    #[inline]
    pub(crate) fn validate_filterable(
        _table_raw: &str,
        _has_joins: bool,
        _filter_cols: &[(String, Span)],
        _order_by_allowed: &[String],
        _scoped_cols: &[(String, Span)],
        _span: Span,
    ) -> syn::Result<TokenStream> {
        Ok(TokenStream::new())
    }

    #[inline]
    pub(crate) fn validate_from_row(
        _table_opt: Option<(&str, Span)>,
        _fields: &[FieldInfo],
        _span: Span,
    ) -> syn::Result<TokenStream> {
        Ok(TokenStream::new())
    }

    #[inline]
    pub(crate) fn validate_inline_sql(
        _sql_pg: &str,
        _sql_sq: &str,
        _is_sqlite: bool,
        _is_query: bool,
        _result_ty: Option<&syn::Type>,
        _span: Span,
    ) -> syn::Result<TokenStream> {
        Ok(TokenStream::new())
    }
}

#[cfg(feature = "schema-check")]
pub(crate) use enabled::{
    validate_deletable, validate_filterable, validate_from_row, validate_inline_sql,
    validate_insertable, validate_queryable, validate_updateable,
};

#[cfg(not(feature = "schema-check"))]
pub(crate) use disabled::{
    validate_deletable, validate_filterable, validate_from_row, validate_inline_sql,
    validate_insertable, validate_queryable, validate_updateable,
};

#[cfg(all(test, feature = "schema-check"))]
mod tests {
    use proc_macro2::Span;
    use syn::parse_quote;

    #[cfg(feature = "schema-check-sqlite")]
    use super::live::introspect_sqlite_conn;
    use super::snapshot::SnapshotSchema;
    use super::sql_parser::check_inline_sql_against_snapshot;
    use super::type_check::{
        check_deletable_against, check_filterable_against, check_from_row_against,
        check_queryable_against, check_updateable_against,
    };
    use super::{QueryableCheck, UpdateableCheck};
    use crate::ident::collect_field_infos;

    fn sample_snapshot() -> SnapshotSchema {
        serde_json::from_str(
            r#"{
              "schema_version": 1,
              "dialect": "sqlite",
              "tables": [
                {
                  "schema": "main",
                  "name": "users",
                  "columns": [
                    { "name": "id", "data_type": "INTEGER", "nullable": false, "is_primary_key": true },
                    { "name": "email", "data_type": "TEXT", "nullable": false, "is_primary_key": false },
                    { "name": "bio", "data_type": "TEXT", "nullable": true, "is_primary_key": false },
                    { "name": "active", "data_type": "INTEGER", "nullable": false, "is_primary_key": false },
                    { "name": "prefs", "data_type": "TEXT", "nullable": false, "is_primary_key": false },
                    { "name": "role_id", "data_type": "INTEGER", "nullable": false, "is_primary_key": false }
                  ]
                },
                {
                  "schema": "main",
                  "name": "roles",
                  "columns": [
                    { "name": "id", "data_type": "INTEGER", "nullable": false, "is_primary_key": true },
                    { "name": "name", "data_type": "TEXT", "nullable": false, "is_primary_key": false },
                    { "name": "uid", "data_type": "INTEGER", "nullable": false, "is_primary_key": false }
                  ]
                },
                {
                  "schema": "main",
                  "name": "other",
                  "columns": [
                    { "name": "id", "data_type": "INTEGER", "nullable": false, "is_primary_key": true },
                    { "name": "uid", "data_type": "INTEGER", "nullable": false, "is_primary_key": false }
                  ]
                }
              ]
            }"#,
        )
        .unwrap()
    }

    #[test]
    fn test_snapshot_from_row_validation_ok_and_errors() {
        let schema = sample_snapshot();

        let good_input: syn::DeriveInput = parse_quote! {
            struct GoodUser {
                id: i64,
                email: String,
                bio: Option<String>,
                #[column(bool_int)]
                active: bool,
                #[column(json)]
                prefs: MyPrefs,
            }
        };
        let good_fields = collect_field_infos(&good_input).unwrap();
        assert!(check_from_row_against(&schema, "users", &good_fields, Span::call_site()).is_ok());

        // Missing table
        assert!(
            check_from_row_against(&schema, "missing_tbl", &good_fields, Span::call_site())
                .is_err()
        );

        // Missing column
        let missing_col: syn::DeriveInput = parse_quote! {
            struct BadCol {
                nope: String,
            }
        };
        let err = check_from_row_against(
            &schema,
            "users",
            &collect_field_infos(&missing_col).unwrap(),
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("does not exist on table 'users'"));

        // Nullable column mapped to non-Option
        let null_mismatch: syn::DeriveInput = parse_quote! {
            struct NullMismatch {
                bio: String,
            }
        };
        let err = check_from_row_against(
            &schema,
            "users",
            &collect_field_infos(&null_mismatch).unwrap(),
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("nullable"));

        // Type mismatch (email TEXT mapped to i64)
        let type_mismatch: syn::DeriveInput = parse_quote! {
            struct TypeMismatch {
                email: i64,
            }
        };
        let err = check_from_row_against(
            &schema,
            "users",
            &collect_field_infos(&type_mismatch).unwrap(),
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("incompatible"));
    }

    #[test]
    fn test_snapshot_inline_sql_and_crud_validation() {
        let schema = sample_snapshot();

        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT id, email FROM users WHERE active = ?1",
            None,
            Span::call_site()
        )
        .is_ok());

        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT id, nonexistent FROM users WHERE email = ?1",
            None,
            Span::call_site()
        )
        .is_err());

        assert!(check_inline_sql_against_snapshot(
            &schema,
            "UPDATE users SET bio = ?1 WHERE ghost_col = ?2",
            None,
            Span::call_site()
        )
        .is_err());

        // UPDATE ... RETURNING & INSERT ... ON CONFLICT ... RETURNING validation
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "UPDATE users SET bio = $1 WHERE id = $2 RETURNING id, email",
            None,
            Span::call_site()
        )
        .is_ok());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "UPDATE users SET bio = $1 WHERE id = $2 RETURNING bad_ret_col",
            None,
            Span::call_site()
        )
        .is_err());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "INSERT INTO users (email, active) VALUES ($1, $2) ON CONFLICT (email) DO UPDATE SET active = EXCLUDED.active RETURNING id",
            Some(&parse_quote!(i64)),
            Span::call_site()
        )
        .is_ok());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "INSERT INTO users (email, active) VALUES ($1, $2) ON CONFLICT (missing_key) DO UPDATE SET active = EXCLUDED.active",
            None,
            Span::call_site()
        )
        .is_err());

        // Single-table alias + ORDER BY validation
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.email FROM users u WHERE u.active = $1 ORDER BY u.id DESC",
            Some(&parse_quote!(String)),
            Span::call_site()
        )
        .is_ok());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.email FROM users u ORDER BY u.missing_order ASC",
            None,
            Span::call_site()
        )
        .is_err());

        // Offline scalar nullability & type compatibility checks
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT bio FROM users WHERE id = $1",
            Some(&parse_quote!(String)),
            Span::call_site()
        )
        .is_err());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT bio FROM users WHERE id = $1",
            Some(&parse_quote!(Option<String>)),
            Span::call_site()
        )
        .is_ok());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT email FROM users WHERE id = $1",
            Some(&parse_quote!(i64)),
            Span::call_site()
        )
        .is_err());

        // Joins pass cleanly in snapshot mode without false positives
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.id FROM users u JOIN other o ON o.uid = u.id",
            None,
            Span::call_site()
        )
        .is_ok());

        // v0.6.0: ORDER BY CASE WHEN ..., DELETE ... USING, correlated EXISTS, UPDATE SET subquery, SQLite rowid, tuples
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT id, email FROM users WHERE id <> $1 ORDER BY CASE WHEN LOWER(email) = LOWER($2) THEN 0 ELSE 1 END, email ASC",
            None,
            Span::call_site()
        )
        .is_ok());

        assert!(check_inline_sql_against_snapshot(
            &schema,
            "DELETE FROM users u USING other o WHERE u.id = o.uid",
            None,
            Span::call_site()
        )
        .is_ok());

        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT (EXISTS(SELECT 1 FROM other o WHERE o.uid = u.id) OR EXISTS(SELECT 1 FROM roles r WHERE r.uid = u.id)) FROM users u WHERE u.id = $1",
            None,
            Span::call_site()
        )
        .is_ok());

        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.id, u.email, EXISTS(SELECT 1 FROM other o WHERE o.uid = u.id) AS is_linked FROM users u WHERE u.id <> $1 ORDER BY is_linked DESC, u.email ASC",
            None,
            Span::call_site()
        )
        .is_ok());

        assert!(check_inline_sql_against_snapshot(
            &schema,
            "UPDATE users SET bio = (SELECT COUNT(*)::TEXT FROM other WHERE uid = $1) WHERE id = $1 RETURNING bio",
            Some(&parse_quote!(Option<String>)),
            Span::call_site()
        )
        .is_ok());

        assert!(check_inline_sql_against_snapshot(
            &schema,
            "UPDATE users SET missing_col = (SELECT 1) WHERE id = $1",
            None,
            Span::call_site()
        )
        .is_err());

        // SQLite implicit rowid column
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT id, email FROM users ORDER BY id ASC, rowid ASC",
            None,
            Span::call_site()
        )
        .is_ok());

        // Tuple projection nullability & type compatibility
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT id, bio FROM users WHERE id = $1",
            Some(&parse_quote!((i64, String))),
            Span::call_site()
        )
        .is_err());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT id, bio FROM users WHERE id = $1",
            Some(&parse_quote!((i64, Option<String>))),
            Span::call_site()
        )
        .is_ok());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT id, email FROM users WHERE id = $1",
            Some(&parse_quote!((i64, i64))),
            Span::call_site()
        )
        .is_err());
    }

    #[test]
    fn test_snapshot_aliased_cols_and_join_validation() {
        let schema = sample_snapshot();

        // Valid aliased wildcard + joined column
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.*, r.name FROM users u JOIN roles r ON r.id = u.role_id",
            Some(&parse_quote!(UserWithRole)),
            Span::call_site()
        )
        .is_ok());

        // Valid multi-clause JOIN with WHERE + ORDER BY + AS aliases
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.*, r.name AS role_name FROM users AS u LEFT OUTER JOIN roles AS r ON r.id = u.role_id WHERE u.active = $1 ORDER BY u.id DESC, role_name ASC",
            Some(&parse_quote!(UserWithRole)),
            Span::call_site()
        )
        .is_ok());

        // Valid single-table aliased and unaliased table.*
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.* FROM users u WHERE u.id = $1",
            None,
            Span::call_site()
        )
        .is_ok());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT users.* FROM users",
            None,
            Span::call_site()
        )
        .is_ok());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT \"u\".* FROM \"main\".\"users\" AS \"u\" WHERE \"u\".\"id\" = $1",
            None,
            Span::call_site()
        )
        .is_ok());

        // Nonexistent table alias in alias.* fails (both JOIN and single-table)
        let err = check_inline_sql_against_snapshot(
            &schema,
            "SELECT bogus.*, r.name FROM users u JOIN roles r ON r.id = u.role_id",
            None,
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("bogus"), "got: {err}");

        let err = check_inline_sql_against_snapshot(
            &schema,
            "SELECT bogus.* FROM users u WHERE u.id = $1",
            None,
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("bogus"), "got: {err}");

        let err = check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.* FROM users",
            None,
            Span::call_site(),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("unknown table or alias 'u'"),
            "got: {err}"
        );

        // Nonexistent column on joined table or wrong table qualifier fails
        let err = check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.*, r.missing_col FROM users u JOIN roles r ON r.id = u.role_id",
            None,
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("missing_col"), "got: {err}");

        let err = check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.*, u.name FROM users u JOIN roles r ON r.id = u.role_id",
            None,
            Span::call_site(),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("does not exist on table 'users'"),
            "got: {err}"
        );

        // Nonexistent column in ON clause fails
        let err = check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.*, r.name FROM users u JOIN roles r ON r.id = u.missing_fk",
            None,
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("missing_fk"), "got: {err}");

        // Nonexistent joined table fails
        let err = check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.*, r.name FROM users u JOIN missing_tbl r ON r.id = u.role_id",
            None,
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("missing_tbl"), "got: {err}");

        // Derived subquery table alias works alongside validated u.* while bogus.* still fails
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT u.*, sub.cnt FROM users u JOIN (SELECT id, COUNT(*) AS cnt FROM roles GROUP BY id) sub ON sub.id = u.role_id",
            None,
            Span::call_site(),
        )
        .is_ok());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT bogus.*, sub.cnt FROM users u JOIN (SELECT id, COUNT(*) AS cnt FROM roles GROUP BY id) sub ON sub.id = u.role_id",
            None,
            Span::call_site(),
        )
        .is_err());
    }

    #[test]
    fn test_snapshot_updateable_deletable_returning_and_update_expr_validation() {
        let schema = sample_snapshot();
        let upd_input: syn::DeriveInput = parse_quote! {
            struct UpdUser {
                id: i64,
                email: String,
            }
        };
        let upd_fields = collect_field_infos(&upd_input).unwrap();

        // Valid returning & update_expr columns on Updateable
        assert!(check_updateable_against(
            &schema,
            &UpdateableCheck {
                table_raw: "users",
                update_cols: &["email".to_string()],
                update_expr_cols: &["active".to_string()],
                where_clause: Some("id = :id"),
                returning_cols: &["id".to_string(), "email".to_string()],
                scoped_cols: &[("role_id".to_string(), Span::call_site())],
                fields: &upd_fields,
                span: Span::call_site(),
            },
        )
        .is_ok());

        // Invalid returning column on Updateable
        let err = check_updateable_against(
            &schema,
            &UpdateableCheck {
                table_raw: "users",
                update_cols: &["email".to_string()],
                update_expr_cols: &[],
                where_clause: Some("id = :id"),
                returning_cols: &["ghost_ret".to_string()],
                scoped_cols: &[],
                fields: &upd_fields,
                span: Span::call_site(),
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("ghost_ret"));

        // Invalid update_expr LHS column on Updateable
        let err = check_updateable_against(
            &schema,
            &UpdateableCheck {
                table_raw: "users",
                update_cols: &["email".to_string()],
                update_expr_cols: &["ghost_set".to_string()],
                where_clause: Some("id = :id"),
                returning_cols: &[],
                scoped_cols: &[],
                fields: &upd_fields,
                span: Span::call_site(),
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("ghost_set"));

        // Valid returning column on Deletable
        assert!(check_deletable_against(
            &schema,
            "users",
            Some("id = :id"),
            &["id".to_string(), "email".to_string()],
            &[("role_id".to_string(), Span::call_site())],
            Span::call_site(),
        )
        .is_ok());

        // Invalid returning column on Deletable
        let err = check_deletable_against(
            &schema,
            "users",
            Some("id = :id"),
            &["missing_ret".to_string()],
            &[],
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("missing_ret"));

        // Missing scoped column rejected across Updateable, Deletable, Queryable, Filterable
        let err = check_updateable_against(
            &schema,
            &UpdateableCheck {
                table_raw: "users",
                update_cols: &["email".to_string()],
                update_expr_cols: &[],
                where_clause: Some("id = :id"),
                returning_cols: &[],
                scoped_cols: &[("missing_scope".to_string(), Span::call_site())],
                fields: &upd_fields,
                span: Span::call_site(),
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("missing_scope"));

        let err = check_deletable_against(
            &schema,
            "users",
            Some("id = :id"),
            &[],
            &[("missing_scope".to_string(), Span::call_site())],
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("missing_scope"));

        assert!(check_queryable_against(
            &schema,
            &QueryableCheck {
                table_raw: "users",
                select_clause: "id, email",
                has_joins: false,
                has_custom_select: true,
                where_clause: Some("id = :id AND role_id = :role_id"),
                scoped_cols: &[("role_id".to_string(), Span::call_site())],
                span: Span::call_site(),
            },
        )
        .is_ok());
        let err = check_queryable_against(
            &schema,
            &QueryableCheck {
                table_raw: "users",
                select_clause: "id, email",
                has_joins: false,
                has_custom_select: true,
                where_clause: Some("id = :id"),
                scoped_cols: &[("missing_scope".to_string(), Span::call_site())],
                span: Span::call_site(),
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("missing_scope"));

        assert!(check_filterable_against(
            &schema,
            "users",
            false,
            &[("email".to_string(), Span::call_site())],
            &["id".to_string()],
            &[("role_id".to_string(), Span::call_site())],
            Span::call_site(),
        )
        .is_ok());
        let err = check_filterable_against(
            &schema,
            "users",
            false,
            &[("email".to_string(), Span::call_site())],
            &[],
            &[("missing_scope".to_string(), Span::call_site())],
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("missing_scope"));
    }

    #[cfg(feature = "schema-check-sqlite")]
    #[test]
    fn test_live_sqlite_prepare_and_introspection() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE orders (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, total INTEGER NOT NULL);",
        )
        .unwrap();
        let schema = introspect_sqlite_conn(&conn).unwrap();
        assert_eq!(schema.dialect, "sqlite");
        assert_eq!(schema.tables[0].name, "orders");
        assert!(conn
            .prepare("SELECT id, total FROM orders WHERE user_id = ?1")
            .is_ok());
        assert!(conn
            .prepare("SELECT missing_col FROM orders WHERE user_id = ?1")
            .is_err());
    }
}
