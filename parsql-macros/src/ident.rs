use proc_macro2::Span;
use quote::{format_ident, quote};
use syn::{
    punctuated::Punctuated, Attribute, Data, DeriveInput, Field, Fields, GenericArgument,
    GenericParam, Generics, Ident, Lifetime, LifetimeParam, LitStr, Meta, Path, PathArguments,
    Token, Type,
};

/// Validates a single SQL identifier (`[a-zA-Z_][a-zA-Z0-9_]*`).
pub(crate) fn validate_simple_ident(ident: &str) -> Result<(), String> {
    if ident.is_empty() {
        return Err("SQL identifier cannot be empty".to_string());
    }
    let mut chars = ident.chars();
    let Some(first) = chars.next() else {
        return Err("SQL identifier cannot be empty".to_string());
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return Err(format!(
            "invalid SQL identifier '{ident}': must start with an ASCII letter or '_'"
        ));
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!(
            "invalid SQL identifier '{ident}': only ASCII alphanumeric characters and '_' are allowed"
        ));
    }
    Ok(())
}

/// Validates and wraps a simple SQL identifier in double quotes.
pub(crate) fn quote_ident(ident: &str) -> Result<String, String> {
    validate_simple_ident(ident)?;
    Ok(format!("\"{ident}\""))
}

/// Validates and quotes a `col` or `qualifier.col` SQL identifier.
pub(crate) fn quote_qualified_ident(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("SQL identifier cannot be empty".to_string());
    }
    let parts: Vec<&str> = trimmed.split('.').collect();
    match parts.as_slice() {
        [col] => quote_ident(col),
        [prefix, col] => Ok(format!("{}.{}", quote_ident(prefix)?, quote_ident(col)?)),
        _ => Err(format!(
            "invalid SQL identifier '{trimmed}': expected 'col' or 'qualifier.col'"
        )),
    }
}

/// Validates and quotes a table reference:
/// - `table` -> `"table"`
/// - `schema.table` -> `"schema"."table"`
/// - `table alias` or `table AS alias` -> `"table" AS "alias"`
/// - `schema.table alias` or `schema.table AS alias` -> `"schema"."table" AS "alias"`
pub(crate) fn quote_table_ref(raw: &str) -> Result<String, String> {
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    let (table_part, alias_part) = match tokens.as_slice() {
        [table] => (*table, None),
        [table, alias] => (*table, Some(*alias)),
        [table, kw, alias] if kw.eq_ignore_ascii_case("AS") => (*table, Some(*alias)),
        _ => {
            return Err(format!(
                "invalid #[table(\"...\")] reference '{raw}': expected 'table', 'schema.table', or 'table [AS] alias'"
            ));
        }
    };

    let quoted_table = quote_qualified_ident(table_part)?;
    if let Some(alias) = alias_part {
        let quoted_alias = quote_ident(alias)?;
        Ok(format!("{quoted_table} AS {quoted_alias}"))
    } else {
        Ok(quoted_table)
    }
}

/// Extracts `(optional_schema, table_name)` from a `#[table("...")]` reference,
/// stripping any trailing alias (`table alias` / `table AS alias`).
pub(crate) fn extract_bare_table_name(raw: &str) -> Option<(Option<String>, String)> {
    let first = raw.split_whitespace().next()?.trim();
    if first.is_empty() {
        return None;
    }
    let cleaned = first.replace('"', "");
    let mut parts = cleaned.split('.');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(tbl), None, None) if !tbl.is_empty() => Some((None, tbl.to_string())),
        (Some(sch), Some(tbl), None) if !sch.is_empty() && !tbl.is_empty() => {
            Some((Some(sch.to_string()), tbl.to_string()))
        }
        _ => None,
    }
}

#[derive(Clone, Default)]
pub(crate) struct ColumnSpec {
    pub(crate) name: Option<String>,
    pub(crate) is_json: bool,
    pub(crate) is_bool_int: bool,
    pub(crate) is_sql_enum: bool,
    pub(crate) is_coalesce: bool,
    pub(crate) try_from: Option<Type>,
    pub(crate) parse_fn: Option<Path>,
    pub(crate) into_fn: Option<Path>,
}

