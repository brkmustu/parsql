use proc_macro::TokenStream;
use quote::quote;
use syn::{
    parse_macro_input, punctuated::Punctuated, Attribute, DeriveInput, LitStr, Token, Type,
};

use crate::ident::{
    collect_field_infos, generics_with_param_lifetime, get_multi_lit_str_attrs,
    get_optional_result_type_attr, get_required_lit_str_attr, get_single_lit_str_attr,
    parse_allow_unscoped_attr, parse_ident_list, parse_select_columns_attr,
    parse_struct_scope_attrs, quote_ident, quote_qualified_ident, quote_table_ref,
};
use crate::scope_policy::{check_allow_unscoped_conflict, resolve_derive_policy_columns};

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

struct KeysetSpec {
    columns: Vec<String>,
    descending: bool,
    span: proc_macro2::Span,
}

fn parse_keyset_attr(attr: &Attribute, default_col: &str) -> syn::Result<KeysetSpec> {
    let span = attr
        .path()
        .segments
        .first()
        .map_or_else(proc_macro2::Span::call_site, |s| s.ident.span());
    if matches!(attr.meta, syn::Meta::Path(_)) {
        quote_qualified_ident(default_col).map_err(|e| syn::Error::new(span, e))?;
        return Ok(KeysetSpec {
            columns: vec![default_col.to_string()],
            descending: false,
            span,
        });
    }

    let mut single_col: Option<String> = None;
    let mut multi_cols: Option<Vec<String>> = None;
    let mut col_span = span;
    let mut descending = false;

    attr.parse_nested_meta(|meta| {
        if meta.path.is_ident("column") {
            if single_col.is_some() || multi_cols.is_some() {
                return Err(meta.error("cannot combine `column` and `columns` in `#[keyset]`"));
            }
            let lit: LitStr = meta.value()?.parse()?;
            let val = lit.value().trim().to_string();
            quote_qualified_ident(&val).map_err(|e| syn::Error::new(lit.span(), e))?;
            col_span = lit.span();
            single_col = Some(val);
            Ok(())
        } else if meta.path.is_ident("columns") {
            if single_col.is_some() || multi_cols.is_some() {
                return Err(meta.error("cannot combine `column` and `columns` in `#[keyset]`"));
            }
            let lit: LitStr = meta.value()?.parse()?;
            let cols = parse_ident_list(&lit.value(), lit.span())?;
            if cols.len() > 4 {
                return Err(syn::Error::new(
                    lit.span(),
                    "`#[keyset(columns = \"...\")]` supports at most 4 composite cursor columns",
                ));
            }
            col_span = lit.span();
            multi_cols = Some(cols);
            Ok(())
        } else if meta.path.is_ident("direction") {
            let lit: LitStr = meta.value()?.parse()?;
            match lit.value().trim().to_ascii_lowercase().as_str() {
                "asc" => descending = false,
                "desc" => descending = true,
                other => {
                    return Err(syn::Error::new(
                        lit.span(),
                        format!("unknown keyset direction '{other}': expected 'asc' or 'desc'"),
                    ));
                }
            }
            Ok(())
        } else {
            Err(meta.error("expected `column = \"...\"`, `columns = \"...\"`, or `direction = \"asc\"|\"desc\"`"))
        }
    })?;

    let columns = if let Some(cols) = multi_cols {
        cols
    } else if let Some(col) = single_col {
        vec![col]
    } else {
        quote_qualified_ident(default_col).map_err(|e| syn::Error::new(span, e))?;
        vec![default_col.to_string()]
    };

    Ok(KeysetSpec {
        columns,
        descending,
        span: col_span,
    })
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

pub(crate) fn expand_filterable(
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
    let mut select_columns_mode = parse_select_columns_attr(&input.attrs)?;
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
    let allow_unscoped = parse_allow_unscoped_attr(&input.attrs)?;
    let struct_scoped = parse_struct_scope_attrs(&input.attrs)?;
    let field_scoped_for_conflict: Vec<(String, proc_macro2::Span)> = fields
        .iter()
        .filter(|f| f.is_scope)
        .map(|f| (f.column.clone(), f.ident.span()))
        .collect();
    check_allow_unscoped_conflict(allow_unscoped, &struct_scoped)?;
    check_allow_unscoped_conflict(allow_unscoped, &field_scoped_for_conflict)?;
    let (policy_scoped_cols, policy_tracker) =
        resolve_derive_policy_columns(&table_raw, allow_unscoped, &struct_scoped, table_span)?;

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

    let mut filter_fields = Vec::new();
    let mut filter_cols_for_check: Vec<(String, proc_macro2::Span)> = Vec::new();
    let mut scoped_cols_for_check: Vec<(String, proc_macro2::Span)> = Vec::new();
    let mut sort_field: Option<(syn::Ident, bool)> = None;
    let mut paginate_field: Option<(syn::Ident, bool)> = None;
    let mut keyset_field: Option<(syn::Ident, KeysetSpec, bool)> = None;

    for field in &fields {
        let has_skip = field.attrs.iter().any(|a| a.path().is_ident("skip"));
        let has_sort = field.attrs.iter().any(|a| a.path().is_ident("sort"));
        let has_paginate = field.attrs.iter().any(|a| a.path().is_ident("paginate"));
        let keyset_attr = field.attrs.iter().find(|a| a.path().is_ident("keyset"));
        let filter_attr = field.attrs.iter().find(|a| a.path().is_ident("filter"));

        let role_count = usize::from(has_skip)
            + usize::from(has_sort)
            + usize::from(has_paginate)
            + usize::from(keyset_attr.is_some())
            + usize::from(filter_attr.is_some());
        if role_count > 1 {
            return Err(syn::Error::new_spanned(
                &field.ident,
                "a field can only have one of `#[filter]`, `#[sort]`, `#[paginate]`, `#[keyset]`, or `#[skip]`",
            ));
        }

        if field.is_scope && (has_skip || has_sort || has_paginate || keyset_attr.is_some()) {
            return Err(syn::Error::new_spanned(
                &field.ident,
                "`#[scope]` cannot be combined with `#[skip]`, `#[sort]`, `#[paginate]`, or `#[keyset]`",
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
            if keyset_field.is_some() {
                return Err(syn::Error::new_spanned(
                    &field.ident,
                    "`#[keyset]` cannot be combined with `#[sort]` on the same Filterable struct",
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
            if keyset_field.is_some() {
                return Err(syn::Error::new_spanned(
                    &field.ident,
                    "`#[keyset]` cannot be combined with `#[paginate]` on the same Filterable struct",
                ));
            }
            paginate_field = Some((field.ident.clone(), field.is_option));
            continue;
        }

        if let Some(attr) = keyset_attr {
            if keyset_field.is_some() {
                return Err(syn::Error::new_spanned(
                    &field.ident,
                    "only one `#[keyset]` field is supported per Filterable struct",
                ));
            }
            if sort_field.is_some() {
                return Err(syn::Error::new_spanned(
                    &field.ident,
                    "`#[keyset]` cannot be combined with `#[sort]` on the same Filterable struct",
                ));
            }
            if paginate_field.is_some() {
                return Err(syn::Error::new_spanned(
                    &field.ident,
                    "`#[keyset]` cannot be combined with `#[paginate]` on the same Filterable struct",
                ));
            }
            let spec = parse_keyset_attr(attr, &field.column)?;
            for col in &spec.columns {
                filter_cols_for_check.push((col.clone(), spec.span));
            }
            keyset_field = Some((field.ident.clone(), spec, field.is_option));
            continue;
        }

        let (op, col, col_span) = if let Some(attr) = filter_attr {
            parse_filter_attr(attr, &field.column)?
        } else {
            (FilterOpKind::Eq, field.column.clone(), field.ident.span())
        };
        quote_qualified_ident(&col).map_err(|e| syn::Error::new(col_span, e))?;
        filter_cols_for_check.push((col.clone(), col_span));
        filter_fields.push((field, op, col, col_span));
    }

    for (scoped_col, scoped_span) in &struct_scoped {
        let has_match = filter_fields.iter().any(|(field, _, col, _)| {
            col == scoped_col || &field.column == scoped_col || &field.name == scoped_col
        });
        if !has_match {
            return Err(syn::Error::new(
                *scoped_span,
                format!("Scoped column '{scoped_col}' has no matching filter field on `{struct_name}`"),
            ));
        }
    }

    for (policy_col, policy_span) in &policy_scoped_cols {
        let matched = filter_fields.iter().find(|(field, _, col, _)| {
            col.eq_ignore_ascii_case(policy_col)
                || col
                    .split('.')
                    .next_back()
                    .is_some_and(|b| b.eq_ignore_ascii_case(policy_col))
                || field.column.eq_ignore_ascii_case(policy_col)
                || field.name.eq_ignore_ascii_case(policy_col)
        });
        let Some((field, op, col, col_span)) = matched else {
            return Err(syn::Error::new(
                *policy_span,
                format!(
                    "Table '{table_raw}' requires scope column '{policy_col}' (configured in parsql.toml [scope.tables]): add a non-Option '{policy_col}' filter field to `{struct_name}` or add #[allow_unscoped]"
                ),
            ));
        };
        if field.is_option {
            return Err(syn::Error::new_spanned(
                &field.ident,
                format!(
                    "Scoped column '{policy_col}' (configured in parsql.toml [scope.tables]) on Filterable `{struct_name}` must not be Option<T> so the scope predicate cannot be skipped at runtime (or add #[allow_unscoped])"
                ),
            ));
        }
        if matches!(op, FilterOpKind::IsNull | FilterOpKind::IsNotNull) {
            return Err(syn::Error::new_spanned(
                &field.ident,
                format!(
                    "Scoped column '{policy_col}' (configured in parsql.toml [scope.tables]) on Filterable `{struct_name}` cannot use is_null/is_not_null"
                ),
            ));
        }
        if !field.is_scope
            && !struct_scoped
                .iter()
                .any(|(sc, _)| col == sc || &field.column == sc || &field.name == sc)
        {
            scoped_cols_for_check.push((col.clone(), *col_span));
        }
    }

    let mut filter_stmts = Vec::with_capacity(filter_fields.len());
    for (field, op, col, col_span) in filter_fields {
        let is_scoped = field.is_scope
            || struct_scoped.iter().any(|(scoped_col, _)| {
                &col == scoped_col || &field.column == scoped_col || &field.name == scoped_col
            });
        if is_scoped {
            if field.is_option {
                return Err(syn::Error::new_spanned(
                    &field.ident,
                    format!(
                        "#[scope] field '{}' on Filterable must not be Option<T> so the scope predicate cannot be skipped at runtime",
                        field.name
                    ),
                ));
            }
            if matches!(op, FilterOpKind::IsNull | FilterOpKind::IsNotNull) {
                return Err(syn::Error::new_spanned(
                    &field.ident,
                    format!(
                        "#[scope] field '{}' on Filterable cannot use is_null/is_not_null because the scope predicate cannot be skipped at runtime",
                        field.name
                    ),
                ));
            }
            scoped_cols_for_check.push((col.clone(), col_span));
        }

        let field_ident = &field.ident;
        let is_option = field.is_option;
        let is_sql_enum = field.column_spec.is_sql_enum;

        match op {
            FilterOpKind::In => {
                let push_item = if is_sql_enum {
                    quote!(params.push(val.as_str_ref() as &(#param_ty));)
                } else {
                    quote!(params.push(val as &(#param_ty));)
                };
                if is_option {
                    filter_stmts.push(quote! {
                        if let Some(ref vals) = self.#field_ident {
                            buf.push_in_condition(#col, vals.len())?;
                            for val in vals.iter() {
                                #push_item
                            }
                        }
                    });
                } else {
                    filter_stmts.push(quote! {
                        buf.push_in_condition(#col, self.#field_ident.len())?;
                        for val in self.#field_ident.iter() {
                            #push_item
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
                    let push_val = if is_sql_enum {
                        quote!(params.push(val.as_str_ref() as &(#param_ty));)
                    } else {
                        quote!(params.push(val as &(#param_ty));)
                    };
                    filter_stmts.push(quote! {
                        if let Some(ref val) = self.#field_ident {
                            let _ = buf.push_where_condition(#col, #op_tokens)?;
                            #push_val
                        }
                    });
                } else {
                    let push_val = if is_sql_enum {
                        quote!(params.push(self.#field_ident.as_str_ref() as &(#param_ty));)
                    } else {
                        quote!(params.push(&self.#field_ident as &(#param_ty));)
                    };
                    filter_stmts.push(quote! {
                        let _ = buf.push_where_condition(#col, #op_tokens)?;
                        #push_val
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

    let sort_stmt = match (&keyset_field, sort_field) {
        (Some(_), _) => quote!(),
        (None, Some((ident, true))) => quote! {
            if let Some(ref sort) = self.#ident {
                buf.push_order_by(sort, ALLOWED_ORDER_BY)?;
            } else {
                #default_order_stmt
            }
        },
        (None, Some((ident, false))) => quote! {
            buf.push_order_by(&self.#ident, ALLOWED_ORDER_BY)?;
        },
        (None, None) => default_order_stmt.clone(),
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

    let keyset_stmt = if let Some((ident, spec, is_option)) = keyset_field {
        let cols = &spec.columns;
        let dir_tokens = if spec.descending {
            quote!(#core_path::query::SortDirection::Desc)
        } else {
            quote!(#core_path::query::SortDirection::Asc)
        };
        let push_cursor_params = if cols.len() == 1 {
            quote!(params.push(after as &(#param_ty));)
        } else {
            let tuple_pushes = (0..cols.len()).map(|idx| {
                let index = syn::Index::from(idx);
                quote!(params.push(&after.#index as &(#param_ty));)
            });
            quote!(#(#tuple_pushes)*)
        };
        let apply_ks = quote! {
            if let Some(ref after) = ks.after {
                let _ = buf.push_keyset_condition(&[#(#cols),*], #dir_tokens)?;
                #push_cursor_params
            }
            buf.push_keyset_order_by(&[#(#cols),*], #dir_tokens)?;
            buf.push_pagination(#core_path::query::Pagination::new(Some(ks.limit), None));
        };
        if is_option {
            quote! {
                if let Some(ref ks) = self.#ident {
                    #apply_ks
                } else {
                    #default_order_stmt
                }
            }
        } else {
            quote! {
                let ks = &self.#ident;
                #apply_ks
            }
        }
    } else {
        quote!()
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
        &scoped_cols_for_check,
        table_span,
    )?;

    Ok(quote! {
        #schema_tracker
        #policy_tracker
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
                #keyset_stmt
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

#[cfg(test)]
mod tests {
    use super::*;
    use syn::parse_quote;

    #[test]
    fn filterable_scope_valid_and_rejects_option() {
        let valid: DeriveInput = parse_quote! {
            #[table("items")]
            #[scope("tenant_id")]
            struct ScopedFilter {
                tenant_id: i64,
                #[scope]
                #[column("org_id")]
                org: i64,
                title: Option<String>,
            }
        };
        let ts = expand_filterable(&valid, true).expect("Filterable with non-Option scope should expand");
        let code = ts.to_string();
        assert!(code.contains("push_where_condition (\"tenant_id\""), "got: {code}");
        assert!(code.contains("push_where_condition (\"org_id\""), "got: {code}");

        let option_field_scope: DeriveInput = parse_quote! {
            #[table("items")]
            struct BadFieldScopeFilter {
                #[scope]
                tenant_id: Option<i64>,
            }
        };
        let err = expand_filterable(&option_field_scope, false).unwrap_err();
        assert_eq!(
            err.to_string(),
            "#[scope] field 'tenant_id' on Filterable must not be Option<T> so the scope predicate cannot be skipped at runtime"
        );

        let option_struct_scope: DeriveInput = parse_quote! {
            #[table("items")]
            #[scope("tenant_id")]
            struct BadStructScopeFilter {
                tenant_id: Option<i64>,
            }
        };
        let err = expand_filterable(&option_struct_scope, true).unwrap_err();
        assert_eq!(
            err.to_string(),
            "#[scope] field 'tenant_id' on Filterable must not be Option<T> so the scope predicate cannot be skipped at runtime"
        );

        let missing_scope_field: DeriveInput = parse_quote! {
            #[table("items")]
            #[scope("tenant_id")]
            struct MissingScopeFieldFilter {
                name: Option<String>,
            }
        };
        let err = expand_filterable(&missing_scope_field, true).unwrap_err();
        assert!(
            err.to_string()
                .contains("Scoped column 'tenant_id' has no matching filter field"),
            "got: {err}"
        );
    }

    #[test]
    fn filterable_sql_enum_binds_via_as_str() {
        let input: DeriveInput = parse_quote! {
            #[table("devices")]
            struct DeviceFilter {
                #[column(sql_enum)]
                required_state: DeviceState,
                #[column(sql_enum)]
                #[filter(op = "ne")]
                excluded_state: Option<DeviceState>,
                #[column(sql_enum)]
                #[filter(op = "in")]
                allowed_states: Option<Vec<DeviceState>>,
            }
        };
        let ts = expand_filterable(&input, true).expect("Filterable with sql_enum should expand");
        let code = ts.to_string();
        assert!(code.contains("required_state . as_str_ref ()"), "got: {code}");
        assert!(code.contains("val . as_str_ref ()"), "got: {code}");
    }

    #[test]
    fn filterable_keyset_expands_single_and_composite_option_cursors() {
        let single_req: DeriveInput = parse_quote! {
            #[table("posts")]
            struct PostCursorFilter {
                tenant_id: i64,
                #[keyset(column = "id", direction = "desc")]
                cursor: Keyset<i64>,
            }
        };
        let code_single = expand_filterable(&single_req, false)
            .expect("single-col required Keyset should expand")
            .to_string();
        assert!(
            code_single.contains("push_keyset_condition (& [\"id\"]"),
            "got: {code_single}"
        );
        assert!(code_single.contains("SortDirection :: Desc"), "got: {code_single}");
        assert!(code_single.contains("params . push (after as &"), "got: {code_single}");
        assert!(
            code_single.contains("push_keyset_order_by (& [\"id\"]"),
            "got: {code_single}"
        );

        let composite_opt: DeriveInput = parse_quote! {
            #[table("posts")]
            #[default_order_by("id ASC")]
            struct CompositeCursorFilter {
                tenant_id: i64,
                #[keyset(columns = "created_at, id")]
                cursor: Option<Keyset<(i64, i64)>>,
            }
        };
        let code_comp = expand_filterable(&composite_opt, true)
            .expect("composite optional Keyset should expand")
            .to_string();
        assert!(
            code_comp.contains("push_keyset_condition (& [\"created_at\" , \"id\"]"),
            "got: {code_comp}"
        );
        assert!(code_comp.contains("SortDirection :: Asc"), "got: {code_comp}");
        assert!(code_comp.contains("after . 0"), "got: {code_comp}");
        assert!(code_comp.contains("after . 1"), "got: {code_comp}");
        assert!(code_comp.contains("ORDER BY id ASC"), "got: {code_comp}");
    }
}
