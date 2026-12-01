use std::fmt::Write as _;

use proc_macro::TokenStream;
use quote::quote;
use syn::{parse_macro_input, DeriveInput};

use crate::ident::{
    collect_field_infos, collect_scoped_columns, generate_returning_sql_query_impls,
    get_multi_lit_str_attrs, get_required_lit_str_attr, get_single_lit_str_attr,
    has_struct_flag_attr, parse_allow_unscoped_attr, parse_returning_and_result, quote_ident,
    quote_table_ref, resolve_update_fields, validate_simple_ident,
    validate_where_references_scoped_columns,
};
use crate::scope_policy::{resolve_derive_policy_columns, validate_derive_policy_where};
use crate::tokenizer::{tokenize_clause, ParamRegistry};

pub(crate) fn derive_updateable_impl(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_updateable(&input) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

fn extract_update_expr_lhs_columns(expr: &str) -> Vec<String> {
    let mut cols = Vec::new();
    let bytes = expr.as_bytes();
    let len = bytes.len();
    let mut start = 0usize;
    let mut depth = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0usize;

    while i <= len {
        let is_split = if i == len {
            true
        } else {
            let b = bytes[i];
            if in_single {
                if b == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                        continue;
                    }
                    in_single = false;
                }
                false
            } else if in_double {
                if b == b'"' {
                    if i + 1 < len && bytes[i + 1] == b'"' {
                        i += 2;
                        continue;
                    }
                    in_double = false;
                }
                false
            } else {
                match b {
                    b'\'' => {
                        in_single = true;
                        false
                    }
                    b'"' => {
                        in_double = true;
                        false
                    }
                    b'(' => {
                        depth += 1;
                        false
                    }
                    b')' => {
                        depth = depth.saturating_sub(1);
                        false
                    }
                    b',' if depth == 0 => true,
                    _ => false,
                }
            }
        };

        if is_split {
            let item = expr[start..i].trim();
            if let Some(eq_pos) = item.find('=') {
                let raw_lhs = item[..eq_pos].trim();
                let unquoted = raw_lhs
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .unwrap_or(raw_lhs)
                    .trim();
                if validate_simple_ident(unquoted).is_ok() {
                    cols.push(unquoted.to_string());
                }
            }
            start = i + 1;
        }
        i += 1;
    }

    cols
}