#[derive(Clone)]
pub(crate) struct FieldInfo {
    pub(crate) ident: syn::Ident,
    pub(crate) name: String,
    pub(crate) column: String,
    pub(crate) column_spec: ColumnSpec,
    pub(crate) is_version: bool,
    pub(crate) is_scope: bool,
    pub(crate) ty: Type,
    pub(crate) is_option: bool,
    pub(crate) inner_option_ty: Option<Type>,
    pub(crate) attrs: Vec<Attribute>,
}

/// Extracts named fields from a struct `DeriveInput`, returning a clean `syn::Error` otherwise.
pub(crate) fn extract_named_fields(
    input: &DeriveInput,
) -> syn::Result<&Punctuated<Field, Token![,]>> {
    match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(fields) => Ok(&fields.named),
            _ => Err(syn::Error::new_spanned(
                &input.ident,
                "parsql derive macros only support structs with named fields",
            )),
        },
        _ => Err(syn::Error::new_spanned(
            &input.ident,
            "parsql derive macros can only be derived for structs",
        )),
    }
}

/// Collects metadata for all named fields (or empty list for unit structs).
pub(crate) fn collect_field_infos(input: &DeriveInput) -> syn::Result<Vec<FieldInfo>> {
    let fields = match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(fields) => &fields.named,
            Fields::Unit => return Ok(Vec::new()),
            Fields::Unnamed(_) => {
                return Err(syn::Error::new_spanned(
                    &input.ident,
                    "parsql derive macros do not support tuple structs",
                ));
            }
        },
        _ => {
            return Err(syn::Error::new_spanned(
                &input.ident,
                "parsql derive macros can only be derived for structs",
            ));
        }
    };
    let mut out = Vec::with_capacity(fields.len());
    for field in fields {
        let ident = field
            .ident
            .clone()
            .ok_or_else(|| syn::Error::new_spanned(field, "expected named field"))?;
        let raw = ident.to_string();
        let name = raw.strip_prefix("r#").unwrap_or(&raw).to_string();
        let mut column_spec = parse_column_spec(field)?;
        let column = if let Some(ref custom_name) = column_spec.name {
            custom_name.clone()
        } else {
            validate_simple_ident(&name).map_err(|e| syn::Error::new_spanned(field, e))?;
            name.clone()
        };
        let inner_option_ty = extract_option_inner(&field.ty).cloned();
        let is_option = inner_option_ty.is_some();
        let is_version = has_version_attr(field)?;
        let is_scope = has_scope_attr(field)?;
        if has_coalesce_attr(field)? {
            column_spec.is_coalesce = true;
        }
        if is_version && column_spec.is_coalesce {
            return Err(syn::Error::new_spanned(
                field,
                "`#[coalesce]` cannot be combined with `#[version]`",
            ));
        }
        if column_spec.is_coalesce && !is_option {
            return Err(syn::Error::new_spanned(
                field,
                "`#[coalesce]` / `#[column(coalesce)]` requires an `Option<T>` field",
            ));
        }
        out.push(FieldInfo {
            ident,
            name,
            column,
            column_spec,
            is_version,
            is_scope,
            ty: field.ty.clone(),
            is_option,
            inner_option_ty,
            attrs: field.attrs.clone(),
        });
    }
    Ok(out)
}

pub(crate) fn has_struct_flag_attr(attrs: &[Attribute], attr_name: &str) -> syn::Result<bool> {
    let mut found = false;
    for attr in attrs {
        if attr.path().is_ident(attr_name) {
            if !matches!(attr.meta, Meta::Path(_)) {
                return Err(syn::Error::new_spanned(
                    attr,
                    format!("`#[{attr_name}]` does not take arguments"),
                ));
            }
            if found {
                return Err(syn::Error::new_spanned(
                    attr,
                    format!("duplicate `#[{attr_name}]` attribute"),
                ));
            }
            found = true;
        }
    }
    Ok(found)
}

fn has_flag_attr(field: &Field, attr_name: &str) -> syn::Result<bool> {
    has_struct_flag_attr(&field.attrs, attr_name)
}

