use quote::quote;
use syn::{parse_quote, DeriveInput};

use crate::deletable::expand_deletable;
use crate::filterable::expand_filterable;
use crate::inline_sql::{expand_inline_sql, InlineExecParser, InlineQueryParser};
use crate::queryable::expand_queryable;
use crate::updateable::expand_updateable;

#[test]
fn deletable_missing_or_whitespace_where_clause_rejected_with_exact_error() {
    let expected = "Deletable requires #[where_clause(\"...\")] to prevent accidental full-table deletes; add #[allow_full_table] if intentional";

    let missing: DeriveInput = parse_quote! {
        #[table("users")]
        struct DeleteAll {
            id: i64,
        }
    };
    let err = expand_deletable(&missing).unwrap_err();
    assert_eq!(err.to_string(), expected);

    let whitespace: DeriveInput = parse_quote! {
        #[table("users")]
        #[where_clause("   \t\n ")]
        struct DeleteWhitespace {
            id: i64,
        }
    };
    let err = expand_deletable(&whitespace).unwrap_err();
    assert_eq!(err.to_string(), expected);
}

#[test]
fn updateable_missing_or_whitespace_where_clause_rejected_with_exact_error() {
    let expected = "Updateable requires #[where_clause(\"...\")] or #[version] to prevent accidental full-table updates; add #[allow_full_table] if intentional";

    let missing: DeriveInput = parse_quote! {
        #[table("users")]
        #[update("name")]
        struct UpdateAll {
            name: String,
        }
    };
    let err = expand_updateable(&missing).unwrap_err();
    assert_eq!(err.to_string(), expected);

    let whitespace: DeriveInput = parse_quote! {
        #[table("users")]
        #[update("name")]
        #[where_clause("   \n ")]
        struct UpdateWhitespace {
            name: String,
        }
    };
    let err = expand_updateable(&whitespace).unwrap_err();
    assert_eq!(err.to_string(), expected);
}

#[test]
fn scope_missing_from_where_clause_on_queryable_updateable_deletable_and_option_on_filterable() {
    // Queryable: #[scope] without #[where_clause] and with #[where_clause] missing the scope column
    let q_no_where: DeriveInput = parse_quote! {
        #[table("users")]
        #[scope("tenant_id")]
        struct QueryNoWhere {
            id: i64,
        }
    };
    let err = expand_queryable(&q_no_where).unwrap_err();
    assert_eq!(
        err.to_string(),
        "Scoped column 'tenant_id' must be referenced in #[where_clause(...)]"
    );

    let q_missing_scope: DeriveInput = parse_quote! {
        #[table("users")]
        #[where_clause("id = :id")]
        struct QueryMissingScope {
            id: i64,
            #[scope]
            tenant_id: i64,
        }
    };
    let err = expand_queryable(&q_missing_scope).unwrap_err();
    assert_eq!(
        err.to_string(),
        "Scoped column 'tenant_id' must be referenced in #[where_clause(...)]"
    );

    // Updateable: #[scope] missing from #[where_clause]
    let u_missing_scope: DeriveInput = parse_quote! {
        #[table("users")]
        #[update("name")]
        #[where_clause("id = :id")]
        struct UpdateMissingScope {
            id: i64,
            name: String,
            #[scope]
            org_id: i64,
        }
    };
    let err = expand_updateable(&u_missing_scope).unwrap_err();
    assert_eq!(
        err.to_string(),
        "Scoped column 'org_id' must be referenced in #[where_clause(...)]"
    );

    // Deletable: #[scope] missing from #[where_clause]
    let d_missing_scope: DeriveInput = parse_quote! {
        #[table("users")]
        #[where_clause("id = :id")]
        #[scope("org_id")]
        struct DeleteMissingScope {
            id: i64,
            org_id: i64,
        }
    };
    let err = expand_deletable(&d_missing_scope).unwrap_err();
    assert_eq!(
        err.to_string(),
        "Scoped column 'org_id' must be referenced in #[where_clause(...)]"
    );

    // Filterable: Option<T> #[scope] field rejected on both SQLite and PostgreSQL
    let f_opt_scope: DeriveInput = parse_quote! {
        #[table("users")]
        struct FilterOptScope {
            #[scope]
            tenant_id: Option<i64>,
        }
    };
    for is_sqlite in [true, false] {
        let err = expand_filterable(&f_opt_scope, is_sqlite).unwrap_err();
        assert_eq!(
            err.to_string(),
            "#[scope] field 'tenant_id' on Filterable must not be Option<T> so the scope predicate cannot be skipped at runtime"
        );
    }
}

