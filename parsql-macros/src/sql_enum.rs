use proc_macro::TokenStream;
use quote::quote;
use syn::{parse_macro_input, Attribute, Data, DeriveInput, Fields, LitStr};

#[derive(Clone, Copy, PartialEq, Eq)]
#[allow(clippy::enum_variant_names)]
enum RenameRule {
    SnakeCase,
    LowerCase,
    UpperCase,
    ScreamingSnakeCase,
    KebabCase,
    PascalCase,
    CamelCase,
}

impl RenameRule {
    fn from_str(raw: &str, span: proc_macro2::Span) -> syn::Result<Self> {
        match raw {
            "snake_case" => Ok(Self::SnakeCase),
            "lowercase" => Ok(Self::LowerCase),
            "UPPERCASE" => Ok(Self::UpperCase),
            "SCREAMING_SNAKE_CASE" => Ok(Self::ScreamingSnakeCase),
            "kebab-case" => Ok(Self::KebabCase),
            "PascalCase" => Ok(Self::PascalCase),
            "camelCase" => Ok(Self::CamelCase),
            other => Err(syn::Error::new(
                span,
                format!(
                    "unsupported `#[sql_enum(rename_all = \"{other}\")]`: expected one of \
                     `snake_case`, `lowercase`, `UPPERCASE`, `SCREAMING_SNAKE_CASE`, `kebab-case`, `PascalCase`, `camelCase`"
                ),
            )),
        }
    }

    fn apply(self, ident: &str) -> String {
        match self {
            Self::PascalCase => ident.to_string(),
            Self::LowerCase => ident.to_ascii_lowercase(),
            Self::UpperCase => ident.to_ascii_uppercase(),
            Self::SnakeCase => split_words(ident).join("_"),
            Self::ScreamingSnakeCase => split_words(ident)
                .into_iter()
                .map(|w| w.to_ascii_uppercase())
                .collect::<Vec<_>>()
                .join("_"),
            Self::KebabCase => split_words(ident).join("-"),
            Self::CamelCase => {
                let words = split_words(ident);
                let mut out = String::new();
                for (idx, word) in words.into_iter().enumerate() {
                    if idx == 0 {
                        out.push_str(&word);
                    } else {
                        let mut chars = word.chars();
                        if let Some(first) = chars.next() {
                            out.push(first.to_ascii_uppercase());
                            out.extend(chars);
                        }
                    }
                }
                out
            }
        }
    }
}

fn split_words(ident: &str) -> Vec<String> {
    let chars: Vec<char> = ident.chars().collect();
    let mut words = Vec::new();
    let mut cur = String::new();

    for (idx, &ch) in chars.iter().enumerate() {
        if ch == '_' {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
            continue;
        }
        let is_boundary = if !cur.is_empty() && ch.is_ascii_uppercase() {
            let prev = chars[idx - 1];
            let next_lower = chars.get(idx + 1).is_some_and(char::is_ascii_lowercase);
            prev.is_ascii_lowercase() || prev.is_ascii_digit() || (prev.is_ascii_uppercase() && next_lower)
        } else {
            false
        };
        if is_boundary {
            words.push(std::mem::take(&mut cur));
        }
        cur.push(ch.to_ascii_lowercase());
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

fn parse_container_rename(attrs: &[Attribute]) -> syn::Result<RenameRule> {
    let mut rule: Option<RenameRule> = None;
    for attr in attrs {
        if !attr.path().is_ident("sql_enum") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("rename_all") {
                let lit: LitStr = meta.value()?.parse()?;
                if rule.is_some() {
                    return Err(meta.error("duplicate `rename_all` attribute"));
                }
                rule = Some(RenameRule::from_str(&lit.value(), lit.span())?);
                Ok(())
            } else {
                Err(meta.error("expected `rename_all = \"...\"`"))
            }
        })?;
    }
    Ok(rule.unwrap_or(RenameRule::SnakeCase))
}

fn parse_variant_rename(attrs: &[Attribute]) -> syn::Result<Option<String>> {
    let mut renamed: Option<String> = None;
    for attr in attrs {
        if !attr.path().is_ident("sql_enum") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("rename") {
                let lit: LitStr = meta.value()?.parse()?;
                if renamed.is_some() {
                    return Err(meta.error("duplicate `rename` attribute"));
                }
                renamed = Some(lit.value());
                Ok(())
            } else {
                Err(meta.error("expected `rename = \"...\"`"))
            }
        })?;
    }
    Ok(renamed)
}