/// Parses `#[select_columns]` (`Some(None)`) or `#[select_columns("alias")]` (`Some(Some(alias))`).
pub(crate) fn parse_select_columns_attr(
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
                Meta::Path(_) => {
                    found = Some(None);
                }
                Meta::List(_) => {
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

fn has_version_attr(field: &Field) -> syn::Result<bool> {
    has_flag_attr(field, "version")
}

fn has_coalesce_attr(field: &Field) -> syn::Result<bool> {
    has_flag_attr(field, "coalesce")
}

fn has_scope_attr(field: &Field) -> syn::Result<bool> {
    has_flag_attr(field, "scope")
}

/// Parses repeatable struct-level `#[scope("col1", "col2")]` attributes into `(column, Span)` pairs.
pub(crate) fn parse_struct_scope_attrs(attrs: &[Attribute]) -> syn::Result<Vec<(String, Span)>> {
    let mut scoped = Vec::new();
    for attr in attrs {
        if !attr.path().is_ident("scope") {
            continue;
        }
        if !matches!(attr.meta, Meta::List(_)) {
            return Err(syn::Error::new_spanned(
                attr,
                "expected `#[scope(\"col1\", ...)]` on struct",
            ));
        }
        let parser = Punctuated::<LitStr, Token![,]>::parse_terminated;
        let lits = attr.parse_args_with(parser)?;
        if lits.is_empty() {
            return Err(syn::Error::new_spanned(
                attr,
                "`#[scope(...)]` requires at least one column name",
            ));
        }
        for lit in lits {
            let col = lit.value().trim().to_string();
            quote_qualified_ident(&col).map_err(|e| syn::Error::new(lit.span(), e))?;
            scoped.push((col, lit.span()));
        }
    }
    Ok(scoped)
}

/// Collects all scoped SQL column names from struct-level `#[scope("...")]` and field-level `#[scope]`.
pub(crate) fn collect_scoped_columns(
    attrs: &[Attribute],
    fields: &[FieldInfo],
) -> syn::Result<Vec<(String, Span)>> {
    let mut cols = parse_struct_scope_attrs(attrs)?;
    for field in fields {
        if field.is_scope {
            quote_qualified_ident(&field.column)
                .map_err(|e| syn::Error::new(field.ident.span(), e))?;
            cols.push((field.column.clone(), field.ident.span()));
        }
    }
    Ok(cols)
}

pub(crate) fn parse_allow_unscoped_attr(attrs: &[Attribute]) -> syn::Result<bool> {
    has_struct_flag_attr(attrs, "allow_unscoped")
}

/// Checks whether a parsed SQL identifier list references a required scoped column.
pub(crate) fn clause_refs_match_column(refs: &[String], col: &str) -> bool {
    if col.contains('.') {
        refs.iter().any(|r| r.eq_ignore_ascii_case(col))
    } else {
        refs.iter().any(|r| {
            r.eq_ignore_ascii_case(col)
                || r.split('.')
                    .next_back()
                    .is_some_and(|bare| bare.eq_ignore_ascii_case(col))
        })
    }
}

/// Verifies that every scoped column in `scoped_cols` is referenced as a SQL column identifier
/// in the tokenized/stripped `WHERE` clause (ignoring comments, string literals, and `:param` placeholders).
pub(crate) fn validate_where_references_scoped_columns(
    scoped_cols: &[(String, Span)],
    tokenized_where_pg: Option<&str>,
) -> syn::Result<()> {
    validate_where_references_scoped_columns_in(
        scoped_cols,
        tokenized_where_pg,
        "#[where_clause(...)]",
    )
}

pub(crate) fn validate_where_references_scoped_columns_in(
    scoped_cols: &[(String, Span)],
    tokenized_where_pg: Option<&str>,
    context_label: &str,
) -> syn::Result<()> {
    if scoped_cols.is_empty() {
        return Ok(());
    }
    let Some(clause) = tokenized_where_pg else {
        let (col, span) = &scoped_cols[0];
        return Err(syn::Error::new(
            *span,
            format!("Scoped column '{col}' must be referenced in {context_label}"),
        ));
    };
    let refs = crate::tokenizer::extract_clause_identifiers(clause);
    for (col, span) in scoped_cols {
        if !clause_refs_match_column(&refs, col) {
            return Err(syn::Error::new(
                *span,
                format!("Scoped column '{col}' must be referenced in {context_label}"),
            ));
        }
    }
    Ok(())
}

/// Parses `#[column("db_col")]` or structured
/// `#[column(name = "db_col", json, bool_int, sql_enum, try_from = "String", parse = "Fn", into = "Fn")]`.
pub(crate) fn parse_column_spec(field: &Field) -> syn::Result<ColumnSpec> {
    let mut spec = ColumnSpec::default();
    let mut seen_attr = false;

    for attr in &field.attrs {
        if !attr.path().is_ident("column") {
            continue;
        }
        if seen_attr {
            return Err(syn::Error::new_spanned(
                attr,
                "duplicate `#[column(...)]` attribute",
            ));
        }
        seen_attr = true;

        if let Meta::List(list) = &attr.meta
            && let Ok(lit) = syn::parse2::<LitStr>(list.tokens.clone())
        {
            let trimmed = lit.value().trim().to_string();
            validate_simple_ident(&trimmed).map_err(|e| syn::Error::new(lit.span(), e))?;
            spec.name = Some(trimmed);
            continue;
        }

        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("name") {
                let lit: LitStr = meta.value()?.parse()?;
                let trimmed = lit.value().trim().to_string();
                validate_simple_ident(&trimmed).map_err(|e| syn::Error::new(lit.span(), e))?;
                spec.name = Some(trimmed);
                Ok(())
            } else if meta.path.is_ident("json") {
                spec.is_json = true;
                Ok(())
            } else if meta.path.is_ident("bool_int") {
                spec.is_bool_int = true;
                Ok(())
            } else if meta.path.is_ident("sql_enum") {
                spec.is_sql_enum = true;
                Ok(())
            } else if meta.path.is_ident("coalesce") {
                spec.is_coalesce = true;
                Ok(())
            } else if meta.path.is_ident("try_from") {
                let lit: LitStr = meta.value()?.parse()?;
                let ty: Type = syn::parse_str(&lit.value())
                    .map_err(|e| syn::Error::new(lit.span(), format!("invalid try_from type: {e}")))?;
                spec.try_from = Some(ty);
                Ok(())
            } else if meta.path.is_ident("parse") {
                let lit: LitStr = meta.value()?.parse()?;
                let path: Path = syn::parse_str(&lit.value())
                    .map_err(|e| syn::Error::new(lit.span(), format!("invalid parse path: {e}")))?;
                spec.parse_fn = Some(path);
                Ok(())
            } else if meta.path.is_ident("into") {
                let lit: LitStr = meta.value()?.parse()?;
                let path: Path = syn::parse_str(&lit.value())
                    .map_err(|e| syn::Error::new(lit.span(), format!("invalid into path: {e}")))?;
                spec.into_fn = Some(path);
                Ok(())
            } else {
                Err(meta.error(
                    "expected `name = \"...\"`, `json`, `bool_int`, `sql_enum`, `coalesce`, `try_from = \"...\"`, `parse = \"...\"`, or `into = \"...\"`",
                ))
            }
        })?;
    }

    if spec.is_json
        && (spec.is_bool_int
            || spec.is_sql_enum
            || spec.try_from.is_some()
            || spec.parse_fn.is_some()
            || spec.into_fn.is_some())
    {
        return Err(syn::Error::new_spanned(
            field,
            "`#[column(json)]` cannot be combined with `bool_int`, `sql_enum`, `try_from`, `parse`, or `into`",
        ));
    }

    if spec.is_bool_int
        && (spec.is_sql_enum
            || spec.try_from.is_some()
            || spec.parse_fn.is_some()
            || spec.into_fn.is_some())
    {
        return Err(syn::Error::new_spanned(
            field,
            "`#[column(bool_int)]` cannot be combined with `sql_enum`, `try_from`, `parse`, or `into`",
        ));
    }

    if spec.is_sql_enum
        && (spec.try_from.is_some() || spec.parse_fn.is_some() || spec.into_fn.is_some())
    {
        return Err(syn::Error::new_spanned(
            field,
            "`#[column(sql_enum)]` cannot be combined with `try_from`, `parse`, or `into`",
        ));
    }

    if spec.parse_fn.is_some() && spec.try_from.is_none() {
        spec.try_from = Some(syn::parse_quote!(String));
    }

    Ok(spec)
}

