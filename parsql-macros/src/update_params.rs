use proc_macro::TokenStream;
use quote::quote;
use syn::{parse_macro_input, DeriveInput};

use crate::ident::{
    collect_field_infos, generate_params_trait_impl, get_multi_lit_str_attrs,
    get_single_lit_str_attr, resolve_update_fields, FieldInfo,
};
use crate::tokenizer::{tokenize_clause, ParamRegistry};

pub(crate) fn derive_update_params_sqlite_impl(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_update_params(&input, true) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

pub(crate) fn derive_update_params_postgres_impl(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_update_params(&input, false) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

fn expand_update_params(
    input: &DeriveInput,
    is_sqlite: bool,
) -> syn::Result<proc_macro2::TokenStream> {
    let struct_name = &input.ident;
    let struct_span = struct_name.span();
    let fields = collect_field_infos(input)?;
    let field_names: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();

    let version_fields: Vec<_> = fields.iter().filter(|f| f.is_version).collect();
    if version_fields.len() > 1 {
        return Err(syn::Error::new_spanned(
            &version_fields[1].ident,
            "at most one `#[version]` field is allowed per UpdateParams struct",
        ));
    }
    let version_field = version_fields.into_iter().next().cloned();

    let (update_fields, _) =
        resolve_update_fields(&input.attrs, &fields, struct_name, struct_span)?;

    let update_exprs: Vec<_> = get_multi_lit_str_attrs(&input.attrs, "update_expr")?
        .into_iter()
        .filter(|(s, _)| !s.trim().is_empty())
        .collect();

    if update_fields.is_empty() && update_exprs.is_empty() && version_field.is_none() {
        return Err(syn::Error::new(
            struct_span,
            "UpdateParams requires `#[update(\"...\")]`, `#[update_expr(\"...\")]`, or a `#[version]` field",
        ));
    }

    let mut registry = ParamRegistry::new(update_fields.len() + 1);
    for (expr, span) in update_exprs {
        let _ = tokenize_clause(expr.trim(), &field_names, &mut registry, span)?;
    }

    let where_clause = get_single_lit_str_attr(&input.attrs, "where_clause")?;
    if let Some((clause, span)) = where_clause {
        let trimmed = clause.trim();
        if !trimmed.is_empty() {
            let _ = tokenize_clause(trimmed, &field_names, &mut registry, span)?;
        }
    }

    let extra_fields: Vec<FieldInfo> = registry
        .params()
        .iter()
        .map(|name| {
            fields
                .iter()
                .find(|f| &f.name == name)
                .expect("validated by tokenize_clause")
                .clone()
        })
        .collect();

    let mut all_fields: Vec<FieldInfo> = update_fields.into_iter().chain(extra_fields).collect();
    if let Some(vf) = version_field {
        all_fields.push(vf);
    }
    Ok(generate_params_trait_impl(
        struct_name,
        &input.generics,
        quote!(UpdateParams),
        is_sqlite,
        &all_fields,
    ))
}