#[test]
fn queryable_conflicting_select_and_select_columns_rejected() {
    let input: DeriveInput = parse_quote! {
        #[table("users")]
        #[select("id, name")]
        #[select_columns]
        struct ConflictingSelect {
            id: i64,
            name: String,
        }
    };
    let err = expand_queryable(&input).unwrap_err();
    assert_eq!(
        err.to_string(),
        "`#[select_columns]` cannot be combined with `#[select(\"...\")]`"
    );
}

#[test]
fn inline_sql_missing_param_unused_binding_and_legacy_placeholders_rejected() {
    // Missing :param in bindings
    let q_missing: InlineQueryParser =
        syn::parse2(quote!("SELECT id FROM users WHERE id = :id AND active = :active" => i64, id = 1i64))
            .unwrap();
    let err = expand_inline_sql(q_missing.0, false, true).unwrap_err();
    assert_eq!(
        err.to_string(),
        "unknown parameter ':active': no matching field on struct"
    );

    let e_missing: InlineExecParser =
        syn::parse2(quote!("DELETE FROM users WHERE id = :missing_id")).unwrap();
    let err = expand_inline_sql(e_missing.0, true, false).unwrap_err();
    assert_eq!(
        err.to_string(),
        "unknown parameter ':missing_id': no matching field on struct"
    );

    // Unused binding
    let q_unused: InlineQueryParser =
        syn::parse2(quote!("SELECT id FROM users WHERE id = :id" => i64, id = 1i64, extra = 2i64))
            .unwrap();
    let err = expand_inline_sql(q_unused.0, false, true).unwrap_err();
    assert_eq!(
        err.to_string(),
        "unused SQL parameter binding 'extra': not referenced as :extra in SQL"
    );

    let e_unused: InlineExecParser =
        syn::parse2(quote!("DELETE FROM users", unused_arg = 1i64)).unwrap();
    let err = expand_inline_sql(e_unused.0, true, false).unwrap_err();
    assert_eq!(
        err.to_string(),
        "unused SQL parameter binding 'unused_arg': not referenced as :unused_arg in SQL"
    );

    // Legacy $1 rejection
    let q_legacy_dollar: InlineQueryParser =
        syn::parse2(quote!("SELECT id FROM users WHERE id = $1" => i64)).unwrap();
    let err = expand_inline_sql(q_legacy_dollar.0, false, true).unwrap_err();
    assert_eq!(
        err.to_string(),
        "legacy '$' placeholder is removed in v0.6.0; use named ':field_name' placeholders instead"
    );

    let e_legacy_dollar: InlineExecParser =
        syn::parse2(quote!("DELETE FROM users WHERE id = $1")).unwrap();
    let err = expand_inline_sql(e_legacy_dollar.0, false, false).unwrap_err();
    assert_eq!(
        err.to_string(),
        "legacy '$' placeholder is removed in v0.6.0; use named ':field_name' placeholders instead"
    );

    // Legacy ? rejection
    let q_legacy_q: InlineQueryParser =
        syn::parse2(quote!("SELECT id FROM users WHERE id = ?" => i64)).unwrap();
    let err = expand_inline_sql(q_legacy_q.0, true, true).unwrap_err();
    assert_eq!(
        err.to_string(),
        "legacy '?' placeholder is removed in v0.6.0; use named ':field_name' placeholders instead"
    );

    let e_legacy_q: InlineExecParser =
        syn::parse2(quote!("DELETE FROM users WHERE id = ?")).unwrap();
    let err = expand_inline_sql(e_legacy_q.0, true, false).unwrap_err();
    assert_eq!(
        err.to_string(),
        "legacy '?' placeholder is removed in v0.6.0; use named ':field_name' placeholders instead"
    );
}