/// Extracts `T` if `ty` has outer path segment `Option<T>`.
pub(crate) fn extract_option_inner(ty: &Type) -> Option<&Type> {
    let mut current = ty;
    while let Type::Group(group) = current {
        current = &group.elem;
    }
    if let Type::Path(type_path) = current {
        if type_path.qself.is_some() {
            return None;
        }
        if let Some(last) = type_path.path.segments.last()
            && last.ident == "Option"
            && let PathArguments::AngleBracketed(args) = &last.arguments
        {
            for arg in &args.args {
                if let GenericArgument::Type(inner) = arg {
                    return Some(inner);
                }
            }
        }
    }
    None
}

/// Parses an optional `#[attr_name("...")]` string literal attribute.
pub(crate) fn get_single_lit_str_attr(
    attrs: &[Attribute],
    name: &str,
) -> syn::Result<Option<(String, Span)>> {
    let mut found: Option<(String, Span)> = None;
    for attr in attrs {
        if attr.path().is_ident(name) {
            if found.is_some() {
                return Err(syn::Error::new_spanned(
                    attr,
                    format!("duplicate `#[{name}(\"...\")]` attribute"),
                ));
            }
            let lit: LitStr = attr.parse_args()?;
            found = Some((lit.value(), lit.span()));
        }
    }
    Ok(found)
}

