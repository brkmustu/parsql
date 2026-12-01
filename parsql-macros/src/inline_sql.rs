use std::collections::HashSet;

use proc_macro::TokenStream;
use quote::{format_ident, quote};
use syn::{
    parse::{Parse, ParseStream},
    parse_macro_input, punctuated::Punctuated, Expr, Ident, LitStr, Token, Type,
};

use crate::tokenizer::{tokenize_clause, ParamRegistry};

struct InlineBinding {
    name: Ident,
    expr: Expr,
    owned: bool,
}

pub(crate) struct InlineSqlInput {
    hygienic_paths: Option<(syn::Path, syn::Path)>,
    sql: LitStr,
    result_ty: Option<Type>,
    bindings: Vec<InlineBinding>,
    owned_all: bool,
    scoped_cols: Vec<(String, proc_macro2::Span)>,
    unscoped: bool,
}

fn parse_optional_hygienic_paths(
    input: ParseStream<'_>,
) -> syn::Result<Option<(syn::Path, syn::Path)>> {
    if !input.peek(Token![@]) {
        return Ok(None);
    }
    let _: Token![@] = input.parse()?;
    let k1: Ident = input.parse()?;
    if k1 != "core" {
        return Err(syn::Error::new_spanned(k1, "expected `core`"));
    }
    let _: Token![=] = input.parse()?;
    let core_path: syn::Path = input.parse()?;
    let _: Token![,] = input.parse()?;
    let _: Token![@] = input.parse()?;
    let k2: Ident = input.parse()?;
    if k2 != "to_sql" {
        return Err(syn::Error::new_spanned(k2, "expected `to_sql`"));
    }
    let _: Token![=] = input.parse()?;
    let to_sql_path: syn::Path = input.parse()?;
    let _: Token![;] = input.parse()?;
    Ok(Some((core_path, to_sql_path)))
}

struct InlinePrefixes {
    owned_all: bool,
    scoped_cols: Vec<(String, proc_macro2::Span)>,
    unscoped: bool,
}

fn parse_inline_prefixes(input: ParseStream<'_>) -> syn::Result<InlinePrefixes> {
    let mut owned_all = false;
    let mut scoped_cols: Vec<(String, proc_macro2::Span)> = Vec::new();
    let mut seen_scoped = false;
    let mut unscoped = false;

    while input.peek(Ident) {
        let kw: Ident = input.parse()?;
        if kw == "owned" {
            if owned_all {
                return Err(syn::Error::new_spanned(kw, "duplicate `owned` modifier"));
            }
            owned_all = true;
        } else if kw == "unscoped" {
            if unscoped {
                return Err(syn::Error::new_spanned(kw, "duplicate `unscoped` modifier"));
            }
            unscoped = true;
        } else if kw == "scoped" {
            if seen_scoped {
                return Err(syn::Error::new_spanned(
                    kw,
                    "duplicate `scoped(...)` modifier",
                ));
            }
            seen_scoped = true;
            if !input.peek(syn::token::Paren) {
                return Err(syn::Error::new_spanned(
                    kw,
                    "`scoped` requires column arguments, e.g. `scoped(\"tenant_id\")`",
                ));
            }
            let content;
            syn::parenthesized!(content in input);
            let lits = Punctuated::<LitStr, Token![,]>::parse_terminated(&content)?;
            if lits.is_empty() {
                return Err(syn::Error::new_spanned(
                    kw,
                    "`scoped(...)` requires at least one column name",
                ));
            }
            for lit in lits {
                let col = lit.value().trim().to_string();
                crate::ident::quote_qualified_ident(&col)
                    .map_err(|e| syn::Error::new(lit.span(), e))?;
                scoped_cols.push((col, lit.span()));
            }
        } else {
            return Err(syn::Error::new_spanned(
                kw,
                "expected SQL string literal or `owned` / `scoped(...)` / `unscoped` modifier",
            ));
        }
    }

    if unscoped && !scoped_cols.is_empty() {
        return Err(syn::Error::new(
            scoped_cols[0].1,
            "cannot combine `scoped(...)` and `unscoped`",
        ));
    }

    Ok(InlinePrefixes {
        owned_all,
        scoped_cols,
        unscoped,
    })
}

