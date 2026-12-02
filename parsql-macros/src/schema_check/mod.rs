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

    fn pg_broadcasts_snapshot() -> SnapshotSchema {
        serde_json::from_str(
            r#"{
              "schema_version": 1,
              "dialect": "postgresql",
              "tables": [
                {
                  "schema": "public",
                  "name": "broadcasts",
                  "columns": [
                    { "name": "id", "data_type": "uuid", "nullable": false, "is_primary_key": true },
                    { "name": "tenant_id", "data_type": "uuid", "nullable": false, "is_primary_key": false },
                    { "name": "peak_viewers", "data_type": "integer", "nullable": false, "is_primary_key": false },
                    { "name": "title", "data_type": "text", "nullable": false, "is_primary_key": false }
                  ]
                },
                {
                  "schema": "public",
                  "name": "other_table",
                  "columns": [
                    { "name": "id", "data_type": "uuid", "nullable": false, "is_primary_key": true },
                    { "name": "peak", "data_type": "integer", "nullable": false, "is_primary_key": false }
                  ]
                }
              ]
            }"#,
        )
        .unwrap()
    }

    #[test]
    fn test_snapshot_update_from_and_unnest_alias_columns() {
        let schema = pg_broadcasts_snapshot();

        // Valid UPDATE ... FROM UNNEST($1::uuid[], $2::int[]) AS v(id, peak) WHERE b.id = v.id
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "UPDATE broadcasts b SET peak_viewers = GREATEST(b.peak_viewers, v.peak) FROM UNNEST($1::uuid[], $2::int[]) AS v(id, peak) WHERE b.id = v.id",
            None,
            Span::call_site(),
        )
        .is_ok());

        // Named placeholder pipeline (:ids::uuid[], :peaks::int[]) via tokenize_clause + schema_check
        let fields = vec!["ids".to_string(), "peaks".to_string()];
        let mut reg = crate::tokenizer::ParamRegistry::new(1);
        let tok = crate::tokenizer::tokenize_clause(
            "UPDATE broadcasts b SET peak_viewers = GREATEST(b.peak_viewers, v.peak) FROM UNNEST(:ids::uuid[], :peaks::int[]) AS v(id, peak) WHERE b.id = v.id",
            &fields,
            &mut reg,
            Span::call_site(),
        )
        .unwrap();
        assert!(check_inline_sql_against_snapshot(
            &schema,
            &tok.postgres,
            None,
            Span::call_site(),
        )
        .is_ok());

        // Also valid if direct :ids::uuid[] is passed + ANY(:ids::uuid[]) + RETURNING b.id, v.peak
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "UPDATE broadcasts b SET peak_viewers = GREATEST(b.peak_viewers, v.peak) FROM UNNEST(:ids::uuid[], :peaks::int[]) AS v(id, peak) WHERE b.id = v.id AND b.id = ANY(:ids::uuid[]) RETURNING b.id, v.peak",
            None,
            Span::call_site(),
        )
        .is_ok());

        // Invalid target column in WHERE fails
        let err = check_inline_sql_against_snapshot(
            &schema,
            "UPDATE broadcasts b SET peak_viewers = GREATEST(b.peak_viewers, v.peak) FROM UNNEST($1::uuid[], $2::int[]) AS v(id, peak) WHERE b.nope = v.id",
            None,
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("b.nope"), "got: {err}");

        // Invalid virtual UNNEST alias column in WHERE fails
        let err = check_inline_sql_against_snapshot(
            &schema,
            "UPDATE broadcasts b SET peak_viewers = GREATEST(b.peak_viewers, v.peak) FROM UNNEST($1::uuid[], $2::int[]) AS v(id, peak) WHERE b.id = v.nope",
            None,
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("v.nope"), "got: {err}");

        // Invalid target or virtual column in SET RHS fails
        let err = check_inline_sql_against_snapshot(
            &schema,
            "UPDATE broadcasts b SET peak_viewers = GREATEST(b.bad_col, v.peak) FROM UNNEST($1::uuid[], $2::int[]) AS v(id, peak) WHERE b.id = v.id",
            None,
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("b.bad_col"), "got: {err}");

        let err = check_inline_sql_against_snapshot(
            &schema,
            "UPDATE broadcasts b SET peak_viewers = GREATEST(b.peak_viewers, v.bad_peak) FROM UNNEST($1::uuid[], $2::int[]) AS v(id, peak) WHERE b.id = v.id",
            None,
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("v.bad_peak"), "got: {err}");

        // Invalid virtual column in RETURNING fails
        let err = check_inline_sql_against_snapshot(
            &schema,
            "UPDATE broadcasts b SET peak_viewers = v.peak FROM UNNEST($1::uuid[], $2::int[]) AS v(id, peak) WHERE b.id = v.id RETURNING v.nope",
            None,
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("v.nope"), "got: {err}");

        // Invalid real table in UPDATE ... FROM bad_table t fails
        let err = check_inline_sql_against_snapshot(
            &schema,
            "UPDATE broadcasts b SET peak_viewers = t.peak FROM bad_table t WHERE b.id = t.id",
            None,
            Span::call_site(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("bad_table"), "got: {err}");

        // Valid UPDATE ... FROM real_table passes and checks columns
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "UPDATE broadcasts b SET peak_viewers = GREATEST(b.peak_viewers, o.peak) FROM other_table o WHERE b.id = o.id",
            None,
            Span::call_site(),
        )
        .is_ok());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "UPDATE broadcasts b SET peak_viewers = o.missing FROM other_table o WHERE b.id = o.id",
            None,
            Span::call_site(),
        )
        .is_err());

        // Valid SELECT ... FROM UNNEST(...) AS v(id, label) WHERE v.label = $3
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT v.id, v.label FROM UNNEST($1::int[], $2::text[]) AS v(id, label) WHERE v.label = $3",
            None,
            Span::call_site(),
        )
        .is_ok());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT v.id, v.nope FROM UNNEST($1::int[], $2::text[]) AS v(id, label) WHERE v.label = $3",
            None,
            Span::call_site(),
        )
        .is_err());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT v.id, v.label FROM UNNEST($1::int[], $2::text[]) AS v(id, label) WHERE v.nope = $3",
            None,
            Span::call_site(),
        )
        .is_err());

        // Subquery with column-alias list + WITH ORDINALITY
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT v.id, v.label FROM (SELECT id, title FROM broadcasts) AS v(id, label) WHERE v.label = $1",
            None,
            Span::call_site(),
        )
        .is_ok());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "SELECT v.item, v.idx FROM UNNEST($1::text[]) WITH ORDINALITY AS v(item, idx) WHERE v.idx > $2",
            None,
            Span::call_site(),
        )
        .is_ok());

        // UPDATE ... FROM with JOIN + ON, CASE WHEN, EXISTS subquery, and unaliased target table
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "UPDATE broadcasts b SET peak_viewers = CASE WHEN v.peak > b.peak_viewers THEN v.peak ELSE b.peak_viewers END, title = CASE WHEN EXISTS(SELECT 1 FROM other_table o WHERE o.id = b.id) THEN $3 ELSE b.title END FROM other_table o JOIN UNNEST($1::uuid[], $2::int[]) AS v(id, peak) ON v.id = o.id WHERE b.id = o.id",
            None,
            Span::call_site(),
        )
        .is_ok());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "UPDATE broadcasts SET peak_viewers = GREATEST(broadcasts.peak_viewers, v.peak) FROM UNNEST($1::uuid[], $2::int[]) AS v(id, peak) WHERE broadcasts.id = v.id",
            None,
            Span::call_site(),
        )
        .is_ok());
        assert!(check_inline_sql_against_snapshot(
            &schema,
            "UPDATE broadcasts b SET peak_viewers = v.peak FROM other_table o JOIN UNNEST($1::uuid[], $2::int[]) AS v(id, peak) ON v.nope = o.id WHERE b.id = o.id",
            None,
            Span::call_site(),
        )
        .is_err());
    }

    #[test]
    fn test_snapshot_update_from_unnest_scope_policy_compatibility() {
        use quote::quote;

        use crate::inline_sql::{expand_inline_sql, InlineExecParser};
        use crate::scope_policy::with_test_scope_policy;

        let schema = pg_broadcasts_snapshot();
        let policy_toml = "[scope.tables]\nbroadcasts = \"tenant_id\"\n";

        with_test_scope_policy(policy_toml, || {
            // 1. Plain UPDATE without scope column is rejected by [scope.tables]
            let plain_bad: InlineExecParser = syn::parse2(quote!(
                "UPDATE broadcasts SET peak_viewers = :peak WHERE id = :id",
                peak = 10i32,
                id = 1i64
            ))
            .unwrap();
            let err = expand_inline_sql(plain_bad.0, false, false).unwrap_err();
            assert!(
                err.to_string().contains("requires scope column 'tenant_id'"),
                "got: {err}"
            );

            // 2. UPDATE ... FROM UNNEST(...) without scope column is rejected by [scope.tables]
            let unnest_missing_scope: InlineExecParser = syn::parse2(quote!(
                "UPDATE broadcasts b SET peak_viewers = GREATEST(b.peak_viewers, v.peak) FROM UNNEST(:ids::uuid[], :peaks::int[]) AS v(id, peak) WHERE b.id = v.id",
                ids = ids,
                peaks = peaks
            ))
            .unwrap();
            let err = expand_inline_sql(unnest_missing_scope.0, false, false).unwrap_err();
            assert!(
                err.to_string().contains("requires scope column 'tenant_id'"),
                "got: {err}"
            );

            // 3. Attempting to reference scope column only on virtual UNNEST alias fails policy & snapshot
            let unnest_spoofed_alias: InlineExecParser = syn::parse2(quote!(
                "UPDATE broadcasts b SET peak_viewers = GREATEST(b.peak_viewers, v.peak) FROM UNNEST(:ids::uuid[], :peaks::int[]) AS v(id, peak) WHERE b.id = v.id AND v.tenant_id = :scope_val",
                ids = ids,
                peaks = peaks,
                scope_val = scope_val
            ))
            .unwrap();
            assert!(expand_inline_sql(unnest_spoofed_alias.0, false, false).is_err());
            assert!(check_inline_sql_against_snapshot(
                &schema,
                "UPDATE broadcasts b SET peak_viewers = GREATEST(b.peak_viewers, v.peak) FROM UNNEST($1::uuid[], $2::int[]) AS v(id, peak) WHERE b.id = v.id AND v.tenant_id = $3",
                None,
                Span::call_site(),
            )
            .is_err());

            // 4. `unscoped` opts out of policy while still passing schema-check snapshot validation
            let unnest_unscoped_sql = "UPDATE broadcasts b SET peak_viewers = GREATEST(b.peak_viewers, v.peak) FROM UNNEST(:ids::uuid[], :peaks::int[]) AS v(id, peak) WHERE b.id = v.id";
            let unnest_unscoped: InlineExecParser = syn::parse2(quote!(
                unscoped #unnest_unscoped_sql,
                ids = ids,
                peaks = peaks
            ))
            .unwrap();
            assert!(expand_inline_sql(unnest_unscoped.0, false, false).is_ok());

            // 5. `UPDATE ... FROM UNNEST(...) ... WHERE target.scope_col = :scope_val` passes both policy & snapshot
            let scoped_sql = "UPDATE broadcasts b SET peak_viewers = GREATEST(b.peak_viewers, v.peak) FROM UNNEST(:ids::uuid[], :peaks::int[]) AS v(id, peak) WHERE b.id = v.id AND b.tenant_id = :scope_val";
            let unnest_policy_ok: InlineExecParser = syn::parse2(quote!(
                #scoped_sql,
                ids = ids,
                peaks = peaks,
                scope_val = scope_val
            ))
            .unwrap();
            assert!(expand_inline_sql(unnest_policy_ok.0, false, false).is_ok());

            let unnest_explicit_scoped: InlineExecParser = syn::parse2(quote!(
                scoped("tenant_id") #scoped_sql,
                ids = ids,
                peaks = peaks,
                scope_val = scope_val
            ))
            .unwrap();
            assert!(expand_inline_sql(unnest_explicit_scoped.0, false, false).is_ok());

            assert!(check_inline_sql_against_snapshot(
                &schema,
                "UPDATE broadcasts b SET peak_viewers = GREATEST(b.peak_viewers, v.peak) FROM UNNEST($1::uuid[], $2::int[]) AS v(id, peak) WHERE b.id = v.id AND b.tenant_id = $3",
                None,
                Span::call_site(),
            )
            .is_ok());
        });

        // 6. Explicit `scoped("tenant_id")` rejects UPDATE ... FROM UNNEST(...) missing tenant_id even without policy
        let explicit_missing: InlineExecParser = syn::parse2(quote!(
            scoped("tenant_id") "UPDATE broadcasts b SET peak_viewers = v.peak FROM UNNEST(:ids::uuid[], :peaks::int[]) AS v(id, peak) WHERE b.id = v.id",
            ids = ids,
            peaks = peaks
        ))
        .unwrap();
        let err = expand_inline_sql(explicit_missing.0, false, false).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Scoped column 'tenant_id' must be referenced in WHERE clause"
        );
    }
}