#[cfg(feature = "schema-check")]
mod schema_check_snapshot_compile_fail_tests {
    use proc_macro2::Span;
    use syn::{parse_quote, DeriveInput};

    use crate::ident::collect_field_infos;
    use crate::schema_check::snapshot::SnapshotSchema;
    use crate::schema_check::sql_parser::check_inline_sql_against_snapshot;
    use crate::schema_check::type_check::{
        check_deletable_against, check_filterable_against, check_from_row_against,
        check_insertable_against, check_queryable_against, check_updateable_against,
    };
    use crate::schema_check::{QueryableCheck, UpdateableCheck};

    fn snapshot() -> SnapshotSchema {
        serde_json::from_str(
            r#"{
              "schema_version": 1,
              "dialect": "postgresql",
              "tables": [
                {
                  "schema": "public",
                  "name": "users",
                  "columns": [
                    { "name": "id", "data_type": "bigint", "nullable": false, "is_primary_key": true },
                    { "name": "email", "data_type": "text", "nullable": false, "is_primary_key": false },
                    { "name": "tenant_id", "data_type": "bigint", "nullable": false, "is_primary_key": false }
                  ]
                }
              ]
            }"#,
        )
        .unwrap()
    }

    #[test]
    fn snapshot_rejects_unknown_table_unknown_column_type_mismatch_and_unknown_scope() {
        let schema = snapshot();

        // Unknown table
        let user_input: DeriveInput = parse_quote! {
            struct GhostRow {
                id: i64,
            }
        };
        let fields = collect_field_infos(&user_input).unwrap();
        let err =
            check_from_row_against(&schema, "ghost_table", &fields, Span::call_site()).unwrap_err();
        assert_eq!(
            err.to_string(),
            "schema-check: table 'ghost_table' does not exist in schema"
        );

        let err = check_inline_sql_against_snapshot(
            &schema,
            "SELECT id FROM ghost_table WHERE id = $1",
            Some(&parse_quote!(i64)),
            Span::call_site(),
        )
        .unwrap_err();
        assert_eq!(
            err.to_string(),
            "schema-check: table 'ghost_table' does not exist in schema"
        );

        // Unknown column
        let bad_col_input: DeriveInput = parse_quote! {
            struct BadColRow {
                nonexistent_col: String,
            }
        };
        let bad_fields = collect_field_infos(&bad_col_input).unwrap();
        let err = check_insertable_against(
            &schema,
            "users",
            &bad_fields,
            &[],
            &[],
            &[],
            Span::call_site(),
        )
        .unwrap_err();
        assert_eq!(
            err.to_string(),
            "schema-check: column 'nonexistent_col' does not exist on table 'users'"
        );

        let err = check_inline_sql_against_snapshot(
            &schema,
            "SELECT nonexistent_col FROM users WHERE id = $1",
            None,
            Span::call_site(),
        )
        .unwrap_err();
        assert_eq!(
            err.to_string(),
            "schema-check: column 'nonexistent_col' does not exist on table 'users'"
        );

        // Type mismatch (FromRow + inline scalar)
        let mismatch_input: DeriveInput = parse_quote! {
            struct TypeMismatchRow {
                email: i64,
            }
        };
        let mismatch_fields = collect_field_infos(&mismatch_input).unwrap();
        let err = check_from_row_against(&schema, "users", &mismatch_fields, Span::call_site())
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "schema-check on 'users.email': Rust type `i64` may be incompatible with SQL column type 'text'"
        );

        let err = check_inline_sql_against_snapshot(
            &schema,
            "SELECT email FROM users WHERE id = $1",
            Some(&parse_quote!(i64)),
            Span::call_site(),
        )
        .unwrap_err();
        assert_eq!(
            err.to_string(),
            "schema-check on 'users.email': Rust type `i64` may be incompatible with SQL column type 'text'"
        );

        // Unknown scoped column rejection across Queryable, Updateable, Deletable, Filterable
        let expected_scope_err =
            "schema-check: column 'bad_scope' does not exist on table 'users'";

        let err = check_queryable_against(
            &schema,
            &QueryableCheck {
                table_raw: "users",
                select_clause: "id, email",
                has_joins: false,
                has_custom_select: true,
                where_clause: Some("id = :id"),
                scoped_cols: &[("bad_scope".to_string(), Span::call_site())],
                span: Span::call_site(),
            },
        )
        .unwrap_err();
        assert_eq!(err.to_string(), expected_scope_err);

        let valid_upd_input: DeriveInput = parse_quote! {
            struct ValidUpdRow {
                id: i64,
                email: String,
            }
        };
        let valid_upd_fields = collect_field_infos(&valid_upd_input).unwrap();
        let err = check_updateable_against(
            &schema,
            &UpdateableCheck {
                table_raw: "users",
                update_cols: &["email".to_string()],
                update_expr_cols: &[],
                where_clause: Some("id = :id"),
                returning_cols: &[],
                scoped_cols: &[("bad_scope".to_string(), Span::call_site())],
                fields: &valid_upd_fields,
                span: Span::call_site(),
            },
        )
        .unwrap_err();
        assert_eq!(err.to_string(), expected_scope_err);

        let err = check_deletable_against(
            &schema,
            "users",
            Some("id = :id"),
            &[],
            &[("bad_scope".to_string(), Span::call_site())],
            Span::call_site(),
        )
        .unwrap_err();
        assert_eq!(err.to_string(), expected_scope_err);

        let err = check_filterable_against(
            &schema,
            "users",
            false,
            &[("email".to_string(), Span::call_site())],
            &[],
            &[("bad_scope".to_string(), Span::call_site())],
            Span::call_site(),
        )
        .unwrap_err();
        assert_eq!(err.to_string(), expected_scope_err);
    }
}

