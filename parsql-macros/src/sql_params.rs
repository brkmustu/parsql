use proc_macro::TokenStream;
use quote::quote;
use syn::{parse_macro_input, DeriveInput};

use crate::ident::{
    collect_field_infos, generate_params_trait_impl, get_single_lit_str_attr, FieldInfo,
};
use crate::tokenizer::{tokenize_clause, ParamRegistry};

pub(crate) fn derive_sql_params_sqlite_impl(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_sql_params(&input, true) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

pub(crate) fn derive_sql_params_postgres_impl(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_sql_params(&input, false) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

fn expand_sql_params(
    input: &DeriveInput,
    is_sqlite: bool,
) -> syn::Result<proc_macro2::TokenStream> {
    let struct_name = &input.ident;
    let fields = collect_field_infos(input)?;
    let field_names: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();

    let where_clause = get_single_lit_str_attr(&input.attrs, "where_clause")?;
    let having_clause = get_single_lit_str_attr(&input.attrs, "having")?;

    let ordered_fields: Vec<FieldInfo> = if where_clause.is_some() || having_clause.is_some() {
        let mut registry = ParamRegistry::new(1);
        if let Some((clause, span)) = where_clause {
            let trimmed = clause.trim();
            if !trimmed.is_empty() {
                let _ = tokenize_clause(trimmed, &field_names, &mut registry, span)?;
            }
        }
        if let Some((clause, span)) = having_clause {
            let trimmed = clause.trim();
            if !trimmed.is_empty() {
                let _ = tokenize_clause(trimmed, &field_names, &mut registry, span)?;
            }
        }
        registry
            .params()
            .iter()
            .map(|name| {
                fields
                    .iter()
                    .find(|f| &f.name == name)
                    .expect("validated by tokenize_clause")
                    .clone()
            })
            .collect()
    } else {
        fields
    };

    Ok(generate_params_trait_impl(
        struct_name,
        &input.generics,
        quote!(SqlParams),
        is_sqlite,
        &ordered_fields,
    ))
}