/// Parses a required `#[attr_name("...")]` string literal attribute.
pub(crate) fn get_required_lit_str_attr(
    attrs: &[Attribute],
    name: &str,
    struct_span: Span,
) -> syn::Result<(String, Span)> {
    get_single_lit_str_attr(attrs, name)?.ok_or_else(|| {
        syn::Error::new(
            struct_span,
            format!("missing required `#[{name}(\"...\")]` attribute"),
        )
    })
}

/// Parses all repeatable `#[attr_name("...")]` string literal attributes.
pub(crate) fn get_multi_lit_str_attrs(
    attrs: &[Attribute],
    name: &str,
) -> syn::Result<Vec<(String, Span)>> {
    let mut values = Vec::new();
    for attr in attrs {
        if attr.path().is_ident(name) {
            let lit: LitStr = attr.parse_args()?;
            values.push((lit.value(), lit.span()));
        }
    }
    Ok(values)
}

/// Parses an optional `#[attr_name(N)]` unsigned integer attribute.
pub(crate) fn get_optional_u64_attr(attrs: &[Attribute], name: &str) -> syn::Result<Option<u64>> {
    let mut found: Option<u64> = None;
    for attr in attrs {
        if attr.path().is_ident(name) {
            if found.is_some() {
                return Err(syn::Error::new_spanned(
                    attr,
                    format!("duplicate `#[{name}(...)]` attribute"),
                ));
            }
            let lit: syn::LitInt = attr.parse_args()?;
            found = Some(lit.base10_parse::<u64>()?);
        }
    }
    Ok(found)
}

/// Parses a comma-separated list of simple SQL column identifiers.
pub(crate) fn parse_ident_list(raw: &str, span: Span) -> syn::Result<Vec<String>> {
    let mut cols = Vec::new();
    for part in raw.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        validate_simple_ident(trimmed).map_err(|e| syn::Error::new(span, e))?;
        cols.push(trimmed.to_string());
    }
    if cols.is_empty() {
        return Err(syn::Error::new(span, "expected at least one column name"));
    }
    Ok(cols)
}

/// Parses an optional `#[result(Ty)]` attribute, rejecting duplicates.
pub(crate) fn get_optional_result_type_attr(
    attrs: &[Attribute],
) -> syn::Result<Option<(Type, Span)>> {
    let mut found: Option<(Type, Span)> = None;
    for attr in attrs {
        if attr.path().is_ident("result") {
            if found.is_some() {
                return Err(syn::Error::new_spanned(
                    attr,
                    "duplicate `#[result(...)]` attribute",
                ));
            }
            let ty: Type = attr.parse_args()?;
            let span = attr
                .path()
                .segments
                .first()
                .map_or_else(Span::call_site, |s| s.ident.span());
            found = Some((ty, span));
        }
    }
    Ok(found)
}