#[test]
fn inline_sql_explicit_scoped_and_unscoped_validation() {
    // Valid scoped query with WHERE user_id = :user_id
    let valid_q: InlineQueryParser = syn::parse2(quote!(
        scoped("user_id") "SELECT id FROM vaults WHERE id = :id AND user_id = :user_id" => i64,
        id = 1i64,
        user_id = 2i64
    ))
    .unwrap();
    assert!(expand_inline_sql(valid_q.0, false, true).is_ok());

    // Valid scoped + owned in both modifier orders
    let valid_owned_first: InlineExecParser = syn::parse2(quote!(
        owned scoped("user_id") "UPDATE vaults SET name = :name WHERE id = :id AND user_id = :user_id",
        name = "x",
        id = 1i64,
        user_id = 2i64
    ))
    .unwrap();
    assert!(expand_inline_sql(valid_owned_first.0, true, false).is_ok());

    let valid_scoped_first: InlineExecParser = syn::parse2(quote!(
        scoped("user_id") owned "DELETE FROM vaults WHERE id = :id AND user_id = :user_id",
        id = 1i64,
        user_id = 2i64
    ))
    .unwrap();
    assert!(expand_inline_sql(valid_scoped_first.0, true, false).is_ok());

    // Missing WHERE -> compile error
    let missing_where: InlineQueryParser = syn::parse2(quote!(
        scoped("user_id") "SELECT id FROM vaults" => i64
    ))
    .unwrap();
    let err = expand_inline_sql(missing_where.0, false, true).unwrap_err();
    assert_eq!(
        err.to_string(),
        "Scoped column 'user_id' must be referenced in WHERE clause"
    );

    // WHERE missing user_id (or user_id only in comment / string literal) -> compile error
    let in_comment: InlineQueryParser = syn::parse2(quote!(
        scoped("user_id") "SELECT id FROM vaults WHERE id = :id AND note <> 'user_id' -- user_id" => i64,
        id = 1i64
    ))
    .unwrap();
    let err = expand_inline_sql(in_comment.0, true, true).unwrap_err();
    assert_eq!(
        err.to_string(),
        "Scoped column 'user_id' must be referenced in WHERE clause"
    );

    // Aggregate FILTER (WHERE user_id = ...) must NOT satisfy top-level WHERE requirement
    let only_filter_where: InlineQueryParser = syn::parse2(quote!(
        scoped("user_id") "SELECT COUNT(*) FILTER (WHERE user_id = :user_id) FROM vaults WHERE id = :id" => i64,
        user_id = 1i64,
        id = 2i64
    ))
    .unwrap();
    let err = expand_inline_sql(only_filter_where.0, false, true).unwrap_err();
    assert_eq!(
        err.to_string(),
        "Scoped column 'user_id' must be referenced in WHERE clause"
    );

    // Empty scoped() -> compile error
    let err = syn::parse2::<InlineQueryParser>(quote!(
        scoped() "SELECT id FROM vaults" => i64
    ))
    .err()
    .expect("empty scoped() should fail");
    assert_eq!(
        err.to_string(),
        "`scoped(...)` requires at least one column name"
    );

    // Conflicting scoped(...) and unscoped -> compile error
    let err = syn::parse2::<InlineExecParser>(quote!(
        scoped("user_id") unscoped "DELETE FROM vaults WHERE id = :id",
        id = 1i64
    ))
    .err()
    .expect("conflicting scoped + unscoped should fail");
    assert_eq!(
        err.to_string(),
        "cannot combine `scoped(...)` and `unscoped`"
    );
}

