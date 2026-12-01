use proc_macro::TokenStream;
use proc_macro2::Span;
use quote::quote;
use syn::{parse_macro_input, DeriveInput, Type};

use crate::ident::{
    collect_field_infos, collect_scoped_columns, get_multi_lit_str_attrs,
    get_optional_result_type_attr, get_optional_u64_attr, get_required_lit_str_attr,
    get_single_lit_str_attr, parse_allow_unscoped_attr, parse_select_columns_attr, quote_ident,
    quote_table_ref, validate_where_references_scoped_columns,
};
use crate::scope_policy::{resolve_derive_policy_columns, validate_derive_policy_where};
use crate::tokenizer::{tokenize_clause, ParamRegistry};

pub(crate) fn derive_queryable_impl(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_queryable(&input) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

pub(crate) fn expand_queryable(input: &DeriveInput) -> syn::Result<proc_macro2::TokenStream> {
    let struct_name = &input.ident;
    let struct_span = struct_name.span();
    let fields = collect_field_infos(input)?;
    let field_names: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();

    let (table_raw, table_span) = get_required_lit_str_attr(&input.attrs, "table", struct_span)?;
    let table_sql = quote_table_ref(&table_raw).map_err(|e| syn::Error::new(table_span, e))?;

    let parsed_result = get_optional_result_type_attr(&input.attrs)?;
    let has_custom_result = parsed_result.is_some();
    let result_ty: Type = if let Some((ty, _)) = parsed_result {
        ty
    } else {
        syn::parse_quote!(#struct_name)
    };

    let explicit_select = get_single_lit_str_attr(&input.attrs, "select")?;
    let mut select_columns_mode = parse_select_columns_attr(&input.attrs)?;
    let is_select_cols_alias = explicit_select
        .as_ref()
        .is_some_and(|(s, _)| s.trim() == ":cols");

    if select_columns_mode.is_some() && explicit_select.is_some() {
        return Err(syn::Error::new(
            struct_span,
            "`#[select_columns]` cannot be combined with `#[select(\"...\")]`",
        ));
    }

    if is_select_cols_alias {
        select_columns_mode = Some(None);
    }

    let has_custom_select = explicit_select.is_some() || select_columns_mode.is_some();
    let select_clause = if select_columns_mode.is_some() {
        ":cols".to_string()
    } else if let Some((sel, _)) = explicit_select {
        sel
    } else if has_custom_result {
        "*".to_string()
    } else {
        fields
            .iter()
            .map(|f| quote_ident(&f.column))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| syn::Error::new(struct_span, e))?
            .join(", ")
    };

    let joins = get_multi_lit_str_attrs(&input.attrs, "join")?;
    let where_clause = get_single_lit_str_attr(&input.attrs, "where_clause")?;
    let allow_unscoped = parse_allow_unscoped_attr(&input.attrs)?;
    let scoped_cols = collect_scoped_columns(&input.attrs, &fields)?;
    let (policy_scoped_cols, policy_tracker) =
        resolve_derive_policy_columns(&table_raw, allow_unscoped, &scoped_cols, table_span)?;
    let mut all_scoped_for_schema = scoped_cols.clone();
    all_scoped_for_schema.extend(policy_scoped_cols.iter().cloned());

    let schema_tracker = crate::schema_check::validate_queryable(&crate::schema_check::QueryableCheck {
        table_raw: &table_raw,
        select_clause: &select_clause,
        has_joins: !joins.is_empty(),
        has_custom_select,
        where_clause: where_clause.as_ref().map(|(s, _)| s.as_str()),
        scoped_cols: &all_scoped_for_schema,
        span: table_span,
    })?;
    let group_by = get_single_lit_str_attr(&input.attrs, "group_by")?;
    let having = get_single_lit_str_attr(&input.attrs, "having")?;
    let order_by = get_single_lit_str_attr(&input.attrs, "order_by")?;
    let limit = get_optional_u64_attr(&input.attrs, "limit")?;
    let offset = get_optional_u64_attr(&input.attrs, "offset")?;

    let distinct_attr = input
        .attrs
        .iter()
        .find(|attr| attr.path().is_ident("distinct"));
    let distinct_cols: Option<String> = if let Some(attr) = distinct_attr {
        match &attr.meta {
            syn::Meta::Path(_) => None,
            syn::Meta::List(_) => Some(attr.parse_args::<syn::LitStr>()?.value()),
            _ => {
                return Err(syn::Error::new_spanned(
                    attr,
                    "expected `#[distinct]` or `#[distinct(\"col1, col2\")]`",
                ));
            }
        }
    } else {
        None
    };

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

    let tokenized_having = if let Some((clause, span)) = having {
        let trimmed = clause.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(tokenize_clause(trimmed, &field_names, &mut registry, span)?)
        }
    } else {
        None
    };

    let mut pg_prefix = String::with_capacity(64);
    let mut sq_prefix = String::with_capacity(64);
    pg_prefix.push_str("SELECT ");
    sq_prefix.push_str("SELECT ");

    if distinct_attr.is_some() {
        if let Some(cols) = &distinct_cols {
            pg_prefix.push_str("DISTINCT ON (");
            pg_prefix.push_str(cols.trim());
            pg_prefix.push_str(") ");
            sq_prefix.push_str("DISTINCT ");
        } else {
            pg_prefix.push_str("DISTINCT ");
            sq_prefix.push_str("DISTINCT ");
        }
    }

    let mut pg_suffix = String::with_capacity(192);
    let mut sq_suffix = String::with_capacity(192);
    pg_suffix.push_str(" FROM ");
    sq_suffix.push_str(" FROM ");
    pg_suffix.push_str(&table_sql);
    sq_suffix.push_str(&table_sql);

    for (join, _) in &joins {
        let j = join.trim();
        if !j.is_empty() {
            pg_suffix.push(' ');
            pg_suffix.push_str(j);
            sq_suffix.push(' ');
            sq_suffix.push_str(j);
        }
    }

    if let Some(w) = &tokenized_where {
        pg_suffix.push_str(" WHERE ");
        pg_suffix.push_str(&w.postgres);
        sq_suffix.push_str(" WHERE ");
        sq_suffix.push_str(&w.sqlite);
    }

    if let Some((gb, _)) = &group_by {
        let gb = gb.trim();
        if !gb.is_empty() {
            pg_suffix.push_str(" GROUP BY ");
            pg_suffix.push_str(gb);
            sq_suffix.push_str(" GROUP BY ");
            sq_suffix.push_str(gb);
        }
    }

    if let Some(h) = &tokenized_having {
        pg_suffix.push_str(" HAVING ");
        pg_suffix.push_str(&h.postgres);
        sq_suffix.push_str(" HAVING ");
        sq_suffix.push_str(&h.sqlite);
    }

    if let Some((ob, _)) = &order_by {
        let ob = ob.trim();
        if !ob.is_empty() {
            pg_suffix.push_str(" ORDER BY ");
            pg_suffix.push_str(ob);
            sq_suffix.push_str(" ORDER BY ");
            sq_suffix.push_str(ob);
        }
    }

    if let Some(lim) = limit {
        use std::fmt::Write as _;
        let _ = write!(pg_suffix, " LIMIT {lim}");
        let _ = write!(sq_suffix, " LIMIT {lim}");
    } else if offset.is_some() {
        sq_suffix.push_str(" LIMIT -1");
    }

    if let Some(off) = offset {
        use std::fmt::Write as _;
        let _ = write!(pg_suffix, " OFFSET {off}");
        let _ = write!(sq_suffix, " OFFSET {off}");
    }

    let _ = Span::call_site();
    let core_path = crate::crate_path::resolve_core_path();
    let (impl_generics, ty_generics, where_generics) = input.generics.split_for_impl();

    let (pg_sql_expr, sq_sql_expr) = match select_columns_mode {
        Some(None) => {
            let pg_expr = quote! {{
                const __PARSQL_SQL_LEN: usize = #pg_prefix.len()
                    + <#result_ty as #core_path::traits::HasColumns>::COLUMNS.len()
                    + #pg_suffix.len();
                const __PARSQL_SQL_BUF: #core_path::query::ConstSqlBuf<__PARSQL_SQL_LEN> =
                    #core_path::query::ConstSqlBuf::new()
                        .push_str(#pg_prefix)
                        .push_str(<#result_ty as #core_path::traits::HasColumns>::COLUMNS)
                        .push_str(#pg_suffix);
                __PARSQL_SQL_BUF.as_str()
            }};
            let sq_expr = quote! {{
                const __PARSQL_SQL_LEN: usize = #sq_prefix.len()
                    + <#result_ty as #core_path::traits::HasColumns>::COLUMNS.len()
                    + #sq_suffix.len();
                const __PARSQL_SQL_BUF: #core_path::query::ConstSqlBuf<__PARSQL_SQL_LEN> =
                    #core_path::query::ConstSqlBuf::new()
                        .push_str(#sq_prefix)
                        .push_str(<#result_ty as #core_path::traits::HasColumns>::COLUMNS)
                        .push_str(#sq_suffix);
                __PARSQL_SQL_BUF.as_str()
            }};
            (pg_expr, sq_expr)
        }
        Some(Some(ref alias)) => {
            let quoted_alias = quote_ident(alias).map_err(|e| syn::Error::new(struct_span, e))?;
            let pg_expr = quote! {{
                const __PARSQL_SQL_LEN: usize = #pg_prefix.len()
                    + #core_path::query::ConstSqlBuf::<0>::prefixed_columns_len(
                        #quoted_alias,
                        <#result_ty as #core_path::traits::HasColumns>::COLUMN_NAMES
                    )
                    + #pg_suffix.len();
                const __PARSQL_SQL_BUF: #core_path::query::ConstSqlBuf<__PARSQL_SQL_LEN> =
                    #core_path::query::ConstSqlBuf::new()
                        .push_str(#pg_prefix)
                        .push_prefixed_columns(
                            #quoted_alias,
                            <#result_ty as #core_path::traits::HasColumns>::COLUMN_NAMES
                        )
                        .push_str(#pg_suffix);
                __PARSQL_SQL_BUF.as_str()
            }};
            let sq_expr = quote! {{
                const __PARSQL_SQL_LEN: usize = #sq_prefix.len()
                    + #core_path::query::ConstSqlBuf::<0>::prefixed_columns_len(
                        #quoted_alias,
                        <#result_ty as #core_path::traits::HasColumns>::COLUMN_NAMES
                    )
                    + #sq_suffix.len();
                const __PARSQL_SQL_BUF: #core_path::query::ConstSqlBuf<__PARSQL_SQL_LEN> =
                    #core_path::query::ConstSqlBuf::new()
                        .push_str(#sq_prefix)
                        .push_prefixed_columns(
                            #quoted_alias,
                            <#result_ty as #core_path::traits::HasColumns>::COLUMN_NAMES
                        )
                        .push_str(#sq_suffix);
                __PARSQL_SQL_BUF.as_str()
            }};
            (pg_expr, sq_expr)
        }
        None => {
            let sel = select_clause.trim();
            let pg_full = format!("{pg_prefix}{sel}{pg_suffix}");
            let sq_full = format!("{sq_prefix}{sel}{sq_suffix}");
            (quote!(#pg_full), quote!(#sq_full))
        }
    };

    Ok(quote! {
        #schema_tracker
        #policy_tracker
        impl #impl_generics #core_path::traits::SqlQuery<#core_path::dialect::Postgres> for #struct_name #ty_generics #where_generics {
            type Result = #result_ty;
            const SQL: &'static str = #pg_sql_expr;
        }

        impl #impl_generics #core_path::traits::SqlQuery<#core_path::dialect::Sqlite> for #struct_name #ty_generics #where_generics {
            type Result = #result_ty;
            const SQL: &'static str = #sq_sql_expr;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use syn::parse_quote;

    #[test]
    fn queryable_select_columns_alias_emits_prefixed_columns() {
        let input: DeriveInput = parse_quote! {
            #[table("users u")]
            #[result(User)]
            #[select_columns("u")]
            #[where_clause("u.active = :active")]
            struct AliasedUserQuery {
                active: bool,
            }
        };
        let ts = expand_queryable(&input).expect("Queryable with #[select_columns(\"u\")] should expand");
        let code = ts.to_string();
        assert!(code.contains("prefixed_columns_len"), "got: {code}");
        assert!(code.contains("push_prefixed_columns"), "got: {code}");
        assert!(code.contains("\"\\\"u\\\"\""), "got: {code}");
        assert!(code.contains("FROM \\\"users\\\" AS \\\"u\\\" WHERE u.active = $1"), "got: {code}");
        assert!(code.contains("FROM \\\"users\\\" AS \\\"u\\\" WHERE u.active = ?1"), "got: {code}");
    }

    #[test]
    fn queryable_sqlite_offset_without_limit_emits_limit_minus_one() {
        let input: DeriveInput = parse_quote! {
            #[table("users")]
            #[offset(15)]
            struct OffsetOnlyQuery {
                id: i64,
            }
        };
        let ts = expand_queryable(&input).expect("Queryable with offset only should expand");
        let code = ts.to_string();
        assert!(code.contains("FROM \\\"users\\\" OFFSET 15"), "got: {code}");
        assert!(code.contains("FROM \\\"users\\\" LIMIT -1 OFFSET 15"), "got: {code}");
    }

    #[test]
    fn queryable_sqlite_limit_and_offset_does_not_emit_limit_minus_one() {
        let input: DeriveInput = parse_quote! {
            #[table("users")]
            #[limit(10)]
            #[offset(15)]
            struct LimitOffsetQuery {
                id: i64,
            }
        };
        let ts = expand_queryable(&input).expect("Queryable with limit + offset should expand");
        let code = ts.to_string();
        assert!(!code.contains("LIMIT -1"), "got: {code}");
        assert!(code.contains("LIMIT 10 OFFSET 15"), "got: {code}");
    }

    #[test]
    fn queryable_scope_valid_and_rejected() {
        let valid_multi: DeriveInput = parse_quote! {
            #[table("items i")]
            #[result(Item)]
            #[scope("tenant_id", "workspace_id")]
            #[where_clause("i.tenant_id = :tenant_id AND i.workspace_id = :workspace_id")]
            struct ScopedQuery {
                tenant_id: i64,
                workspace_id: i64,
            }
        };
        assert!(expand_queryable(&valid_multi).is_ok());

        let valid_repeated_and_field: DeriveInput = parse_quote! {
            #[table("items")]
            #[result(Item)]
            #[scope("tenant_id")]
            #[where_clause("tenant_id = :tenant_id AND org_id = :org")]
            struct MixedScopedQuery {
                tenant_id: i64,
                #[scope]
                #[column("org_id")]
                org: i64,
            }
        };
        assert!(expand_queryable(&valid_repeated_and_field).is_ok());

        let missing_where: DeriveInput = parse_quote! {
            #[table("items")]
            #[result(Item)]
            #[scope("tenant_id")]
            struct UnscopedQuery {
                tenant_id: i64,
            }
        };
        let err = expand_queryable(&missing_where).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Scoped column 'tenant_id' must be referenced in #[where_clause(...)]"
        );

        let missing_second_col: DeriveInput = parse_quote! {
            #[table("items")]
            #[result(Item)]
            #[scope("tenant_id")]
            #[scope("org_id")]
            #[where_clause("tenant_id = :tenant_id")]
            struct PartialScopeQuery {
                tenant_id: i64,
                org_id: i64,
            }
        };
        let err = expand_queryable(&missing_second_col).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Scoped column 'org_id' must be referenced in #[where_clause(...)]"
        );

        let wrong_alias_prefix: DeriveInput = parse_quote! {
            #[table("items i")]
            #[result(Item)]
            #[scope("i.tenant_id")]
            #[where_clause("other.tenant_id = :tenant_id")]
            struct WrongAliasScopeQuery {
                tenant_id: i64,
            }
        };
        let err = expand_queryable(&wrong_alias_prefix).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Scoped column 'i.tenant_id' must be referenced in #[where_clause(...)]"
        );
    }
}
