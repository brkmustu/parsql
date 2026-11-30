use proc_macro::TokenStream;
use quote::quote;
use syn::{parse_macro_input, DeriveInput};

use crate::ident::{collect_field_infos, get_single_lit_str_attr, quote_ident};

pub(crate) fn derive_from_row_sqlite_impl(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_from_row(&input, DialectTarget::Sqlite) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

pub(crate) fn derive_from_row_postgres_impl(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_from_row(&input, DialectTarget::Postgres) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

#[derive(Clone, Copy)]
enum DialectTarget {
    Sqlite,
    Postgres,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RowLookupMode {
    ByName,
    ByIndex,
}

fn parse_from_row_opts(attrs: &[syn::Attribute]) -> syn::Result<(RowLookupMode, bool)> {
    let mut mode: Option<RowLookupMode> = None;
    let mut skip_columns = false;
    for attr in attrs {
        if attr.path().is_ident("from_row") {
            if mode.is_some() || skip_columns {
                return Err(syn::Error::new_spanned(
                    attr,
                    "duplicate `#[from_row(...)]` attribute",
                ));
            }
            let mut parsed: Option<RowLookupMode> = None;
            let mut parsed_any = false;
            attr.parse_nested_meta(|meta| {
                parsed_any = true;
                if meta.path.is_ident("by_index") {
                    if parsed.is_some() {
                        return Err(meta.error("conflicting `#[from_row(...)]` options"));
                    }
                    parsed = Some(RowLookupMode::ByIndex);
                    Ok(())
                } else if meta.path.is_ident("by_name") {
                    if parsed.is_some() {
                        return Err(meta.error("conflicting `#[from_row(...)]` options"));
                    }
                    parsed = Some(RowLookupMode::ByName);
                    Ok(())
                } else if meta.path.is_ident("skip_columns") {
                    skip_columns = true;
                    Ok(())
                } else {
                    Err(meta.error("expected `by_index`, `by_name`, or `skip_columns`"))
                }
            })?;
            if !parsed_any {
                return Err(syn::Error::new_spanned(
                    attr,
                    "expected `#[from_row(by_index)]`, `#[from_row(by_name)]`, or `#[from_row(skip_columns)]`",
                ));
            }
            if let Some(m) = parsed {
                mode = Some(m);
            }
        }
    }
    Ok((mode.unwrap_or(RowLookupMode::ByName), skip_columns))
}

fn is_string_type(ty: &syn::Type) -> bool {
    if let syn::Type::Path(tp) = ty
        && let Some(last) = tp.path.segments.last()
    {
        return last.ident == "String";
    }
    false
}

fn generate_field_decode(
    field: &crate::ident::FieldInfo,
    lookup_key: &proc_macro2::TokenStream,
    is_sqlite: bool,
    core_path: &syn::Path,
) -> proc_macro2::TokenStream {
    let field_ident = &field.ident;
    let col_name = field.column.as_str();
    let get_method = if is_sqlite {
        quote!(get)
    } else {
        quote!(try_get)
    };

    let map_err = quote!(|e| #core_path::error::ParsqlError::ColumnDecode {
        column: #col_name.to_string(),
        message: e.to_string(),
    });

    if field.column_spec.is_json {
        if let Some(ref inner_ty) = field.inner_option_ty {
            return quote! {
                #field_ident: {
                    let __parsql_raw: Option<String> = row.#get_method(#lookup_key).map_err(#map_err)?;
                    __parsql_raw
                        .map(|s| serde_json::from_str::<#inner_ty>(&s))
                        .transpose()
                        .map_err(#map_err)?
                }
            };
        }
        let field_ty = &field.ty;
        return quote! {
            #field_ident: {
                let __parsql_raw: String = row.#get_method(#lookup_key).map_err(#map_err)?;
                serde_json::from_str::<#field_ty>(&__parsql_raw).map_err(#map_err)?
            }
        };
    }

    if field.column_spec.is_bool_int {
        if field.is_option {
            return quote! {
                #field_ident: {
                    let __parsql_raw: Option<i64> = row.#get_method(#lookup_key).map_err(#map_err)?;
                    __parsql_raw.map(|__parsql_b| __parsql_b != 0)
                }
            };
        }
        return quote! {
            #field_ident: {
                let __parsql_raw: i64 = row.#get_method(#lookup_key).map_err(#map_err)?;
                __parsql_raw != 0
            }
        };
    }

    if field.column_spec.is_sql_enum {
        if let Some(ref inner_ty) = field.inner_option_ty {
            return quote! {
                #field_ident: {
                    let __parsql_raw: Option<String> = row.#get_method(#lookup_key).map_err(#map_err)?;
                    __parsql_raw
                        .map(|__parsql_v| <#inner_ty as ::core::str::FromStr>::from_str(&__parsql_v))
                        .transpose()
                        .map_err(#map_err)?
                }
            };
        }
        let field_ty = &field.ty;
        return quote! {
            #field_ident: {
                let __parsql_raw: String = row.#get_method(#lookup_key).map_err(#map_err)?;
                <#field_ty as ::core::str::FromStr>::from_str(&__parsql_raw).map_err(#map_err)?
            }
        };
    }

    if let Some(ref parse_fn) = field.column_spec.parse_fn {
        let db_ty = field
            .column_spec
            .try_from
            .as_ref()
            .expect("try_from defaulted to String when parse is set");
        let pass_arg = if is_string_type(db_ty) {
            quote!(&__parsql_v)
        } else {
            quote!(__parsql_v)
        };
        if field.is_option {
            return quote! {
                #field_ident: {
                    let __parsql_raw: Option<#db_ty> = row.#get_method(#lookup_key).map_err(#map_err)?;
                    __parsql_raw
                        .map(|__parsql_v| {
                            #[allow(unreachable_code)]
                            #parse_fn(#pass_arg).map_err(#map_err)
                        })
                        .transpose()?
                }
            };
        }
        return quote! {
            #field_ident: {
                let __parsql_v: #db_ty = row.#get_method(#lookup_key).map_err(#map_err)?;
                #[allow(unreachable_code)]
                #parse_fn(#pass_arg).map_err(#map_err)?
            }
        };
    }

    if let Some(ref try_from_ty) = field.column_spec.try_from {
        if let Some(ref inner_ty) = field.inner_option_ty {
            return quote! {
                #field_ident: {
                    let __parsql_raw: Option<#try_from_ty> = row.#get_method(#lookup_key).map_err(#map_err)?;
                    __parsql_raw
                        .map(|__parsql_v| {
                            #[allow(unreachable_code)]
                            <#inner_ty as ::std::convert::TryFrom<#try_from_ty>>::try_from(__parsql_v).map_err(#map_err)
                        })
                        .transpose()?
                }
            };
        }
        let field_ty = &field.ty;
        return quote! {
            #field_ident: {
                let __parsql_v: #try_from_ty = row.#get_method(#lookup_key).map_err(#map_err)?;
                #[allow(unreachable_code)]
                <#field_ty as ::std::convert::TryFrom<#try_from_ty>>::try_from(__parsql_v).map_err(#map_err)?
            }
        };
    }

    quote! {
        #field_ident: row.#get_method(#lookup_key).map_err(#map_err)?
    }
}