#[test]
fn scope_tables_toml_policy_enforces_inline_and_derive_with_allow_unscoped_opt_out() {
    let policy_toml = r#"
[scope.tables]
vaults = "user_id"
tenant_items = ["tenant_id", "user_id"]
"#;

    crate::scope_policy::with_test_scope_policy(policy_toml, || {
        // 1. Inline SELECT / UPDATE / DELETE without user_id -> rejected
        let q_bad: InlineQueryParser = syn::parse2(quote!(
            "SELECT id FROM vaults WHERE id = :id" => i64,
            id = 1i64
        ))
        .unwrap();
        let err = expand_inline_sql(q_bad.0, false, true).unwrap_err();
        assert!(err.to_string().contains("parsql.toml [scope.tables]"), "{err}");

        let e_bad: InlineExecParser = syn::parse2(quote!(
            "DELETE FROM vaults WHERE id = :id",
            id = 1i64
        ))
        .unwrap();
        let err = expand_inline_sql(e_bad.0, true, false).unwrap_err();
        assert!(err.to_string().contains("requires scope column 'user_id'"), "{err}");

        // 2. Inline WITH CTE + WHERE user_id = :u -> accepted
        let q_good: InlineQueryParser = syn::parse2(quote!(
            "WITH x AS (SELECT 1) SELECT id FROM vaults WHERE id = :id AND user_id = :user_id" => i64,
            id = 1i64,
            user_id = 2i64
        ))
        .unwrap();
        assert!(expand_inline_sql(q_good.0, false, true).is_ok());

        // 3. Inline `unscoped` opt-out -> accepted
        let q_unscoped: InlineQueryParser = syn::parse2(quote!(
            unscoped "SELECT COUNT(*) FROM vaults" => i64
        ))
        .unwrap();
        assert!(expand_inline_sql(q_unscoped.0, false, true).is_ok());

        // 4. INSERT on protected table is skipped by policy -> accepted
        let ins: InlineExecParser = syn::parse2(quote!(
            "INSERT INTO vaults (id) VALUES (:id)",
            id = 1i64
        ))
        .unwrap();
        assert!(expand_inline_sql(ins.0, true, false).is_ok());

        // 5. Derive Queryable / Updateable / Deletable / Filterable enforcement & #[allow_unscoped]
        let q_derive_bad: DeriveInput = parse_quote! {
            #[table("vaults")]
            #[where_clause("id = :id")]
            struct LoadVault { id: i64 }
        };
        assert!(expand_queryable(&q_derive_bad)
            .unwrap_err()
            .to_string()
            .contains("parsql.toml [scope.tables]"));

        let q_derive_opt_out: DeriveInput = parse_quote! {
            #[table("vaults")]
            #[where_clause("id = :id")]
            #[allow_unscoped]
            struct LoadVaultAdmin { id: i64 }
        };
        assert!(expand_queryable(&q_derive_opt_out).is_ok());

        let u_derive_bad: DeriveInput = parse_quote! {
            #[table("tenant_items")]
            #[update("title")]
            #[where_clause("id = :id AND tenant_id = :tenant_id")]
            struct UpdateItemPartialScope {
                id: i64,
                tenant_id: i64,
                title: String,
            }
        };
        assert!(expand_updateable(&u_derive_bad)
            .unwrap_err()
            .to_string()
            .contains("requires scope column 'user_id'"));

        let d_conflict: DeriveInput = parse_quote! {
            #[table("vaults")]
            #[where_clause("id = :id AND user_id = :user_id")]
            #[allow_unscoped]
            struct ConflictingUnscoped {
                id: i64,
                #[scope]
                user_id: i64,
            }
        };
        assert_eq!(
            expand_deletable(&d_conflict).unwrap_err().to_string(),
            "cannot combine `#[allow_unscoped]` with `#[scope]`"
        );

        let f_opt_bad: DeriveInput = parse_quote! {
            #[table("vaults")]
            struct VaultFilterBad {
                user_id: Option<i64>,
            }
        };
        assert!(expand_filterable(&f_opt_bad, true)
            .unwrap_err()
            .to_string()
            .contains("must not be Option<T>"));

        let f_good: DeriveInput = parse_quote! {
            #[table("vaults")]
            struct VaultFilterGood {
                user_id: i64,
                name: Option<String>,
            }
        };
        assert!(expand_filterable(&f_good, true).is_ok());
    });
}