pub(crate) fn derive_sql_enum_impl(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_sql_enum(&input) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

fn expand_sql_enum(input: &DeriveInput) -> syn::Result<proc_macro2::TokenStream> {
    if !input.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &input.generics,
            "`#[derive(SqlEnum)]` does not support generic parameters",
        ));
    }

    let enum_name = &input.ident;
    let Data::Enum(data_enum) = &input.data else {
        return Err(syn::Error::new_spanned(
            enum_name,
            "`#[derive(SqlEnum)]` can only be derived on enums",
        ));
    };

    if data_enum.variants.is_empty() {
        return Err(syn::Error::new_spanned(
            enum_name,
            "`#[derive(SqlEnum)]` requires at least one unit variant",
        ));
    }

    let rule = parse_container_rename(&input.attrs)?;
    let mut seen_values = std::collections::HashSet::new();
    let mut to_str_arms = Vec::with_capacity(data_enum.variants.len());
    let mut to_str_ref_arms = Vec::with_capacity(data_enum.variants.len());
    let mut from_str_arms = Vec::with_capacity(data_enum.variants.len());
    let mut expected_list = Vec::with_capacity(data_enum.variants.len());

    for variant in &data_enum.variants {
        if !matches!(variant.fields, Fields::Unit) {
            return Err(syn::Error::new_spanned(
                variant,
                "`#[derive(SqlEnum)]` only supports unit enum variants",
            ));
        }
        let v_ident = &variant.ident;
        let sql_val = if let Some(explicit) = parse_variant_rename(&variant.attrs)? {
            explicit
        } else {
            rule.apply(&v_ident.to_string())
        };
        if !seen_values.insert(sql_val.clone()) {
            return Err(syn::Error::new_spanned(
                variant,
                format!("duplicate SQL enum string value `{sql_val}`"),
            ));
        }
        to_str_arms.push(quote!(Self::#v_ident => #sql_val));
        to_str_ref_arms.push(quote!(Self::#v_ident => &#sql_val));
        from_str_arms.push(quote!(#sql_val => ::core::result::Result::Ok(Self::#v_ident)));
        expected_list.push(sql_val);
    }

    let core_path = crate::crate_path::resolve_core_path();
    let enum_display_name = enum_name.to_string();
    let expected_joined = expected_list.join(", ");

    Ok(quote! {
        impl #enum_name {
            /// Returns the stable SQL string representation of this variant.
            #[inline]
            #[must_use]
            pub const fn as_str(&self) -> &'static str {
                match self {
                    #(#to_str_arms,)*
                }
            }

            /// Returns a `'static` reference to the SQL string representation for zero-allocation
            /// `DynamicQuery` / `Filterable` parameter binding.
            #[inline]
            #[must_use]
            pub const fn as_str_ref(&self) -> &'static &'static str {
                match self {
                    #(#to_str_ref_arms,)*
                }
            }

            /// Parses a SQL string representation into [`Self`].
            pub fn parse_sql(value: &str) -> ::core::result::Result<Self, ::std::string::String> {
                match value {
                    #(#from_str_arms,)*
                    other => ::core::result::Result::Err(::std::format!(
                        "invalid {} '{}'; expected one of: {}",
                        #enum_display_name,
                        other,
                        #expected_joined
                    )),
                }
            }
        }

        impl ::core::fmt::Display for #enum_name {
            #[inline]
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl ::core::str::FromStr for #enum_name {
            type Err = ::std::string::String;

            #[inline]
            fn from_str(s: &str) -> ::core::result::Result<Self, Self::Err> {
                Self::parse_sql(s)
            }
        }

        impl ::core::convert::AsRef<str> for #enum_name {
            #[inline]
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }

        impl ::core::convert::TryFrom<&str> for #enum_name {
            type Error = ::std::string::String;

            #[inline]
            fn try_from(value: &str) -> ::core::result::Result<Self, Self::Error> {
                Self::parse_sql(value)
            }
        }

        impl ::core::convert::TryFrom<::std::string::String> for #enum_name {
            type Error = ::std::string::String;

            #[inline]
            fn try_from(value: ::std::string::String) -> ::core::result::Result<Self, Self::Error> {
                Self::parse_sql(&value)
            }
        }

        impl #core_path::traits::IntoOwnedParam for #enum_name {
            type Owned = ::std::string::String;

            #[inline]
            fn into_owned_param(self) -> Self::Owned {
                ::std::string::String::from(self.as_str())
            }
        }

        impl #core_path::traits::IntoOwnedParam for &#enum_name {
            type Owned = ::std::string::String;

            #[inline]
            fn into_owned_param(self) -> Self::Owned {
                ::std::string::String::from(self.as_str())
            }
        }
    })
}
