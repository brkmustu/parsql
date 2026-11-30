use std::fmt::Write as _;

use proc_macro::TokenStream;
use quote::quote;
use syn::{
    parse_macro_input, Attribute, DeriveInput, Expr, ExprLit, Lit, LitStr, Meta, Token,
};

use crate::ident::{
    collect_field_infos, generate_returning_sql_query_impls, get_required_lit_str_attr,
    parse_ident_list, parse_returning_and_result, quote_ident, quote_table_ref,
};

pub(crate) fn derive_insertable_impl(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_insertable(&input) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

enum ConflictAction {
    Nothing,
    UpdateAll { extra_exprs: Vec<String> },
    UpdateClause { cols: Vec<String>, exprs: Vec<String> },
}

struct OnConflictSpec {
    targets: Vec<String>,
    action: ConflictAction,
}

fn parse_on_conflict_tokens(attr: &Attribute) -> syn::Result<OnConflictSpec> {
    let args = attr.parse_args_with(|input: syn::parse::ParseStream| {
        let target_lit: LitStr = input.parse()?;
        let targets = parse_ident_list(&target_lit.value(), target_lit.span())?;

        let mut saw_do_nothing = false;
        let mut saw_do_update_all = false;
        let mut update_cols: Vec<String> = Vec::new();
        let mut update_exprs: Vec<String> = Vec::new();

        while input.peek(Token![,]) {
            let _: Token![,] = input.parse()?;
            if input.is_empty() {
                break;
            }
            let meta: Meta = input.parse()?;
            match meta {
                Meta::Path(path) if path.is_ident("do_nothing") => {
                    saw_do_nothing = true;
                }
                Meta::Path(path) if path.is_ident("do_update") => {
                    saw_do_update_all = true;
                }
                Meta::NameValue(nv) if nv.path.is_ident("do_update") => {
                    if let Expr::Lit(ExprLit {
                        lit: Lit::Str(lit_str),
                        ..
                    }) = nv.value
                    {
                        update_cols.extend(parse_ident_list(&lit_str.value(), lit_str.span())?);
                    } else {
                        return Err(syn::Error::new_spanned(
                            nv.value,
                            "expected string literal for `do_update = \"col1, col2\"`",
                        ));
                    }
                }
                Meta::NameValue(nv) if nv.path.is_ident("do_update_expr") => {
                    if let Expr::Lit(ExprLit {
                        lit: Lit::Str(lit_str),
                        ..
                    }) = nv.value
                    {
                        let trimmed = lit_str.value().trim().to_string();
                        if trimmed.is_empty() {
                            return Err(syn::Error::new(
                                lit_str.span(),
                                "`do_update_expr` cannot be empty",
                            ));
                        }
                        update_exprs.push(trimmed);
                    } else {
                        return Err(syn::Error::new_spanned(
                            nv.value,
                            "expected string literal for `do_update_expr = \"...\"`",
                        ));
                    }
                }
                other => {
                    return Err(syn::Error::new_spanned(
                        other,
                        "expected `do_nothing`, `do_update`, `do_update = \"col1, col2\"`, or `do_update_expr = \"...\"`",
                    ));
                }
            }
        }

        if saw_do_nothing && (saw_do_update_all || !update_cols.is_empty() || !update_exprs.is_empty()) {
            return Err(syn::Error::new_spanned(
                attr,
                "`do_nothing` cannot be combined with `do_update` or `do_update_expr`",
            ));
        }

        let action = if saw_do_update_all {
            ConflictAction::UpdateAll {
                extra_exprs: update_exprs,
            }
        } else if !update_cols.is_empty() || !update_exprs.is_empty() {
            ConflictAction::UpdateClause {
                cols: update_cols,
                exprs: update_exprs,
            }
        } else {
            ConflictAction::Nothing
        };

        Ok(OnConflictSpec { targets, action })
    })?;
    Ok(args)
}

fn expand_insertable(input: &DeriveInput) -> syn::Result<proc_macro2::TokenStream> {
    let struct_name = &input.ident;
    let struct_span = struct_name.span();
    let fields = collect_field_infos(input)?;

    if fields.is_empty() {
        return Err(syn::Error::new(
            struct_span,
            "Insertable requires at least one field",
        ));
    }

    let (table_raw, table_span) = get_required_lit_str_attr(&input.attrs, "table", struct_span)?;
    let table_sql = quote_table_ref(&table_raw).map_err(|e| syn::Error::new(table_span, e))?;

    let col_names: Vec<String> = fields.iter().map(|f| f.column.clone()).collect();
    let quoted_cols: Vec<String> = col_names
        .iter()
        .map(|c| quote_ident(c))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| syn::Error::new(struct_span, e))?;

    let on_conflict_attr = input
        .attrs
        .iter()
        .find(|attr| attr.path().is_ident("on_conflict"));
    let mut oc_targets: Vec<String> = Vec::new();
    let mut oc_update_cols: Vec<String> = Vec::new();
    let on_conflict_sql: Option<String> = if let Some(attr) = on_conflict_attr {
        let spec = parse_on_conflict_tokens(attr)?;
        oc_targets = spec.targets.clone();
        let quoted_targets = spec
            .targets
            .iter()
            .map(|c| quote_ident(c))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| syn::Error::new_spanned(attr, e))?
            .join(", ");

        let clause = match spec.action {
            ConflictAction::Nothing => {
                format!("ON CONFLICT ({quoted_targets}) DO NOTHING")
            }
            ConflictAction::UpdateAll { extra_exprs } => {
                let mut assignments: Vec<String> = col_names
                    .iter()
                    .filter(|c| !spec.targets.contains(c))
                    .map(|c| {
                        oc_update_cols.push(c.clone());
                        let q = quote_ident(c).expect("validated");
                        format!("{q} = EXCLUDED.{q}")
                    })
                    .collect();
                assignments.extend(extra_exprs);
                if assignments.is_empty() {
                    format!("ON CONFLICT ({quoted_targets}) DO NOTHING")
                } else {
                    format!(
                        "ON CONFLICT ({quoted_targets}) DO UPDATE SET {}",
                        assignments.join(", ")
                    )
                }
            }
            ConflictAction::UpdateClause { cols, exprs } => {
                oc_update_cols.extend(cols.iter().cloned());
                let mut assignments: Vec<String> = cols
                    .iter()
                    .map(|c| {
                        let q = quote_ident(c).expect("validated");
                        format!("{q} = EXCLUDED.{q}")
                    })
                    .collect();
                assignments.extend(exprs);
                format!(
                    "ON CONFLICT ({quoted_targets}) DO UPDATE SET {}",
                    assignments.join(", ")
                )
            }
        };
        Some(clause)
    } else {
        None
    };

    let returning_spec = parse_returning_and_result(&input.attrs)?;
    let ret_cols_for_check: Vec<String> = returning_spec
        .as_ref()
        .map(|s| s.cols.clone())
        .unwrap_or_default();
    let returning_sql: Option<String> = returning_spec.as_ref().map(|s| s.sql.clone());
    let result_ty = returning_spec.as_ref().and_then(|s| s.result_ty.as_ref());

    let schema_tracker = crate::schema_check::validate_insertable(
        &table_raw,
        &fields,
        &oc_targets,
        &oc_update_cols,
        &ret_cols_for_check,
        table_span,
    )?;

    let cols_joined = quoted_cols.join(", ");
    let mut pg_sql = format!("INSERT INTO {table_sql} ({cols_joined}) VALUES (");
    let mut sq_sql = format!("INSERT INTO {table_sql} ({cols_joined}) VALUES (");

    for i in 1..=fields.len() {
        if i > 1 {
            pg_sql.push_str(", ");
            sq_sql.push_str(", ");
        }
        let _ = write!(pg_sql, "${i}");
        let _ = write!(sq_sql, "?{i}");
    }
    pg_sql.push(')');
    sq_sql.push(')');

    if let Some(ref conflict) = on_conflict_sql {
        pg_sql.push(' ');
        pg_sql.push_str(conflict);
        sq_sql.push(' ');
        sq_sql.push_str(conflict);
    }

    if let Some(ref returning) = returning_sql {
        pg_sql.push(' ');
        pg_sql.push_str(returning);
        sq_sql.push(' ');
        sq_sql.push_str(returning);
    }

    let on_conflict_opt = match &on_conflict_sql {
        Some(s) => quote!(Some(#s)),
        None => quote!(None),
    };
    let returning_opt = match &returning_sql {
        Some(s) => quote!(Some(#s)),
        None => quote!(None),
    };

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
        impl #impl_generics #core_path::traits::SqlCommand<#core_path::dialect::Postgres> for #struct_name #ty_generics #where_generics {
            const SQL: &'static str = #pg_sql;
        }

        impl #impl_generics #core_path::traits::SqlCommand<#core_path::dialect::Sqlite> for #struct_name #ty_generics #where_generics {
            const SQL: &'static str = #sq_sql;
        }

        impl #impl_generics #core_path::traits::SqlInsert<#core_path::dialect::Postgres> for #struct_name #ty_generics #where_generics {
            const TABLE_SQL: &'static str = #table_sql;
            const COLUMNS: &'static [&'static str] = &[#(#col_names),*];
            const ON_CONFLICT_SQL: Option<&'static str> = #on_conflict_opt;
            const RETURNING_SQL: Option<&'static str> = #returning_opt;
        }

        impl #impl_generics #core_path::traits::SqlInsert<#core_path::dialect::Sqlite> for #struct_name #ty_generics #where_generics {
            const TABLE_SQL: &'static str = #table_sql;
            const COLUMNS: &'static [&'static str] = &[#(#col_names),*];
            const ON_CONFLICT_SQL: Option<&'static str> = #on_conflict_opt;
            const RETURNING_SQL: Option<&'static str> = #returning_opt;
        }

        #sql_query_impls
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use syn::parse_quote;

    #[test]
    fn insertable_returning_and_result_emits_sql_query() {
        let input: DeriveInput = parse_quote! {
            #[table("users")]
            #[returning("id, email")]
            #[result((i64, String))]
            struct NewUser<'a> {
                name: &'a str,
                email: &'a str,
            }
        };
        let ts = expand_insertable(&input).expect("Insertable with returning + result should expand");
        let code = ts.to_string();
        assert!(code.contains("SqlCommand"), "got: {code}");
        assert!(code.contains("SqlInsert"), "got: {code}");
        assert!(code.contains("SqlQuery"), "got: {code}");
        assert!(code.contains("type Result = (i64 , String)"), "got: {code}");
        assert!(code.contains("RETURNING \\\"id\\\", \\\"email\\\""), "got: {code}");
    }

    #[test]
    fn insertable_result_without_returning_fails() {
        let input: DeriveInput = parse_quote! {
            #[table("users")]
            #[result(i64)]
            struct BadInsert {
                name: String,
            }
        };
        let err = expand_insertable(&input).unwrap_err();
        assert!(err.to_string().contains("#[returning"));
    }
}