fn expand_from_row(
    input: &DeriveInput,
    target: DialectTarget,
) -> syn::Result<proc_macro2::TokenStream> {
    let struct_name = &input.ident;
    let _ = crate::ident::extract_named_fields(input)?;
    let (mode, skip_columns) = parse_from_row_opts(&input.attrs)?;
    let fields = collect_field_infos(input)?;

    let table_opt = get_single_lit_str_attr(&input.attrs, "table")?
        .or(get_single_lit_str_attr(&input.attrs, "schema_table")?);
    let schema_tracker = crate::schema_check::validate_from_row(
        table_opt.as_ref().map(|(s, sp)| (s.as_str(), *sp)),
        &fields,
        struct_name.span(),
    )?;

    let col_names: Vec<_> = fields.iter().map(|f| f.column.as_str()).collect();
    let quoted_cols: Vec<String> = fields
        .iter()
        .map(|f| quote_ident(&f.column))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| syn::Error::new(struct_name.span(), e))?;
    let columns_sql = quoted_cols.join(", ");

    let lookup_keys: Vec<proc_macro2::TokenStream> = match mode {
        RowLookupMode::ByName => col_names.iter().map(|name| quote!(#name)).collect(),
        RowLookupMode::ByIndex => (0..fields.len()).map(|idx| quote!(#idx)).collect(),
    };

    let core_path = crate::crate_path::resolve_core_path();
    let (orig_impl_generics, ty_generics, where_generics) = input.generics.split_for_impl();
    let cols_impl = if skip_columns {
        quote!()
    } else {
        quote! {
            impl #orig_impl_generics #struct_name #ty_generics #where_generics {
                /// Comma-separated quoted column list matching struct field order.
                pub const COLUMNS: &'static str = #columns_sql;
                /// Unquoted database column names in struct field order.
                pub const COLUMN_NAMES: &'static [&'static str] = &[#(#col_names),*];
            }

            impl #orig_impl_generics #core_path::traits::HasColumns for #struct_name #ty_generics #where_generics {
                const COLUMNS: &'static str = #columns_sql;
                const COLUMN_NAMES: &'static [&'static str] = &[#(#col_names),*];
            }
        }
    };

    match target {
        DialectTarget::Sqlite => {
            let row_path = crate::crate_path::resolve_row_path(true);
            let mut row_generics = input.generics.clone();
            row_generics.params.insert(0, syn::parse_quote!('__parsql_row));
            let (row_impl_generics, _, _) = row_generics.split_for_impl();
            let field_decodes: Vec<_> = fields
                .iter()
                .zip(lookup_keys.iter())
                .map(|(f, k)| generate_field_decode(f, k, true, &core_path))
                .collect();

            Ok(quote! {
                #schema_tracker
                #cols_impl
                impl #row_impl_generics #core_path::traits::FromRow<#row_path<'__parsql_row>> for #struct_name #ty_generics #where_generics {
                    type Error = #core_path::error::ParsqlError;

                    #[inline]
                    fn from_row(row: &#row_path<'__parsql_row>) -> #core_path::error::Result<Self> {
                        Ok(Self {
                            #(#field_decodes,)*
                        })
                    }
                }
            })
        }
        DialectTarget::Postgres => {
            let row_path = crate::crate_path::resolve_row_path(false);
            let field_decodes: Vec<_> = fields
                .iter()
                .zip(lookup_keys.iter())
                .map(|(f, k)| generate_field_decode(f, k, false, &core_path))
                .collect();

            Ok(quote! {
                #schema_tracker
                #cols_impl
                impl #orig_impl_generics #core_path::traits::FromRow<#row_path> for #struct_name #ty_generics #where_generics {
                    type Error = #core_path::error::ParsqlError;

                    #[inline]
                    fn from_row(row: &#row_path) -> #core_path::error::Result<Self> {
                        Ok(Self {
                            #(#field_decodes,)*
                        })
                    }
                }
            })
        }
    }
}
