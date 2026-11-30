use proc_macro::TokenStream;
use proc_macro2::Span;
use quote::quote;
use syn::{parse_macro_input, DeriveInput, Type};

use crate::ident::{
    collect_field_infos, get_multi_lit_str_attrs, get_optional_result_type_attr,
    get_optional_u64_attr, get_required_lit_str_attr, get_single_lit_str_attr, quote_ident,
    quote_table_ref,
};
use crate::tokenizer::{tokenize_clause, ParamRegistry};

pub(crate) fn derive_queryable_impl(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_queryable(&input) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

fn expand_queryable(input: &DeriveInput) -> syn::Result<proc_macro2::TokenStream> {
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
    let select_columns_attr = input
        .attrs
        .iter()
        .any(|attr| attr.path().is_ident("select_columns"));
    let use_has_columns =
        select_columns_attr || explicit_select.as_ref().is_some_and(|(s, _)| s.trim() == ":cols");

    if select_columns_attr && explicit_select.is_some() {
        return Err(syn::Error::new(
            struct_span,
            "`#[select_columns]` cannot be combined with `#[select(\"...\")]`",
        ));
    }

    let has_custom_select = explicit_select.is_some() || select_columns_attr;
    let select_clause = if use_has_columns {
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

    let schema_tracker = crate::schema_check::validate_queryable(
        &table_raw,
        &select_clause,
        !joins.is_empty(),
        has_custom_select,
        &fields,
        where_clause.as_ref().map(|(s, _)| s.as_str()),
        table_span,
    )?;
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
    }

    if let Some(off) = offset {
        use std::fmt::Write as _;
        let _ = write!(pg_suffix, " OFFSET {off}");
        let _ = write!(sq_suffix, " OFFSET {off}");
    }

    let _ = Span::call_site();
    let core_path = crate::crate_path::resolve_core_path();
    let (impl_generics, ty_generics, where_generics) = input.generics.split_for_impl();

    let (pg_sql_expr, sq_sql_expr) = if use_has_columns {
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
    } else {
        let sel = select_clause.trim();
        let pg_full = format!("{pg_prefix}{sel}{pg_suffix}");
        let sq_full = format!("{sq_prefix}{sel}{sq_suffix}");
        (quote!(#pg_full), quote!(#sq_full))
    };

    Ok(quote! {
        #schema_tracker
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