#[test]
fn filterable_keyset_rejects_invalid_combinations_and_args() {
    let dup: DeriveInput = parse_quote! {
        #[table("posts")]
        struct DupKeyset {
            #[keyset(column = "id")]
            a: Keyset<i64>,
            #[keyset(column = "created_at")]
            b: Keyset<i64>,
        }
    };
    assert!(expand_filterable(&dup, true)
        .unwrap_err()
        .to_string()
        .contains("only one `#[keyset]` field is supported"));

    let with_sort: DeriveInput = parse_quote! {
        #[table("posts")]
        struct KeysetWithSort {
            #[sort]
            sort: Option<SortSpec>,
            #[keyset(column = "id")]
            cursor: Keyset<i64>,
        }
    };
    assert!(expand_filterable(&with_sort, false)
        .unwrap_err()
        .to_string()
        .contains("`#[keyset]` cannot be combined with `#[sort]`"));

    let with_paginate: DeriveInput = parse_quote! {
        #[table("posts")]
        struct KeysetWithPaginate {
            #[keyset(column = "id")]
            cursor: Keyset<i64>,
            #[paginate]
            page: Option<Pagination>,
        }
    };
    assert!(expand_filterable(&with_paginate, true)
        .unwrap_err()
        .to_string()
        .contains("`#[keyset]` cannot be combined with `#[paginate]`"));

    let bad_dir: DeriveInput = parse_quote! {
        #[table("posts")]
        struct BadDir {
            #[keyset(column = "id", direction = "sideways")]
            cursor: Keyset<i64>,
        }
    };
    assert!(expand_filterable(&bad_dir, true)
        .unwrap_err()
        .to_string()
        .contains("unknown keyset direction 'sideways'"));

    let too_many_cols: DeriveInput = parse_quote! {
        #[table("posts")]
        struct TooManyCols {
            #[keyset(columns = "a, b, c, d, e")]
            cursor: Keyset<(i64, i64, i64, i64, i64)>,
        }
    };
    assert!(expand_filterable(&too_many_cols, false)
        .unwrap_err()
        .to_string()
        .contains("at most 4 composite cursor columns"));
}
