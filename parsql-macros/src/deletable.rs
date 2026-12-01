use proc_macro::TokenStream;
use quote::quote;
use syn::{parse_macro_input, DeriveInput};

use crate::ident::{
    collect_field_infos, collect_scoped_columns, generate_returning_sql_query_impls,
    get_required_lit_str_attr, get_single_lit_str_attr, has_struct_flag_attr,
    parse_allow_unscoped_attr, parse_returning_and_result, quote_table_ref,
    validate_where_references_scoped_columns,
};
use crate::scope_policy::{resolve_derive_policy_columns, validate_derive_policy_where};
use crate::tokenizer::{tokenize_clause, ParamRegistry};

pub(crate) fn derive_deletable_impl(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_deletable(&input) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

pub(crate) fn expand_deletable(input: &DeriveInput) -> syn::Result<proc_macro2::TokenStream> {
    let struct_name = &input.ident;
    let struct_span = struct_name.span();
    let fields = collect_field_infos(input)?;
    let field_names: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();

    let (table_raw, table_span) = get_required_lit_str_attr(&input.attrs, "table", struct_span)?;
    let table_sql = quote_table_ref(&table_raw).map_err(|e| syn::Error::new(table_span, e))?;

    let returning_spec = parse_returning_and_result(&input.attrs)?;
    let returning_cols: Vec<String> = returning_spec
        .as_ref()
        .map(|s| s.cols.clone())
        .unwrap_or_default();
    let returning_sql: Option<String> = returning_spec.as_ref().map(|s| s.sql.clone());
    let result_ty = returning_spec.as_ref().and_then(|s| s.result_ty.as_ref());

    let where_clause = get_single_lit_str_attr(&input.attrs, "where_clause")?;
    let allow_full_table = has_struct_flag_attr(&input.attrs, "allow_full_table")?;
    let allow_unscoped = parse_allow_unscoped_attr(&input.attrs)?;
    let scoped_cols = collect_scoped_columns(&input.attrs, &fields)?;
    let (policy_scoped_cols, policy_tracker) =
        resolve_derive_policy_columns(&table_raw, allow_unscoped, &scoped_cols, table_span)?;
    let mut all_scoped_for_schema = scoped_cols.clone();
    all_scoped_for_schema.extend(policy_scoped_cols.iter().cloned());

    let schema_tracker = crate::schema_check::validate_deletable(
        &table_raw,
        where_clause.as_ref().map(|(s, _)| s.as_str()),
        &returning_cols,
        &all_scoped_for_schema,
        table_span,
    )?;
    let mut registry = ParamRegistry::new(1);
    let tokenized_where = if let Some((clause, span)) = where_clause {
        let trimmed = clause.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(tokenize_clause(trimmed, &field_names, &mut registry, span)?)
        }
    } else {
        None
    };

    validate_where_references_scoped_columns(
        &scoped_cols,
        tokenized_where.as_ref().map(|w| w.postgres.as_str()),
    )?;
    validate_derive_policy_where(
        &table_raw,
        &policy_scoped_cols,
        tokenized_where.as_ref().map(|w| w.postgres.as_str()),
    )?;

    if tokenized_where.is_none() && !allow_full_table {
        return Err(syn::Error::new(
            struct_span,
            "Deletable requires #[where_clause(\"...\")] to prevent accidental full-table deletes; add #[allow_full_table] if intentional",
        ));
    }

    let (mut pg_sql, mut sq_sql) = if let Some(w) = tokenized_where {
        (
            format!("DELETE FROM {table_sql} WHERE {}", w.postgres),
            format!("DELETE FROM {table_sql} WHERE {}", w.sqlite),
        )
    } else {
        let base = format!("DELETE FROM {table_sql}");
        (base.clone(), base)
    };

    if let Some(ref returning) = returning_sql {
        pg_sql.push(' ');
        pg_sql.push_str(returning);
        sq_sql.push(' ');
        sq_sql.push_str(returning);
    }

    let core_path = crate::crate_path::resolve_core_path();
    let (impl_generics, ty_generics, where_generics) = input.generics.split_for_impl();
    let sql_query_impls = generate_returning_sql_query_impls(
        struct_name,
        &input.generics,
        result_ty,
        &pg_sql,
        &sq_sql,
        &core_path,
    );

    Ok(quote! {
        #schema_tracker
        #policy_tracker
        impl #impl_generics #core_path::traits::SqlCommand<#core_path::dialect::Postgres> for #struct_name #ty_generics #where_generics {
            const SQL: &'static str = #pg_sql;
        }

        impl #impl_generics #core_path::traits::SqlCommand<#core_path::dialect::Sqlite> for #struct_name #ty_generics #where_generics {
            const SQL: &'static str = #sq_sql;
        }

        #sql_query_impls
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use syn::parse_quote;

    #[test]
    fn deletable_returning_and_result_emits_sql_query() {
        let input: DeriveInput = parse_quote! {
            #[table("users")]
            #[where_clause("id = :id")]
            #[returning("id, email")]
            #[result((i64, String))]
            struct DeleteUser {
                id: i64,
            }
        };
        let ts = expand_deletable(&input).expect("Deletable with returning + result should expand");
        let code = ts.to_string();
        assert!(code.contains("SqlCommand"), "got: {code}");
        assert!(code.contains("SqlQuery"), "got: {code}");
        assert!(code.contains("type Result = (i64 , String)"), "got: {code}");
        assert!(
            code.contains("DELETE FROM \\\"users\\\" WHERE id = $1 RETURNING \\\"id\\\", \\\"email\\\""),
            "got: {code}"
        );
        assert!(
            code.contains("DELETE FROM \\\"users\\\" WHERE id = ?1 RETURNING \\\"id\\\", \\\"email\\\""),
            "got: {code}"
        );
    }

    #[test]
    fn deletable_result_without_returning_fails() {
        let input: DeriveInput = parse_quote! {
            #[table("users")]
            #[where_clause("id = :id")]
            #[result(i64)]
            struct BadDelete {
                id: i64,
            }
        };
        let err = expand_deletable(&input).unwrap_err();
        assert!(err.to_string().contains("#[returning"));
    }

    #[test]
    fn deletable_without_where_clause_is_rejected() {
        let input: DeriveInput = parse_quote! {
            #[table("users")]
            struct UnsafeDeleteAll {
                id: i64,
            }
        };
        let err = expand_deletable(&input).unwrap_err();
        assert!(
            err.to_string()
                .contains("Deletable requires #[where_clause(\"...\")] to prevent accidental full-table deletes; add #[allow_full_table] if intentional"),
            "got: {err}"
        );

        let empty_where: DeriveInput = parse_quote! {
            #[table("users")]
            #[where_clause("   ")]
            struct EmptyWhereDelete {
                id: i64,
            }
        };
        assert!(expand_deletable(&empty_where).is_err());
    }

    #[test]
    fn deletable_with_allow_full_table_expands() {
        let input: DeriveInput = parse_quote! {
            #[table("users")]
            #[allow_full_table]
            struct PurgeUsers {}
        };
        let ts = expand_deletable(&input).expect("Deletable with #[allow_full_table] should expand");
        let code = ts.to_string();
        assert!(code.contains("DELETE FROM \\\"users\\\""), "got: {code}");
    }

    #[test]
    fn deletable_scope_valid_and_rejected() {
        let valid_struct_scope: DeriveInput = parse_quote! {
            #[table("items")]
            #[scope("tenant_id")]
            #[where_clause("id = :id AND tenant_id = :tenant_id")]
            struct ScopedDelete {
                id: i64,
                tenant_id: i64,
            }
        };
        assert!(expand_deletable(&valid_struct_scope).is_ok());

        let valid_field_scope: DeriveInput = parse_quote! {
            #[table("items")]
            #[where_clause("id = :id AND org_id = :org")]
            struct FieldScopedDelete {
                id: i64,
                #[scope]
                #[column("org_id")]
                org: i64,
            }
        };
        assert!(expand_deletable(&valid_field_scope).is_ok());

        let missing_where: DeriveInput = parse_quote! {
            #[table("items")]
            #[scope("tenant_id")]
            #[allow_full_table]
            struct MissingWhereScope {
                tenant_id: i64,
            }
        };
        let err = expand_deletable(&missing_where).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Scoped column 'tenant_id' must be referenced in #[where_clause(...)]"
        );

        let missing_col_in_where: DeriveInput = parse_quote! {
            #[table("items")]
            #[where_clause("id = :id -- tenant_id")]
            struct CommentBypassScope {
                id: i64,
                #[scope]
                tenant_id: i64,
            }
        };
        let err = expand_deletable(&missing_col_in_where).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Scoped column 'tenant_id' must be referenced in #[where_clause(...)]"
        );

        let param_name_only: DeriveInput = parse_quote! {
            #[table("items")]
            #[scope("tenant_id")]
            #[where_clause("other_col = :tenant_id")]
            struct ParamNameNotColumn {
                tenant_id: i64,
            }
        };
        let err = expand_deletable(&param_name_only).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Scoped column 'tenant_id' must be referenced in #[where_clause(...)]"
        );
    }
}