pub(crate) fn expand_updateable(input: &DeriveInput) -> syn::Result<proc_macro2::TokenStream> {
    let struct_name = &input.ident;
    let struct_span = struct_name.span();
    let fields = collect_field_infos(input)?;
    let field_names: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();

    let version_fields: Vec<_> = fields.iter().filter(|f| f.is_version).collect();
    if version_fields.len() > 1 {
        return Err(syn::Error::new_spanned(
            &version_fields[1].ident,
            "at most one `#[version]` field is allowed per Updateable struct",
        ));
    }
    let version_field = version_fields.into_iter().next();

    let (table_raw, table_span) = get_required_lit_str_attr(&input.attrs, "table", struct_span)?;
    let table_sql = quote_table_ref(&table_raw).map_err(|e| syn::Error::new(table_span, e))?;

    let (resolved_update_fields, update_span_ref) =
        resolve_update_fields(&input.attrs, &fields, struct_name, struct_span)?;
    let update_items: Vec<(String, bool)> = resolved_update_fields
        .into_iter()
        .map(|f| (f.column, f.column_spec.is_coalesce))
        .collect();

    let update_exprs: Vec<_> = get_multi_lit_str_attrs(&input.attrs, "update_expr")?
        .into_iter()
        .filter(|(s, _)| !s.trim().is_empty())
        .collect();

    if update_items.is_empty() && update_exprs.is_empty() && version_field.is_none() {
        return Err(syn::Error::new(
            struct_span,
            "Updateable requires `#[update(\"...\")]`, `#[update_expr(\"...\")]`, or a `#[version]` field",
        ));
    }

    let returning_spec = parse_returning_and_result(&input.attrs)?;
    let returning_cols: Vec<String> = returning_spec
        .as_ref()
        .map(|s| s.cols.clone())
        .unwrap_or_default();
    let returning_sql: Option<String> = returning_spec.as_ref().map(|s| s.sql.clone());
    let result_ty = returning_spec.as_ref().and_then(|s| s.result_ty.as_ref());

    let mut update_expr_cols = Vec::new();
    for (expr, _) in &update_exprs {
        update_expr_cols.extend(extract_update_expr_lhs_columns(expr.trim()));
    }

    let mut registry = ParamRegistry::new(update_items.len() + 1);
    let mut tokenized_exprs = Vec::with_capacity(update_exprs.len());
    for (expr, span) in update_exprs {
        tokenized_exprs.push(tokenize_clause(expr.trim(), &field_names, &mut registry, span)?);
    }

    let update_col_names: Vec<String> = update_items.iter().map(|(c, _)| c.clone()).collect();
    let where_clause = get_single_lit_str_attr(&input.attrs, "where_clause")?;
    let allow_full_table = has_struct_flag_attr(&input.attrs, "allow_full_table")?;
    let allow_unscoped = parse_allow_unscoped_attr(&input.attrs)?;
    let scoped_cols = collect_scoped_columns(&input.attrs, &fields)?;
    let (policy_scoped_cols, policy_tracker) =
        resolve_derive_policy_columns(&table_raw, allow_unscoped, &scoped_cols, table_span)?;
    let mut all_scoped_for_schema = scoped_cols.clone();
    all_scoped_for_schema.extend(policy_scoped_cols.iter().cloned());

    let schema_tracker = crate::schema_check::validate_updateable(&crate::schema_check::UpdateableCheck {
        table_raw: &table_raw,
        update_cols: &update_col_names,
        update_expr_cols: &update_expr_cols,
        where_clause: where_clause.as_ref().map(|(s, _)| s.as_str()),
        returning_cols: &returning_cols,
        scoped_cols: &all_scoped_for_schema,
        fields: &fields,
        span: table_span,
    })?;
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

    let version_pos = version_field.map(|vf| {
        let existing_len = update_items.len() + registry.params().len();
        (vf, existing_len + 1)
    });

    if tokenized_where.is_none() && version_pos.is_none() && !allow_full_table {
        return Err(syn::Error::new(
            struct_span,
            "Updateable requires #[where_clause(\"...\")] or #[version] to prevent accidental full-table updates; add #[allow_full_table] if intentional",
        ));
    }

    let mut pg_sql = format!("UPDATE {table_sql} SET ");
    let mut sq_sql = format!("UPDATE {table_sql} SET ");
    let mut set_count = 0usize;

    for (idx, (col, is_coalesce)) in update_items.iter().enumerate() {
        if set_count > 0 {
            pg_sql.push_str(", ");
            sq_sql.push_str(", ");
        }
        let quoted_col = quote_ident(col).map_err(|e| syn::Error::new(update_span_ref, e))?;
        let pos = idx + 1;
        if *is_coalesce {
            let _ = write!(pg_sql, "{quoted_col} = COALESCE(${pos}, {quoted_col})");
            let _ = write!(sq_sql, "{quoted_col} = COALESCE(?{pos}, {quoted_col})");
        } else {
            let _ = write!(pg_sql, "{quoted_col} = ${pos}");
            let _ = write!(sq_sql, "{quoted_col} = ?{pos}");
        }
        set_count += 1;
    }

    for expr in tokenized_exprs {
        if set_count > 0 {
            pg_sql.push_str(", ");
            sq_sql.push_str(", ");
        }
        pg_sql.push_str(&expr.postgres);
        sq_sql.push_str(&expr.sqlite);
        set_count += 1;
    }

    if let Some((vf, _)) = version_pos {
        if set_count > 0 {
            pg_sql.push_str(", ");
            sq_sql.push_str(", ");
        }
        let quoted_ver = quote_ident(&vf.column).map_err(|e| syn::Error::new(vf.ident.span(), e))?;
        let _ = write!(pg_sql, "{quoted_ver} = {quoted_ver} + 1");
        let _ = write!(sq_sql, "{quoted_ver} = {quoted_ver} + 1");
    }

    match (tokenized_where, version_pos) {
        (Some(w), Some((vf, pos))) => {
            let quoted_ver =
                quote_ident(&vf.column).map_err(|e| syn::Error::new(vf.ident.span(), e))?;
            let _ = write!(
                pg_sql,
                " WHERE ({}) AND {quoted_ver} = ${pos}",
                w.postgres
            );
            let _ = write!(
                sq_sql,
                " WHERE ({}) AND {quoted_ver} = ?{pos}",
                w.sqlite
            );
        }
        (Some(w), None) => {
            pg_sql.push_str(" WHERE ");
            pg_sql.push_str(&w.postgres);
            sq_sql.push_str(" WHERE ");
            sq_sql.push_str(&w.sqlite);
        }
        (None, Some((vf, pos))) => {
            let quoted_ver =
                quote_ident(&vf.column).map_err(|e| syn::Error::new(vf.ident.span(), e))?;
            let _ = write!(pg_sql, " WHERE {quoted_ver} = ${pos}");
            let _ = write!(sq_sql, " WHERE {quoted_ver} = ?{pos}");
        }
        (None, None) => {}
    }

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
    fn coalesce_updateable_generates_coalesce_set_clauses() {
        let input: DeriveInput = parse_quote! {
            #[table("channels")]
            #[update("title, description")]
            #[where_clause("id = :id")]
            struct PatchChannel<'a> {
                id: i64,
                #[coalesce]
                title: Option<&'a str>,
                #[column(coalesce)]
                description: Option<&'a str>,
            }
        };
        let ts = expand_updateable(&input).expect("coalesce Updateable should expand");
        let code = ts.to_string();
        assert!(code.contains("COALESCE ($ 1 , \\\"title\\\")") || code.contains("COALESCE($1, \\\"title\\\")"), "got: {code}");
        assert!(code.contains("COALESCE (? 1 , \\\"title\\\")") || code.contains("COALESCE(?1, \\\"title\\\")"), "got: {code}");
        assert!(code.contains("COALESCE ($ 2 , \\\"description\\\")") || code.contains("COALESCE($2, \\\"description\\\")"), "got: {code}");
    }

    #[test]
    fn coalesce_rejects_non_option_field() {
        let input: DeriveInput = parse_quote! {
            #[table("channels")]
            #[update("title")]
            #[where_clause("id = :id")]
            struct BadPatch {
                id: i64,
                #[coalesce]
                title: String,
            }
        };
        assert!(expand_updateable(&input).is_err());
    }

    #[test]
    fn updateable_with_coalesce_update_expr_returning_and_tuple_result() {
        let input: DeriveInput = parse_quote! {
            #[table("channels")]
            #[update("title")]
            #[update_expr("attempts = attempts + 1")]
            #[where_clause("id = :id")]
            #[returning("id, title")]
            #[result((i64, String))]
            struct PatchAndReturn<'a> {
                id: i64,
                #[coalesce]
                title: Option<&'a str>,
            }
        };
        let ts = expand_updateable(&input).expect("Updateable with returning + result should expand");
        let code = ts.to_string();
        assert!(code.contains("SqlCommand"), "got: {code}");
        assert!(code.contains("SqlQuery"), "got: {code}");
        assert!(code.contains("type Result = (i64 , String)"), "got: {code}");
        assert!(code.contains("COALESCE"), "got: {code}");
        assert!(code.contains("attempts = attempts + 1"), "got: {code}");
        assert!(code.contains("RETURNING \\\"id\\\", \\\"title\\\""), "got: {code}");
    }

    #[test]
    fn updateable_with_struct_result_and_returning() {
        let input: DeriveInput = parse_quote! {
            #[table("channels")]
            #[update("title")]
            #[where_clause("id = :id")]
            #[returning("id, title")]
            #[result(ChannelRow)]
            struct UpdateChannelRow {
                id: i64,
                title: String,
            }
        };
        let ts = expand_updateable(&input).expect("Updateable with struct result should expand");
        let code = ts.to_string();
        assert!(code.contains("type Result = ChannelRow"), "got: {code}");
        assert!(code.contains("RETURNING \\\"id\\\", \\\"title\\\""), "got: {code}");
    }

    #[test]
    fn updateable_result_without_returning_fails() {
        let input: DeriveInput = parse_quote! {
            #[table("channels")]
            #[update("title")]
            #[where_clause("id = :id")]
            #[result(ChannelRow)]
            struct BadUpdate {
                id: i64,
                title: String,
            }
        };
        let err = expand_updateable(&input).unwrap_err();
        assert!(err.to_string().contains("#[returning"));
    }

    #[test]
    fn extract_update_expr_lhs_columns_handles_simple_and_complex_exprs() {
        assert_eq!(
            extract_update_expr_lhs_columns("retry_count = retry_count + 1"),
            vec!["retry_count"]
        );
        assert_eq!(
            extract_update_expr_lhs_columns("\"weight\" = weight + :delta"),
            vec!["weight"]
        );
        assert_eq!(
            extract_update_expr_lhs_columns("a = COALESCE(x, y), b = CASE WHEN c = 1 THEN 2 ELSE 3 END"),
            vec!["a", "b"]
        );
        assert!(extract_update_expr_lhs_columns("(a, b) = (1, 2)").is_empty());
    }

    #[test]
    fn updateable_without_where_or_version_is_rejected() {
        let input: DeriveInput = parse_quote! {
            #[table("users")]
            #[update("active")]
            struct UnsafeUpdateAll {
                active: bool,
            }
        };
        let err = expand_updateable(&input).unwrap_err();
        assert!(
            err.to_string()
                .contains("Updateable requires #[where_clause(\"...\")] or #[version] to prevent accidental full-table updates; add #[allow_full_table] if intentional"),
            "got: {err}"
        );

        let empty_where: DeriveInput = parse_quote! {
            #[table("users")]
            #[update("active")]
            #[where_clause("  ")]
            struct EmptyWhereUpdate {
                active: bool,
            }
        };
        assert!(expand_updateable(&empty_where).is_err());
    }

    #[test]
    fn updateable_with_allow_full_table_or_version_only_expands() {
        let full: DeriveInput = parse_quote! {
            #[table("users")]
            #[update("active")]
            #[allow_full_table]
            struct DeactivateAll {
                active: bool,
            }
        };
        let full_code = expand_updateable(&full)
            .expect("Updateable with #[allow_full_table] should expand")
            .to_string();
        assert!(full_code.contains("UPDATE \\\"users\\\" SET \\\"active\\\" = $1"), "got: {full_code}");

        let ver_only: DeriveInput = parse_quote! {
            #[table("users")]
            #[update("active")]
            struct VersionOnlyUpdate {
                active: bool,
                #[version]
                version: i64,
            }
        };
        let ver_code = expand_updateable(&ver_only)
            .expect("Updateable with #[version] and no where_clause should expand")
            .to_string();
        assert!(
            ver_code.contains("WHERE \\\"version\\\" = $2"),
            "got: {ver_code}"
        );
    }

    #[test]
    fn updateable_version_parenthesizes_where_clause_with_or() {
        let input: DeriveInput = parse_quote! {
            #[table("users")]
            #[update("email")]
            #[where_clause("id = :id OR legacy_id = :id")]
            struct OptimisticOrUpdate<'a> {
                id: i64,
                email: &'a str,
                #[version]
                version: i64,
            }
        };
        let code = expand_updateable(&input)
            .expect("Updateable with OR where_clause + #[version] should expand")
            .to_string();
        assert!(
            code.contains("WHERE (id = $2 OR legacy_id = $2) AND \\\"version\\\" = $3"),
            "got: {code}"
        );
        assert!(
            code.contains("WHERE (id = ?2 OR legacy_id = ?2) AND \\\"version\\\" = ?3"),
            "got: {code}"
        );
    }

    #[test]
    fn updateable_scope_valid_and_rejected() {
        let valid: DeriveInput = parse_quote! {
            #[table("items")]
            #[scope("tenant_id")]
            #[update("title")]
            #[where_clause("id = :id AND \"tenant_id\" = :tenant_id")]
            struct ScopedUpdate {
                id: i64,
                tenant_id: i64,
                title: String,
            }
        };
        assert!(expand_updateable(&valid).is_ok());

        let valid_field: DeriveInput = parse_quote! {
            #[table("items")]
            #[update("title")]
            #[where_clause("id = :id AND org_id = :org")]
            struct FieldScopedUpdate {
                id: i64,
                #[scope]
                #[column("org_id")]
                org: i64,
                title: String,
            }
        };
        assert!(expand_updateable(&valid_field).is_ok());

        let version_without_where: DeriveInput = parse_quote! {
            #[table("items")]
            #[scope("tenant_id")]
            #[update("title")]
            struct VersionWithoutWhereScope {
                title: String,
                #[version]
                version: i64,
            }
        };
        let err = expand_updateable(&version_without_where).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Scoped column 'tenant_id' must be referenced in #[where_clause(...)]"
        );

        let string_literal_bypass: DeriveInput = parse_quote! {
            #[table("items")]
            #[update("title")]
            #[where_clause("id = :id AND title != 'tenant_id'")]
            struct StringLiteralScope {
                id: i64,
                #[scope]
                tenant_id: i64,
                title: String,
            }
        };
        let err = expand_updateable(&string_literal_bypass).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Scoped column 'tenant_id' must be referenced in #[where_clause(...)]"
        );
    }
}
