use proc_macro::TokenStream;
use quote::quote;
use syn::{
    parse_macro_input, punctuated::Punctuated, Attribute, DeriveInput, LitStr, Token, Type,
};

use crate::ident::{
    collect_field_infos, generics_with_param_lifetime, get_multi_lit_str_attrs,
    get_optional_result_type_attr, get_required_lit_str_attr, get_single_lit_str_attr,
    quote_ident, quote_qualified_ident, quote_table_ref, validate_simple_ident,
};

fn parse_filterable_select_columns(
    attrs: &[Attribute],
) -> syn::Result<Option<Option<String>>> {
    let mut found: Option<Option<String>> = None;
    for attr in attrs {
        if attr.path().is_ident("select_columns") {
            if found.is_some() {
                return Err(syn::Error::new_spanned(
                    attr,
                    "duplicate `#[select_columns]` attribute",
                ));
            }
            match &attr.meta {
                syn::Meta::Path(_) => {
                    found = Some(None);
                }
                syn::Meta::List(_) => {
                    let lit: LitStr = attr.parse_args()?;
                    let alias = lit.value().trim().to_string();
                    validate_simple_ident(&alias).map_err(|e| syn::Error::new(lit.span(), e))?;
                    found = Some(Some(alias));
                }
                _ => {
                    return Err(syn::Error::new_spanned(
                        attr,
                        "expected `#[select_columns]` or `#[select_columns(\"alias\")]`",
                    ));
                }
            }
        }
    }
    Ok(found)
}