pub(crate) struct ReturningSpec {
    pub(crate) cols: Vec<String>,
    pub(crate) sql: String,
    pub(crate) result_ty: Option<Type>,
}

/// Parses optional `#[returning("col1, col2")]` and `#[result(Ty)]` attributes.
/// Returns a `syn::Error` if `#[result(...)]` is specified without `#[returning("...")]`.
pub(crate) fn parse_returning_and_result(
    attrs: &[Attribute],
) -> syn::Result<Option<ReturningSpec>> {
    let returning = get_single_lit_str_attr(attrs, "returning")?;
    let result = get_optional_result_type_attr(attrs)?;

    match (returning, result) {
        (None, None) => Ok(None),
        (None, Some((_, res_span))) => Err(syn::Error::new(
            res_span,
            "`#[result(...)]` requires `#[returning(\"...\")]`",
        )),
        (Some((ret_raw, ret_span)), res_opt) => {
            let cols = parse_ident_list(&ret_raw, ret_span)?;
            let quoted = cols
                .iter()
                .map(|c| quote_ident(c))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| syn::Error::new(ret_span, e))?
                .join(", ");
            Ok(Some(ReturningSpec {
                cols,
                sql: format!("RETURNING {quoted}"),
                result_ty: res_opt.map(|(ty, _)| ty),
            }))
        }
    }
}

/// Emits `SqlQuery<Postgres>` and `SqlQuery<Sqlite>` implementations when `result_ty` is `Some`.
pub(crate) fn generate_returning_sql_query_impls(
    struct_name: &Ident,
    generics: &Generics,
    result_ty: Option<&Type>,
    pg_sql: &str,
    sq_sql: &str,
    core_path: &syn::Path,
) -> proc_macro2::TokenStream {
    let Some(result_ty) = result_ty else {
        return proc_macro2::TokenStream::new();
    };
    let (impl_generics, ty_generics, where_generics) = generics.split_for_impl();
    quote! {
        impl #impl_generics #core_path::traits::SqlQuery<#core_path::dialect::Postgres> for #struct_name #ty_generics #where_generics {
            type Result = #result_ty;
            const SQL: &'static str = #pg_sql;
        }

        impl #impl_generics #core_path::traits::SqlQuery<#core_path::dialect::Sqlite> for #struct_name #ty_generics #where_generics {
            type Result = #result_ty;
            const SQL: &'static str = #sq_sql;
        }
    }
}

/// Resolves `#[update("col1, col2")]` column names to struct [`FieldInfo`] entries.
pub(crate) fn resolve_update_fields(
    attrs: &[Attribute],
    fields: &[FieldInfo],
    struct_name: &Ident,
    default_span: Span,
) -> syn::Result<(Vec<FieldInfo>, Span)> {
    let mut update_fields = Vec::new();
    let mut update_span_ref = default_span;

    if let Some((update_raw, update_span)) = get_single_lit_str_attr(attrs, "update")? {
        update_span_ref = update_span;
        for raw_col in update_raw.split(',') {
            let trimmed = raw_col.trim();
            if trimmed.is_empty() {
                continue;
            }
            validate_simple_ident(trimmed).map_err(|e| syn::Error::new(update_span, e))?;
            let matched = fields
                .iter()
                .find(|f| f.name == trimmed || f.column == trimmed)
                .ok_or_else(|| {
                    syn::Error::new(
                        update_span,
                        format!("update column '{trimmed}' has no matching field on `{struct_name}`"),
                    )
                })?;
            if matched.is_version {
                return Err(syn::Error::new(
                    update_span,
                    format!(
                        "`#[version]` column '{}' is managed automatically and must not appear in `#[update(\"...\")]`",
                        matched.column
                    ),
                ));
            }
            update_fields.push(matched.clone());
        }
    }

    Ok((update_fields, update_span_ref))
}