fn parse_bindings(input: ParseStream<'_>) -> syn::Result<Vec<InlineBinding>> {
    let mut bindings = Vec::new();
    while !input.is_empty() {
        let mut owned = false;
        if input.peek(Ident) && input.peek2(Ident) {
            let fork = input.fork();
            let kw: Ident = fork.parse()?;
            if kw == "owned" {
                let _: Ident = input.parse()?;
                owned = true;
            }
        }
        let name: Ident = input.parse()?;
        let expr: Expr = if input.peek(Token![=]) {
            let _: Token![=] = input.parse()?;
            input.parse()?
        } else {
            syn::parse_quote!(#name)
        };
        bindings.push(InlineBinding { name, expr, owned });
        if input.peek(Token![,]) {
            let _: Token![,] = input.parse()?;
        } else {
            break;
        }
    }
    if !input.is_empty() {
        return Err(input.error("expected `,` between SQL parameter bindings"));
    }
    Ok(bindings)
}

pub(crate) struct InlineQueryParser(pub(crate) InlineSqlInput);

impl Parse for InlineQueryParser {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let hygienic_paths = parse_optional_hygienic_paths(input)?;
        let prefixes = parse_inline_prefixes(input)?;
        let sql: LitStr = input.parse()?;
        let result_ty = if input.peek(Token![=>]) {
            let _: Token![=>] = input.parse()?;
            Some(input.parse::<Type>()?)
        } else {
            None
        };
        if input.peek(Token![,]) {
            let _: Token![,] = input.parse()?;
        }
        let bindings = parse_bindings(input)?;
        Ok(Self(InlineSqlInput {
            hygienic_paths,
            sql,
            result_ty,
            bindings,
            owned_all: prefixes.owned_all,
            scoped_cols: prefixes.scoped_cols,
            unscoped: prefixes.unscoped,
        }))
    }
}

pub(crate) struct InlineExecParser(pub(crate) InlineSqlInput);

impl Parse for InlineExecParser {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let hygienic_paths = parse_optional_hygienic_paths(input)?;
        let prefixes = parse_inline_prefixes(input)?;
        let sql: LitStr = input.parse()?;
        if input.peek(Token![,]) {
            let _: Token![,] = input.parse()?;
        }
        let bindings = parse_bindings(input)?;
        Ok(Self(InlineSqlInput {
            hygienic_paths,
            sql,
            result_ty: None,
            bindings,
            owned_all: prefixes.owned_all,
            scoped_cols: prefixes.scoped_cols,
            unscoped: prefixes.unscoped,
        }))
    }
}