pub(crate) fn derive_filterable_sqlite_impl(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_filterable(&input, true) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

pub(crate) fn derive_filterable_postgres_impl(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_filterable(&input, false) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FilterOpKind {
    Eq,
    Ne,
    Gt,
    Gte,
    Lt,
    Lte,
    Like,
    ILike,
    In,
    IsNull,
    IsNotNull,
}

impl FilterOpKind {
    fn from_str(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "eq" => Ok(Self::Eq),
            "ne" => Ok(Self::Ne),
            "gt" => Ok(Self::Gt),
            "gte" => Ok(Self::Gte),
            "lt" => Ok(Self::Lt),
            "lte" => Ok(Self::Lte),
            "like" => Ok(Self::Like),
            "ilike" => Ok(Self::ILike),
            "in" => Ok(Self::In),
            "is_null" => Ok(Self::IsNull),
            "is_not_null" => Ok(Self::IsNotNull),
            other => Err(format!(
                "unknown filter op '{other}': expected one of eq, ne, gt, gte, lt, lte, like, ilike, in, is_null, is_not_null"
            )),
        }
    }

    fn as_ident(self, core_path: &syn::Path) -> proc_macro2::TokenStream {
        match self {
            Self::Eq => quote!(#core_path::query::FilterOp::Eq),
            Self::Ne => quote!(#core_path::query::FilterOp::Ne),
            Self::Gt => quote!(#core_path::query::FilterOp::Gt),
            Self::Gte => quote!(#core_path::query::FilterOp::Gte),
            Self::Lt => quote!(#core_path::query::FilterOp::Lt),
            Self::Lte => quote!(#core_path::query::FilterOp::Lte),
            Self::Like => quote!(#core_path::query::FilterOp::Like),
            Self::ILike => quote!(#core_path::query::FilterOp::ILike),
            Self::In => quote!(#core_path::query::FilterOp::In),
            Self::IsNull => quote!(#core_path::query::FilterOp::IsNull),
            Self::IsNotNull => quote!(#core_path::query::FilterOp::IsNotNull),
        }
    }
}

fn parse_filter_attr(
    attr: &Attribute,
    default_col: &str,
) -> syn::Result<(FilterOpKind, String, proc_macro2::Span)> {
    let mut op = FilterOpKind::Eq;
    let mut column = default_col.to_string();
    let mut col_span = attr.path().segments.first().map_or_else(
        proc_macro2::Span::call_site,
        |s| s.ident.span(),
    );

    if matches!(attr.meta, syn::Meta::Path(_)) {
        return Ok((op, column, col_span));
    }

    attr.parse_nested_meta(|meta| {
        if meta.path.is_ident("op") {
            let value = meta.value()?;
            let lit: LitStr = value.parse()?;
            op = FilterOpKind::from_str(&lit.value())
                .map_err(|e| syn::Error::new(lit.span(), e))?;
            Ok(())
        } else if meta.path.is_ident("column") {
            let value = meta.value()?;
            let lit: LitStr = value.parse()?;
            let val = lit.value().trim().to_string();
            quote_qualified_ident(&val).map_err(|e| syn::Error::new(lit.span(), e))?;
            column = val;
            col_span = lit.span();
            Ok(())
        } else {
            Err(meta.error("expected `op = \"...\"` or `column = \"...\"`"))
        }
    })?;

    Ok((op, column, col_span))
}

fn parse_order_by_allowed(attrs: &[Attribute]) -> syn::Result<Vec<String>> {
    let mut allowed = Vec::new();
    let mut seen_attr = false;
    for attr in attrs {
        if attr.path().is_ident("order_by_allowed") {
            if seen_attr {
                return Err(syn::Error::new_spanned(
                    attr,
                    "duplicate `#[order_by_allowed(...)]` attribute",
                ));
            }
            seen_attr = true;
            let parser = Punctuated::<LitStr, Token![,]>::parse_terminated;
            let lits = attr.parse_args_with(parser)?;
            for lit in lits {
                let col = lit.value().trim().to_string();
                quote_qualified_ident(&col).map_err(|e| syn::Error::new(lit.span(), e))?;
                allowed.push(col);
            }
        }
    }
    Ok(allowed)
}

fn is_bool_inner(ty: &Type, is_option: bool) -> bool {
    let mut current = ty;
    while let Type::Group(g) = current {
        current = &g.elem;
    }
    if is_option {
        if let Type::Path(tp) = current
            && let Some(last) = tp.path.segments.last()
            && let syn::PathArguments::AngleBracketed(args) = &last.arguments
        {
            for arg in &args.args {
                if let syn::GenericArgument::Type(inner) = arg {
                    return is_bool_inner(inner, false);
                }
            }
        }
        false
    } else if let Type::Path(tp) = current {
        tp.path.is_ident("bool")
    } else {
        false
    }
}

fn expand_filterable(
    input: &DeriveInput,
    is_sqlite: bool,
) -> syn::Result<proc_macro2::TokenStream> {
    let struct_name = &input.ident;
    let struct_span = struct_name.span();
    let fields = collect_field_infos(input)?;

    let (table_raw, table_span) = get_required_lit_str_attr(&input.attrs, "table", struct_span)?;
    let table_sql = quote_table_ref(&table_raw).map_err(|e| syn::Error::new(table_span, e))?;

    let result_ty: Type = if let Some((ty, _)) = get_optional_result_type_attr(&input.attrs)? {
        ty
    } else {
        syn::parse_quote!(#struct_name)
    };

    let explicit_select = get_single_lit_str_attr(&input.attrs, "select")?;
    let mut select_columns_mode = parse_filterable_select_columns(&input.attrs)?;
    let is_select_cols_alias = explicit_select
        .as_ref()
        .is_some_and(|(sel, _)| sel.trim() == ":cols");

    if select_columns_mode.is_some() && explicit_select.is_some() {
        return Err(syn::Error::new(
            struct_span,
            "`#[select_columns]` cannot be combined with `#[select(\"...\")]`",
        ));
    }

    if is_select_cols_alias {
        select_columns_mode = Some(None);
    }

    let select_clause = if let Some((sel, _)) = explicit_select {
        sel.trim().to_string()
    } else {
        "*".to_string()
    };

    let joins = get_multi_lit_str_attrs(&input.attrs, "join")?;
    let allowed_order_by = parse_order_by_allowed(&input.attrs)?;
    let default_order_by = get_single_lit_str_attr(&input.attrs, "default_order_by")?;

    let distinct = input
        .attrs
        .iter()
        .any(|attr| attr.path().is_ident("distinct"));

    let mut from_sql = String::with_capacity(96);
    from_sql.push_str(" FROM ");
    from_sql.push_str(&table_sql);
    for (join, _) in &joins {
        let j = join.trim();
        if !j.is_empty() {
            from_sql.push(' ');
            from_sql.push_str(j);
        }
    }

    let core_path = crate::crate_path::resolve_core_path();
    let to_sql_path = crate::crate_path::resolve_to_sql_path(is_sqlite);
    let select_prefix = if distinct { "SELECT DISTINCT " } else { "SELECT " };
    let push_base_stmt = match select_columns_mode {
        None => {
            let mut base_sql = String::with_capacity(128);
            base_sql.push_str(select_prefix);
            base_sql.push_str(&select_clause);
            base_sql.push_str(&from_sql);
            quote!(buf.push_raw(#base_sql);)
        }
        Some(None) => quote! {
            buf.push_raw(#select_prefix);
            buf.push_raw(<#result_ty as #core_path::traits::HasColumns>::COLUMNS);
            buf.push_raw(#from_sql);
        },
        Some(Some(ref alias)) => {
            let quoted_alias = quote_ident(alias).map_err(|e| syn::Error::new(struct_span, e))?;
            quote! {
                buf.push_raw(#select_prefix);
                for (__parsql_idx, __parsql_col) in <#result_ty as #core_path::traits::HasColumns>::COLUMN_NAMES.iter().enumerate() {
                    if __parsql_idx > 0 {
                        buf.push_raw(", ");
                    }
                    buf.push_raw(#quoted_alias);
                    buf.push_raw(".\"");
                    buf.push_raw(__parsql_col);
                    buf.push_raw("\"");
                }
                buf.push_raw(#from_sql);
            }
        }
    };

    let (ext_generics, param_lt) = generics_with_param_lifetime(&input.generics);
    let (dialect_ty, param_ty) = if is_sqlite {
        (
            quote!(#core_path::dialect::Sqlite),
            quote!(dyn #to_sql_path + #param_lt),
        )
    } else {
        (
            quote!(#core_path::dialect::Postgres),
            quote!(dyn #to_sql_path + Sync + #param_lt),
        )
    };

    let mut filter_stmts = Vec::new();
    let mut filter_cols_for_check: Vec<(String, proc_macro2::Span)> = Vec::new();
    let mut sort_field: Option<(syn::Ident, bool)> = None;
    let mut paginate_field: Option<(syn::Ident, bool)> = None;

    for field in &fields {
        let has_skip = field.attrs.iter().any(|a| a.path().is_ident("skip"));
        let has_sort = field.attrs.iter().any(|a| a.path().is_ident("sort"));
        let has_paginate = field.attrs.iter().any(|a| a.path().is_ident("paginate"));
        let filter_attr = field.attrs.iter().find(|a| a.path().is_ident("filter"));

        let role_count = usize::from(has_skip)
            + usize::from(has_sort)
            + usize::from(has_paginate)
            + usize::from(filter_attr.is_some());
        if role_count > 1 {
            return Err(syn::Error::new_spanned(
                &field.ident,
                "a field can only have one of `#[filter]`, `#[sort]`, `#[paginate]`, or `#[skip]`",
            ));
        }

        if has_skip {
            continue;
        }

        if has_sort {
            if sort_field.is_some() {
                return Err(syn::Error::new_spanned(
                    &field.ident,
                    "only one `#[sort]` field is supported per Filterable struct",
                ));
            }
            sort_field = Some((field.ident.clone(), field.is_option));
            continue;
        }

        if has_paginate {
            if paginate_field.is_some() {
                return Err(syn::Error::new_spanned(
                    &field.ident,
                    "only one `#[paginate]` field is supported per Filterable struct",
                ));
            }
            paginate_field = Some((field.ident.clone(), field.is_option));
            continue;
        }

        let (op, col, col_span) = if let Some(attr) = filter_attr {
            parse_filter_attr(attr, &field.column)?
        } else {
            (FilterOpKind::Eq, field.column.clone(), field.ident.span())
        };
        quote_qualified_ident(&col).map_err(|e| syn::Error::new(col_span, e))?;
        filter_cols_for_check.push((col.clone(), col_span));

        let field_ident = &field.ident;
        let is_option = field.is_option;

        match op {
            FilterOpKind::In => {
                if is_option {
                    filter_stmts.push(quote! {
                        if let Some(ref vals) = self.#field_ident {
                            buf.push_in_condition(#col, vals.len())?;
                            for val in vals.iter() {
                                params.push(val as &(#param_ty));
                            }
                        }
                    });
                } else {
                    filter_stmts.push(quote! {
                        buf.push_in_condition(#col, self.#field_ident.len())?;
                        for val in self.#field_ident.iter() {
                            params.push(val as &(#param_ty));
                        }
                    });
                }
            }
            FilterOpKind::IsNull | FilterOpKind::IsNotNull => {
                if !is_bool_inner(&field.ty, is_option) {
                    return Err(syn::Error::new_spanned(
                        &field.ty,
                        "`is_null` and `is_not_null` filters require a `bool` or `Option<bool>` field",
                    ));
                }
                let op_tokens = op.as_ident(&core_path);
                if is_option {
                    filter_stmts.push(quote! {
                        if let Some(true) = self.#field_ident {
                            let _ = buf.push_where_condition(#col, #op_tokens)?;
                        }
                    });
                } else {
                    filter_stmts.push(quote! {
                        if self.#field_ident {
                            let _ = buf.push_where_condition(#col, #op_tokens)?;
                        }
                    });
                }
            }
            _ => {
                let op_tokens = op.as_ident(&core_path);
                if is_option {
                    filter_stmts.push(quote! {
                        if let Some(ref val) = self.#field_ident {
                            let _ = buf.push_where_condition(#col, #op_tokens)?;
                            params.push(val as &(#param_ty));
                        }
                    });
                } else {
                    filter_stmts.push(quote! {
                        let _ = buf.push_where_condition(#col, #op_tokens)?;
                        params.push(&self.#field_ident as &(#param_ty));
                    });
                }
            }
        }
    }

    let default_order_stmt = if let Some((default_ob, _)) = default_order_by {
        let trimmed = default_ob.trim();
        if trimmed.is_empty() {
            quote!()
        } else {
            let clause = format!(" ORDER BY {trimmed}");
            quote!(buf.push_raw(#clause);)
        }
    } else {
        quote!()
    };

    let sort_stmt = match sort_field {
        Some((ident, true)) => quote! {
            if let Some(ref sort) = self.#ident {
                buf.push_order_by(sort, ALLOWED_ORDER_BY)?;
            } else {
                #default_order_stmt
            }
        },
        Some((ident, false)) => quote! {
            buf.push_order_by(&self.#ident, ALLOWED_ORDER_BY)?;
        },
        None => default_order_stmt,
    };

    let paginate_stmt = match paginate_field {
        Some((ident, true)) => quote! {
            if let Some(pagination) = self.#ident {
                buf.push_pagination(pagination);
            }
        },
        Some((ident, false)) => quote! {
            buf.push_pagination(self.#ident);
        },
        None => quote!(),
    };

    let (_, ty_generics, _) = input.generics.split_for_impl();
    let (impl_generics, _, where_generics) = ext_generics.split_for_impl();

    let count_head_stmt = if distinct {
        quote! {
            buf.push_raw("SELECT COUNT(*) FROM (");
            #push_base_stmt
        }
    } else {
        let count_head = format!("SELECT COUNT(*){from_sql}");
        quote!(buf.push_raw(#count_head);)
    };
    let count_tail = if distinct {
        quote!(buf.push_raw(") AS __parsql_count");)
    } else {
        quote!()
    };
    let exists_head = format!("SELECT 1{from_sql}");
    let schema_tracker = crate::schema_check::validate_filterable(
        &table_raw,
        !joins.is_empty(),
        &filter_cols_for_check,
        &allowed_order_by,
        table_span,
    )?;

    Ok(quote! {
        #schema_tracker
        impl #impl_generics #core_path::traits::DynamicQuery<#dialect_ty, #param_ty> for #struct_name #ty_generics #where_generics {
            type Result = #result_ty;

            fn build_query(
                &self,
            ) -> #core_path::error::ParsqlResult<(String, Vec<&(#param_ty)>)> {
                const ALLOWED_ORDER_BY: &[&str] = &[#(#allowed_order_by),*];
                let mut buf: #core_path::query::SqlBuffer<#dialect_ty> =
                    #core_path::query::SqlBuffer::with_capacity(256);
                #push_base_stmt
                let mut params: Vec<&(#param_ty)> = Vec::new();
                #(#filter_stmts)*
                #sort_stmt
                #paginate_stmt
                Ok((buf.finish(), params))
            }

            fn build_count_query(
                &self,
            ) -> #core_path::error::ParsqlResult<(String, Vec<&(#param_ty)>)> {
                let mut buf: #core_path::query::SqlBuffer<#dialect_ty> =
                    #core_path::query::SqlBuffer::with_capacity(256);
                #count_head_stmt
                let mut params: Vec<&(#param_ty)> = Vec::new();
                #(#filter_stmts)*
                #count_tail
                Ok((buf.finish(), params))
            }

            fn build_exists_query(
                &self,
            ) -> #core_path::error::ParsqlResult<(String, Vec<&(#param_ty)>)> {
                let mut buf: #core_path::query::SqlBuffer<#dialect_ty> =
                    #core_path::query::SqlBuffer::with_capacity(192);
                buf.push_raw(#exists_head);
                let mut params: Vec<&(#param_ty)> = Vec::new();
                #(#filter_stmts)*
                buf.push_raw(" LIMIT 1");
                Ok((buf.finish(), params))
            }
        }
    })
}