/// Extends `generics` with a `'__parsql_p` parameter lifetime constrained by all existing
/// lifetime and type parameters so borrowed `&'a str` fields work with zero-copy `CrudOps<'p>`.
pub(crate) fn generics_with_param_lifetime(generics: &Generics) -> (Generics, Lifetime) {
    let param_lt = Lifetime::new("'__parsql_p", Span::call_site());
    let mut out = generics.clone();
    out.params
        .push(GenericParam::Lifetime(LifetimeParam::new(param_lt.clone())));
    let where_clause = out.make_where_clause();
    for param in &generics.params {
        match param {
            GenericParam::Lifetime(lt_def) => {
                let lt = &lt_def.lifetime;
                where_clause
                    .predicates
                    .push(syn::parse_quote!(#lt: #param_lt));
            }
            GenericParam::Type(ty_param) => {
                let ident = &ty_param.ident;
                where_clause
                    .predicates
                    .push(syn::parse_quote!(#ident: #param_lt));
            }
            GenericParam::Const(_) => {}
        }
    }
    (out, param_lt)
}

fn build_owned_param_expr(
    field: &FieldInfo,
    param_ty: &proc_macro2::TokenStream,
    core_path: &syn::Path,
) -> Option<proc_macro2::TokenStream> {
    let ident = &field.ident;
    if field.column_spec.is_json {
        if field.is_option {
            Some(quote!({
                let __parsql_json = self.#ident
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()
                    .map_err(|e| #core_path::error::ParsqlError::Serialization(e.to_string()))?;
                Box::new(#core_path::traits::BoxedParam::new(__parsql_json, |v| v as &(#param_ty)))
                    as Box<dyn #core_path::traits::ParamHolder<#param_ty> + Send + Sync + '__parsql_p>
            }))
        } else {
            Some(quote!({
                let __parsql_json = serde_json::to_string(&self.#ident)
                    .map_err(|e| #core_path::error::ParsqlError::Serialization(e.to_string()))?;
                Box::new(#core_path::traits::BoxedParam::new(__parsql_json, |v| v as &(#param_ty)))
                    as Box<dyn #core_path::traits::ParamHolder<#param_ty> + Send + Sync + '__parsql_p>
            }))
        }
    } else if field.column_spec.is_bool_int {
        if field.is_option {
            Some(quote!({
                let __parsql_val: Option<i64> = self.#ident.map(|b| if b { 1i64 } else { 0i64 });
                Box::new(#core_path::traits::BoxedParam::new(__parsql_val, |v| v as &(#param_ty)))
                    as Box<dyn #core_path::traits::ParamHolder<#param_ty> + Send + Sync + '__parsql_p>
            }))
        } else {
            Some(quote!({
                let __parsql_val: i64 = if self.#ident { 1i64 } else { 0i64 };
                Box::new(#core_path::traits::BoxedParam::new(__parsql_val, |v| v as &(#param_ty)))
                    as Box<dyn #core_path::traits::ParamHolder<#param_ty> + Send + Sync + '__parsql_p>
            }))
        }
    } else if field.column_spec.is_sql_enum {
        if field.is_option {
            Some(quote!({
                let __parsql_val: Option<String> = self.#ident
                    .as_ref()
                    .map(|__parsql_e| ::core::convert::AsRef::<str>::as_ref(__parsql_e).to_owned());
                Box::new(#core_path::traits::BoxedParam::new(__parsql_val, |v| v as &(#param_ty)))
                    as Box<dyn #core_path::traits::ParamHolder<#param_ty> + Send + Sync + '__parsql_p>
            }))
        } else {
            Some(quote!({
                let __parsql_val: String =
                    ::core::convert::AsRef::<str>::as_ref(&self.#ident).to_owned();
                Box::new(#core_path::traits::BoxedParam::new(__parsql_val, |v| v as &(#param_ty)))
                    as Box<dyn #core_path::traits::ParamHolder<#param_ty> + Send + Sync + '__parsql_p>
            }))
        }
    } else if let Some(ref into_fn) = field.column_spec.into_fn {
        if field.is_option {
            Some(quote!({
                let __parsql_val = self.#ident.as_ref().map(#into_fn);
                Box::new(#core_path::traits::BoxedParam::new(__parsql_val, |v| v as &(#param_ty)))
                    as Box<dyn #core_path::traits::ParamHolder<#param_ty> + Send + Sync + '__parsql_p>
            }))
        } else {
            Some(quote!({
                let __parsql_val = #into_fn(&self.#ident);
                Box::new(#core_path::traits::BoxedParam::new(__parsql_val, |v| v as &(#param_ty)))
                    as Box<dyn #core_path::traits::ParamHolder<#param_ty> + Send + Sync + '__parsql_p>
            }))
        }
    } else {
        None
    }
}

/// Generates a zero-allocation `SqlParams` or `UpdateParams` implementation supporting `<'a>`
/// borrowed lifetimes, `Params<'_, Param>` stack optimization, and `#[column(json / into)]`.
pub(crate) fn generate_params_trait_impl(
    struct_name: &Ident,
    generics: &Generics,
    trait_ident: proc_macro2::TokenStream,
    is_sqlite: bool,
    ordered_fields: &[FieldInfo],
) -> proc_macro2::TokenStream {
    let core_path = crate::crate_path::resolve_core_path();
    let to_sql_path = crate::crate_path::resolve_to_sql_path(is_sqlite);
    let (ext_generics, param_lt) = generics_with_param_lifetime(generics);
    let param_ty = if is_sqlite {
        quote!(dyn #to_sql_path + #param_lt)
    } else {
        quote!(dyn #to_sql_path + Sync + #param_lt)
    };

    let has_transforms = ordered_fields.iter().any(|f| {
        f.column_spec.is_json
            || f.column_spec.is_bool_int
            || f.column_spec.is_sql_enum
            || f.column_spec.into_fn.is_some()
    });

    let (params_body, write_body) = if !has_transforms {
        let idents: Vec<&Ident> = ordered_fields.iter().map(|f| &f.ident).collect();
        let len = idents.len();
        let params_body = match len {
            0 => quote!(Ok(#core_path::traits::Params::Empty)),
            1..=16 => {
                let variant = format_ident!("N{len}");
                quote!(Ok(#core_path::traits::Params::#variant([#(&self.#idents as &(#param_ty)),*])))
            }
            _ => {
                quote!(Ok(#core_path::traits::Params::Heap(vec![#(&self.#idents as &(#param_ty)),*])))
            }
        };
        let write_body = if idents.is_empty() {
            quote!(let _ = out; Ok(()))
        } else {
            quote!(#(out.push_ref(&self.#idents as &(#param_ty));)* Ok(()))
        };
        (params_body, write_body)
    } else {
        let mut param_vals = Vec::with_capacity(ordered_fields.len());
        let mut batch_pushes = Vec::with_capacity(ordered_fields.len());
        for field in ordered_fields {
            let ident = &field.ident;
            if let Some(owned_expr) = build_owned_param_expr(field, &param_ty, &core_path) {
                param_vals.push(quote!(#core_path::traits::ParamVal::Owned(#owned_expr)));
                batch_pushes.push(quote!(out.push_owned(#owned_expr);));
            } else {
                param_vals.push(quote!(#core_path::traits::ParamVal::Ref(&self.#ident as &(#param_ty))));
                batch_pushes.push(quote!(out.push_ref(&self.#ident as &(#param_ty));));
            }
        }
        (
            quote!(Ok(#core_path::traits::Params::Owned(vec![#(#param_vals),*]))),
            quote!(#(#batch_pushes)* Ok(())),
        )
    };

    let (_, ty_generics, _) = generics.split_for_impl();
    let (impl_generics, _, where_generics) = ext_generics.split_for_impl();

    quote! {
        impl #impl_generics #core_path::traits::#trait_ident<#param_ty> for #struct_name #ty_generics #where_generics {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_quote_table_ref() {
        assert_eq!(quote_table_ref("users").unwrap(), "\"users\"");
        assert_eq!(
            quote_table_ref("public.users").unwrap(),
            "\"public\".\"users\""
        );
        assert_eq!(quote_table_ref("users u").unwrap(), "\"users\" AS \"u\"");
        assert_eq!(
            quote_table_ref("public.users AS u").unwrap(),
            "\"public\".\"users\" AS \"u\""
        );
        assert!(quote_table_ref("users; DROP TABLE users").is_err());
        assert!(quote_table_ref("").is_err());
        assert!(quote_table_ref("a.b.c").is_err());
    }

    #[test]
    fn test_validate_simple_ident() {
        assert!(validate_simple_ident("id").is_ok());
        assert!(validate_simple_ident("_col_1").is_ok());
        assert!(validate_simple_ident("1col").is_err());
        assert!(validate_simple_ident("col-name").is_err());
    }
}