pub(crate) fn expand_inline_query_impl(input: TokenStream, is_sqlite: bool) -> TokenStream {
    let parsed = parse_macro_input!(input as InlineQueryParser);
    match expand_inline_sql(parsed.0, is_sqlite, true) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

pub(crate) fn expand_inline_exec_impl(input: TokenStream, is_sqlite: bool) -> TokenStream {
    let parsed = parse_macro_input!(input as InlineExecParser);
    match expand_inline_sql(parsed.0, is_sqlite, false) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

enum SqlPart {
    Lit(String),
    Cols {
        alias: Option<String>,
        ty: Box<Type>,
    },
}

fn split_cols_macros(sql: &str, span: proc_macro2::Span) -> syn::Result<Vec<SqlPart>> {
    let mut parts = Vec::new();
    let mut lit_buf = String::with_capacity(sql.len());
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        let ch = sql[i..].chars().next().expect("valid utf-8");
        match ch {
            '\'' => {
                let start = i;
                i += 1;
                while i < len {
                    if bytes[i] == b'\'' {
                        i += 1;
                        if i < len && bytes[i] == b'\'' {
                            i += 1;
                        } else {
                            break;
                        }
                    } else {
                        i += sql[i..].chars().next().expect("valid utf-8").len_utf8();
                    }
                }
                lit_buf.push_str(&sql[start..i]);
            }
            '"' => {
                let start = i;
                i += 1;
                while i < len {
                    if bytes[i] == b'"' {
                        i += 1;
                        if i < len && bytes[i] == b'"' {
                            i += 1;
                        } else {
                            break;
                        }
                    } else {
                        i += sql[i..].chars().next().expect("valid utf-8").len_utf8();
                    }
                }
                lit_buf.push_str(&sql[start..i]);
            }
            '-' if i + 1 < len && bytes[i + 1] == b'-' => {
                let start = i;
                i += 2;
                while i < len && bytes[i] != b'\n' {
                    i += sql[i..].chars().next().expect("valid utf-8").len_utf8();
                }
                lit_buf.push_str(&sql[start..i]);
            }
            '/' if i + 1 < len && bytes[i + 1] == b'*' => {
                let start = i;
                i += 2;
                while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += sql[i..].chars().next().expect("valid utf-8").len_utf8();
                }
                i = if i + 1 < len { i + 2 } else { len };
                lit_buf.push_str(&sql[start..i]);
            }
            ':' if i + 1 < len && bytes[i + 1] == b':' => {
                lit_buf.push_str("::");
                i += 2;
            }
            ':' if sql[i..].starts_with(":cols(") => {
                if !lit_buf.is_empty() {
                    parts.push(SqlPart::Lit(std::mem::take(&mut lit_buf)));
                }
                let inner_start = i + ":cols(".len();
                let mut depth = 1usize;
                let mut j = inner_start;
                while j < len && depth > 0 {
                    match bytes[j] {
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                    j += 1;
                }
                if depth != 0 {
                    return Err(syn::Error::new(
                        span,
                        "unclosed `:cols(...)` projection macro in SQL string",
                    ));
                }
                let type_str = sql[inner_start..j - 1].trim();
                if type_str.is_empty() {
                    return Err(syn::Error::new(
                        span,
                        "`:cols(...)` requires an entity type path (e.g. `:cols(User)`)",
                    ));
                }
                let (alias, ty_str) = if let Some((raw_alias, raw_ty)) = type_str.split_once('.') {
                    let alias_trimmed = raw_alias.trim();
                    crate::ident::validate_simple_ident(alias_trimmed).map_err(|e| {
                        syn::Error::new(
                            span,
                            format!("invalid table alias inside `:cols({type_str})`: {e}"),
                        )
                    })?;
                    let ty_trimmed = raw_ty.trim();
                    if ty_trimmed.is_empty() {
                        return Err(syn::Error::new(
                            span,
                            format!("`:cols({type_str})` requires an entity type path after `.`"),
                        ));
                    }
                    (Some(alias_trimmed.to_string()), ty_trimmed)
                } else {
                    (None, type_str)
                };
                let ty: Type = syn::parse_str(ty_str).map_err(|e| {
                    syn::Error::new(span, format!("invalid type inside `:cols({type_str})`: {e}"))
                })?;
                parts.push(SqlPart::Cols {
                    alias,
                    ty: Box::new(ty),
                });
                i = j;
            }
            _ => {
                lit_buf.push(ch);
                i += ch.len_utf8();
            }
        }
    }

    if !lit_buf.is_empty() || parts.is_empty() {
        parts.push(SqlPart::Lit(lit_buf));
    }

    Ok(parts)
}

pub(crate) fn expand_inline_sql(
    parsed: InlineSqlInput,
    is_sqlite: bool,
    is_query: bool,
) -> syn::Result<proc_macro2::TokenStream> {
    let mut seen = HashSet::new();
    let mut binding_names = Vec::with_capacity(parsed.bindings.len());
    for b in &parsed.bindings {
        let raw = b.name.to_string();
        let name = raw.strip_prefix("r#").unwrap_or(&raw).to_string();
        if !seen.insert(name.clone()) {
            return Err(syn::Error::new_spanned(
                &b.name,
                format!("duplicate SQL parameter binding '{name}'"),
            ));
        }
        binding_names.push(name);
    }

    let raw_parts = split_cols_macros(&parsed.sql.value(), parsed.sql.span())?;
    let mut registry = ParamRegistry::new(1);
    let mut has_cols = false;
    let mut tok_parts: Vec<SqlPart> = Vec::with_capacity(raw_parts.len());
    let mut check_pg = String::with_capacity(parsed.sql.value().len() + 8);
    let mut check_sq = String::with_capacity(parsed.sql.value().len() + 8);

    for part in raw_parts {
        match part {
            SqlPart::Lit(seg) => {
                let tokenized =
                    tokenize_clause(&seg, &binding_names, &mut registry, parsed.sql.span())?;
                check_pg.push_str(&tokenized.postgres);
                check_sq.push_str(&tokenized.sqlite);
                let chosen = if is_sqlite {
                    tokenized.sqlite
                } else {
                    tokenized.postgres
                };
                tok_parts.push(SqlPart::Lit(chosen));
            }
            SqlPart::Cols { alias, ty } => {
                has_cols = true;
                if let Some(ref alias_str) = alias {
                    let aliased_star = format!("{alias_str}.*");
                    check_pg.push_str(&aliased_star);
                    check_sq.push_str(&aliased_star);
                } else {
                    check_pg.push('*');
                    check_sq.push('*');
                }
                tok_parts.push(SqlPart::Cols { alias, ty });
            }
        }
    }

    for (b, name) in parsed.bindings.iter().zip(binding_names.iter()) {
        if !registry.params().iter().any(|p| p == name) {
            return Err(syn::Error::new_spanned(
                &b.name,
                format!("unused SQL parameter binding '{name}': not referenced as :{name} in SQL"),
            ));
        }
    }

    if !parsed.scoped_cols.is_empty() {
        crate::scope_policy::validate_inline_explicit_scope(&check_pg, &parsed.scoped_cols)?;
    }

    let policy_tracker = if !parsed.unscoped {
        if let Some(policy) = crate::scope_policy::load_scope_policy(parsed.sql.span())? {
            crate::scope_policy::validate_inline_policy_scope(
                &check_pg,
                &policy,
                parsed.sql.span(),
            )?;
            policy.tracker
        } else {
            proc_macro2::TokenStream::new()
        }
    } else {
        proc_macro2::TokenStream::new()
    };

    let schema_tracker = crate::schema_check::validate_inline_sql(
        &check_pg,
        &check_sq,
        is_sqlite,
        is_query,
        parsed.result_ty.as_ref(),
        parsed.sql.span(),
    )?;

    let (core_path, to_sql_path): (syn::Path, syn::Path) = match parsed.hygienic_paths {
        Some(paths) => paths,
        None => (
            crate::crate_path::resolve_core_path(),
            crate::crate_path::resolve_to_sql_path(is_sqlite),
        ),
    };

    let sql_const_expr = if !has_cols {
        let single_sql = match tok_parts.into_iter().next() {
            Some(SqlPart::Lit(s)) => s,
            _ => String::new(),
        };
        quote!(#single_sql)
    } else {
        let mut len_exprs = Vec::with_capacity(tok_parts.len());
        let mut part_exprs = Vec::with_capacity(tok_parts.len());
        for part in tok_parts {
            match part {
                SqlPart::Lit(lit) => {
                    len_exprs.push(quote!(#lit.len()));
                    part_exprs.push(quote!(.push_str(#lit)));
                }
                SqlPart::Cols { alias: None, ty } => {
                    len_exprs.push(quote!(<#ty as #core_path::traits::HasColumns>::COLUMNS.len()));
                    part_exprs.push(
                        quote!(.push_str(<#ty as #core_path::traits::HasColumns>::COLUMNS)),
                    );
                }
                SqlPart::Cols {
                    alias: Some(alias),
                    ty,
                } => {
                    len_exprs.push(quote!(
                        #core_path::query::ConstSqlBuf::<0>::prefixed_columns_len(
                            #alias,
                            <#ty as #core_path::traits::HasColumns>::COLUMN_NAMES
                        )
                    ));
                    part_exprs.push(quote!(
                        .push_prefixed_columns(
                            #alias,
                            <#ty as #core_path::traits::HasColumns>::COLUMN_NAMES
                        )
                    ));
                }
            }
        }
        quote! {{
            const __PARSQL_SQL_LEN: usize = #(#len_exprs)+*;
            const __PARSQL_SQL_BUF: #core_path::query::ConstSqlBuf<__PARSQL_SQL_LEN> =
                #core_path::query::ConstSqlBuf::new()#(#part_exprs)*;
            __PARSQL_SQL_BUF.as_str()
        }}
    };

    let dialect_ty = if is_sqlite {
        quote!(#core_path::dialect::Sqlite)
    } else {
        quote!(#core_path::dialect::Postgres)
    };
    let param_ty = if is_sqlite {
        quote!(dyn #to_sql_path + '__parsql_p)
    } else {
        quote!(dyn #to_sql_path + Sync + '__parsql_p)
    };
    let param_bound = if is_sqlite {
        quote!(#to_sql_path + '__parsql_p)
    } else {
        quote!(#to_sql_path + Sync + '__parsql_p)
    };

    let ordered_indices: Vec<usize> = registry
        .params()
        .iter()
        .map(|name| {
            binding_names
                .iter()
                .position(|b| b == name)
                .expect("validated by tokenize_clause")
        })
        .collect();

    let field_idents: Vec<Ident> = (0..parsed.bindings.len())
        .map(|i| format_ident!("__f{i}"))
        .collect();
    let type_idents: Vec<Ident> = (0..parsed.bindings.len())
        .map(|i| format_ident!("__T{i}"))
        .collect();
    let field_exprs: Vec<proc_macro2::TokenStream> = parsed
        .bindings
        .iter()
        .map(|b| {
            let expr = &b.expr;
            if parsed.owned_all || b.owned {
                quote!(#core_path::traits::IntoOwnedParam::into_owned_param(#expr))
            } else {
                quote!(#expr)
            }
        })
        .collect();
    let ordered_field_idents: Vec<&Ident> =
        ordered_indices.iter().map(|&idx| &field_idents[idx]).collect();

    let struct_def = if parsed.bindings.is_empty() {
        quote!(struct __ParsqlInline;)
    } else {
        quote!(struct __ParsqlInline<#(#type_idents),*> { #(#field_idents: #type_idents,)* })
    };

    let ty_params = if type_idents.is_empty() {
        quote!()
    } else {
        quote!(<#(#type_idents),*>)
    };

    let sql_impl = if is_query {
        let result_ty: Type = parsed.result_ty.unwrap_or_else(|| syn::parse_quote!(()));
        quote! {
            impl #ty_params #core_path::traits::SqlQuery<#dialect_ty> for __ParsqlInline #ty_params {
                type Result = #result_ty;
                const SQL: &'static str = #sql_const_expr;
            }
        }
    } else {
        quote! {
            impl #ty_params #core_path::traits::SqlCommand<#dialect_ty> for __ParsqlInline #ty_params {
                const SQL: &'static str = #sql_const_expr;
            }
        }
    };

    let len = ordered_field_idents.len();
    let params_body = match len {
        0 => quote!(Ok(#core_path::traits::Params::Empty)),
        1..=16 => {
            let variant = format_ident!("N{len}");
            quote!(Ok(#core_path::traits::Params::#variant([#(&self.#ordered_field_idents as &(#param_ty)),*])))
        }
        _ => {
            quote!(Ok(#core_path::traits::Params::Heap(vec![#(&self.#ordered_field_idents as &(#param_ty)),*])))
        }
    };
    let write_body = if ordered_field_idents.is_empty() {
        quote!(let _ = out; Ok(()))
    } else {
        quote!(#(out.push_ref(&self.#ordered_field_idents as &(#param_ty));)* Ok(()))
    };

    let impl_generics = if type_idents.is_empty() {
        quote!(<'__parsql_p>)
    } else {
        quote!(<'__parsql_p, #(#type_idents: #param_bound),*>)
    };

    let update_params_impl = if is_query {
        quote!()
    } else {
        quote! {
            impl #impl_generics #core_path::traits::UpdateParams<#param_ty> for __ParsqlInline #ty_params {
                #[inline]
                fn params(&self) -> #core_path::error::ParsqlResult<#core_path::traits::Params<'_, #param_ty>> {
                    #params_body
                }

                #[inline]
                fn write_params<'__parsql_a>(
                    &'__parsql_a self,
                    out: &mut #core_path::traits::ParamBatch<'__parsql_a, #param_ty>,
                ) -> #core_path::error::ParsqlResult<()>
                where
                    #param_ty: '__parsql_a,
                {
                    #write_body
                }
            }
        }
    };

    let ctor = if field_idents.is_empty() {
        quote!(__ParsqlInline)
    } else {
        quote!(__ParsqlInline { #(#field_idents: #field_exprs,)* })
    };

    Ok(quote! {{
        #schema_tracker
        #policy_tracker
        #struct_def
        #sql_impl
        impl #impl_generics #core_path::traits::SqlParams<#param_ty> for __ParsqlInline #ty_params {
            #[inline]
            fn params(&self) -> #core_path::error::ParsqlResult<#core_path::traits::Params<'_, #param_ty>> {
                #params_body
            }

            #[inline]
            fn write_params<'__parsql_a>(
                &'__parsql_a self,
                out: &mut #core_path::traits::ParamBatch<'__parsql_a, #param_ty>,
            ) -> #core_path::error::ParsqlResult<()>
            where
                #param_ty: '__parsql_a,
            {
                #write_body
            }
        }
        #update_params_impl
        #ctor
    }})
}

#[cfg(test)]
mod tests {
    use super::*;
    use proc_macro2::Span;

    #[test]
    fn split_cols_macros_supports_plain_and_aliased_entity_paths() {
        let parts = split_cols_macros(
            "SELECT :cols(User), :cols(crate::models::User), :cols(u.User), :cols(u.crate::models::User), ':cols(ignored.User)' FROM users u",
            Span::call_site(),
        )
        .expect("split_cols_macros should succeed");

        assert_eq!(parts.len(), 9);

        match &parts[1] {
            SqlPart::Cols { alias, ty } => {
                assert_eq!(alias.as_deref(), None);
                assert_eq!(quote!(#ty).to_string(), "User");
            }
            SqlPart::Lit(_) => panic!("expected Cols"),
        }
        match &parts[3] {
            SqlPart::Cols { alias, ty } => {
                assert_eq!(alias.as_deref(), None);
                assert_eq!(quote!(#ty).to_string(), "crate :: models :: User");
            }
            SqlPart::Lit(_) => panic!("expected Cols"),
        }
        match &parts[5] {
            SqlPart::Cols { alias, ty } => {
                assert_eq!(alias.as_deref(), Some("u"));
                assert_eq!(quote!(#ty).to_string(), "User");
            }
            SqlPart::Lit(_) => panic!("expected Cols"),
        }
        match &parts[7] {
            SqlPart::Cols { alias, ty } => {
                assert_eq!(alias.as_deref(), Some("u"));
                assert_eq!(quote!(#ty).to_string(), "crate :: models :: User");
            }
            SqlPart::Lit(_) => panic!("expected Cols"),
        }
        match &parts[8] {
            SqlPart::Lit(s) => {
                assert!(s.contains("':cols(ignored.User)'"), "got: {s}");
            }
            SqlPart::Cols { .. } => panic!("expected Lit for quoted :cols"),
        }
    }

    #[test]
    fn split_cols_macros_rejects_invalid_aliased_cols() {
        for bad in [
            "SELECT :cols()",
            "SELECT :cols(.User)",
            "SELECT :cols(1bad.User)",
            "SELECT :cols(u-1.User)",
            "SELECT :cols(u.)",
            "SELECT :cols(u.v.User)",
        ] {
            assert!(
                split_cols_macros(bad, Span::call_site()).is_err(),
                "expected error for `{bad}`"
            );
        }
    }

    #[test]
    fn expand_inline_sql_emits_prefixed_and_unprefixed_cols() {
        let aliased: InlineQueryParser = syn::parse2(quote!(
            @core = ::parsql_core, @to_sql = ::parsql_core::ToSql;
            "SELECT :cols(u.User), r.name FROM users u JOIN roles r ON r.id = u.role_id WHERE u.id = :id" => UserWithRole,
            id = user_id
        ))
        .unwrap();
        let code = expand_inline_sql(aliased.0, true, true)
            .unwrap()
            .to_string();
        assert!(
            code.contains("prefixed_columns_len (\"u\" , < User as :: parsql_core :: traits :: HasColumns > :: COLUMN_NAMES)"),
            "got: {code}"
        );
        assert!(
            code.contains("push_prefixed_columns (\"u\" , < User as :: parsql_core :: traits :: HasColumns > :: COLUMN_NAMES)"),
            "got: {code}"
        );

        let path_aliased: InlineQueryParser = syn::parse2(quote!(
            @core = ::parsql_core, @to_sql = ::parsql_core::ToSql;
            "SELECT :cols(u.crate::models::User) FROM users u" => crate::models::User
        ))
        .unwrap();
        let path_code = expand_inline_sql(path_aliased.0, false, true)
            .unwrap()
            .to_string();
        assert!(
            path_code.contains("prefixed_columns_len (\"u\" , < crate :: models :: User as :: parsql_core :: traits :: HasColumns > :: COLUMN_NAMES)"),
            "got: {path_code}"
        );
        assert!(
            path_code.contains("push_prefixed_columns (\"u\" , < crate :: models :: User as :: parsql_core :: traits :: HasColumns > :: COLUMN_NAMES)"),
            "got: {path_code}"
        );

        let plain: InlineQueryParser = syn::parse2(quote!(
            @core = ::parsql_core, @to_sql = ::parsql_core::ToSql;
            "SELECT :cols(crate::models::User) FROM users" => crate::models::User
        ))
        .unwrap();
        let plain_code = expand_inline_sql(plain.0, true, true)
            .unwrap()
            .to_string();
        assert!(
            plain_code.contains("< crate :: models :: User as :: parsql_core :: traits :: HasColumns > :: COLUMNS"),
            "got: {plain_code}"
        );
        assert!(
            !plain_code.contains("push_prefixed_columns"),
            "got: {plain_code}"
        );
    }
}
