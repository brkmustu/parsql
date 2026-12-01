use proc_macro2::Span;
use syn::Type;

use super::snapshot::{
    find_column, find_table, SnapshotColumn, SnapshotSchema, SnapshotTable,
};
use super::sql_parser::extract_clause_lhs_columns;
use super::{QueryableCheck, UpdateableCheck};
use crate::ident::{validate_simple_ident, FieldInfo};

fn extract_rust_base_ident(ty: &Type) -> Option<String> {
    let mut current = ty;
    loop {
        match current {
            Type::Group(g) => current = &g.elem,
            Type::Reference(r) => current = &r.elem,
            _ => break,
        }
    }
    match current {
        Type::Slice(s) => {
            if let Some(inner) = extract_rust_base_ident(&s.elem)
                && inner == "u8"
            {
                return Some("[u8]".to_string());
            }
            None
        }
        Type::Path(tp) => {
            if tp.qself.is_some() {
                return None;
            }
            let last = tp.path.segments.last()?;
            let ident_str = last.ident.to_string();
            if ident_str == "Option" || ident_str == "Vec" {
                if let syn::PathArguments::AngleBracketed(args) = &last.arguments {
                    for arg in &args.args {
                        if let syn::GenericArgument::Type(inner) = arg {
                            if ident_str == "Option" {
                                return extract_rust_base_ident(inner);
                            }
                            if ident_str == "Vec"
                                && extract_rust_base_ident(inner).as_deref() == Some("u8")
                            {
                                return Some("Vec<u8>".to_string());
                            }
                        }
                    }
                }
                return None;
            }
            Some(ident_str)
        }
        _ => None,
    }
}

fn normalized_sql_base(data_type: &str) -> String {
    let upper = data_type.trim().to_ascii_uppercase();
    let before_paren = upper.split('(').next().unwrap_or(&upper).trim();
    before_paren.to_string()
}

fn is_type_compatible(
    dialect: &str,
    sql_type: &str,
    field: &FieldInfo,
) -> Result<(), String> {
    let norm = normalized_sql_base(sql_type);
    if norm.is_empty() {
        // SQLite columns can have untyped affinity; skip type assertion.
        return Ok(());
    }

    if field.column_spec.is_json {
        let ok = matches!(
            norm.as_str(),
            "TEXT"
                | "JSON"
                | "JSONB"
                | "VARCHAR"
                | "CHARACTER VARYING"
                | "CHAR"
                | "CHARACTER"
                | "CLOB"
                | "BLOB"
                | "BYTEA"
        );
        return if ok {
            Ok(())
        } else {
            Err(format!(
                "#[column(json)] expects a TEXT/JSON/JSONB column, found '{sql_type}'"
            ))
        };
    }

    if field.column_spec.is_bool_int {
        let ok = norm.contains("INT")
            || norm.starts_with("SERIAL")
            || norm == "BIGSERIAL"
            || norm == "SMALLSERIAL"
            || norm.starts_with("BOOL");
        return if ok {
            Ok(())
        } else {
            Err(format!(
                "#[column(bool_int)] expects an integer/boolean column, found '{sql_type}'"
            ))
        };
    }

    if field.column_spec.is_sql_enum {
        let ok = norm == "TEXT"
            || norm.contains("CHAR")
            || norm == "CLOB"
            || norm == "CITEXT"
            || norm == "NAME"
            || norm == "USER-DEFINED"
            || norm == "ENUM";
        return if ok {
            Ok(())
        } else {
            Err(format!(
                "#[column(sql_enum)] expects a TEXT/VARCHAR/CHAR/CITEXT/ENUM column, found '{sql_type}'"
            ))
        };
    }

    let target_ty = field.column_spec.try_from.as_ref().unwrap_or(&field.ty);
    let Some(base) = extract_rust_base_ident(target_ty) else {
        return Ok(());
    };

    is_scalar_type_compatible(dialect, sql_type, &base)
}

fn is_scalar_type_compatible(
    dialect: &str,
    sql_type: &str,
    base: &str,
) -> Result<(), String> {
    let norm = normalized_sql_base(sql_type);
    if norm.is_empty() {
        return Ok(());
    }

    let ok = match base {
        "bool" => norm.starts_with("BOOL") || (dialect == "sqlite" && norm.contains("INT")),
        "i8" | "i16" | "i32" | "i64" | "isize" | "u8" | "u16" | "u32" | "u64" | "usize" => {
            norm.contains("INT")
                || norm.contains("SERIAL")
                || norm == "OID"
                || norm == "NUMERIC"
                || norm == "DECIMAL"
                || norm == "NUMBER"
        }
        "f32" | "f64" => {
            norm == "REAL"
                || norm.starts_with("FLOAT")
                || norm.contains("DOUBLE")
                || norm == "NUMERIC"
                || norm == "DECIMAL"
        }
        "String" | "str" => {
            norm == "TEXT"
                || norm.contains("CHAR")
                || norm == "CLOB"
                || norm == "CITEXT"
                || norm == "NAME"
                || norm == "UUID"
                || norm.starts_with("JSON")
                || norm.starts_with("TIMESTAMP")
                || norm == "DATE"
                || norm.starts_with("TIME")
                || norm == "INET"
        }
        "Vec<u8>" | "[u8]" => norm == "BYTEA" || norm == "BLOB" || norm.contains("BINARY"),
        _ => true,
    };

    if ok {
        Ok(())
    } else {
        Err(format!(
            "Rust type `{base}` may be incompatible with SQL column type '{sql_type}'"
        ))
    }
}

fn extract_rust_scalar_info(ty: &Type) -> Option<(bool, String)> {
    let mut current = ty;
    while let Type::Group(g) = current {
        current = &g.elem;
    }
    let is_option = if let Type::Path(tp) = current {
        tp.qself.is_none()
            && tp
                .path
                .segments
                .last()
                .is_some_and(|seg| seg.ident == "Option")
    } else {
        false
    };
    let base = extract_rust_base_ident(ty)?;
    match base.as_str() {
        "bool"
        | "i8"
        | "i16"
        | "i32"
        | "i64"
        | "isize"
        | "u8"
        | "u16"
        | "u32"
        | "u64"
        | "usize"
        | "f32"
        | "f64"
        | "String"
        | "str"
        | "Vec<u8>"
        | "[u8]" => Some((is_option, base)),
        _ => None,
    }
}

pub(super) fn check_single_column_scalar_type(
    schema: &SnapshotSchema,
    table: &SnapshotTable,
    col: &SnapshotColumn,
    result_ty: Option<&Type>,
    span: Span,
) -> syn::Result<()> {
    let Some(ty) = result_ty else {
        return Ok(());
    };
    let Some((is_opt, base)) = extract_rust_scalar_info(ty) else {
        return Ok(());
    };
    if col.nullable && !is_opt {
        return Err(syn::Error::new(
            span,
            format!(
                "schema-check: column '{}.{}' is nullable in schema, expected `Option<{base}>`",
                table.name, col.name
            ),
        ));
    }
    if let Err(msg) = is_scalar_type_compatible(&schema.dialect, &col.data_type, &base) {
        return Err(syn::Error::new(
            span,
            format!("schema-check on '{}.{}': {msg}", table.name, col.name),
        ));
    }
    Ok(())
}

pub(crate) fn check_insertable_against(
    schema: &SnapshotSchema,
    table_raw: &str,
    fields: &[FieldInfo],
    on_conflict_targets: &[String],
    on_conflict_update_cols: &[String],
    returning_cols: &[String],
    span: Span,
) -> syn::Result<()> {
    let table = find_table(schema, table_raw, span)?;
    for field in fields {
        let col = find_column(table, &field.column, field.ident.span())?;
        if let Err(msg) = is_type_compatible(&schema.dialect, &col.data_type, field) {
            return Err(syn::Error::new_spanned(
                &field.ident,
                format!("schema-check on '{}.{}': {msg}", table.name, col.name),
            ));
        }
    }
    for col_name in on_conflict_targets
        .iter()
        .chain(on_conflict_update_cols.iter())
        .chain(returning_cols.iter())
    {
        let _ = find_column(table, col_name, span)?;
    }
    Ok(())
}

pub(crate) fn check_updateable_against(
    schema: &SnapshotSchema,
    spec: &UpdateableCheck<'_>,
) -> syn::Result<()> {
    let table = find_table(schema, spec.table_raw, spec.span)?;
    for col_name in spec.update_cols {
        let col = find_column(table, col_name, spec.span)?;
        if let Some(field) = spec
            .fields
            .iter()
            .find(|f| f.column.eq_ignore_ascii_case(col_name))
            && let Err(msg) = is_type_compatible(&schema.dialect, &col.data_type, field)
        {
            return Err(syn::Error::new_spanned(
                &field.ident,
                format!("schema-check on '{}.{}': {msg}", table.name, col.name),
            ));
        }
    }
    for col_name in spec.update_expr_cols {
        let _ = find_column(table, col_name, spec.span)?;
    }
    if let Some(w) = spec.where_clause {
        for col_name in extract_clause_lhs_columns(w) {
            let _ = find_column(table, &col_name, spec.span)?;
        }
    }
    for field in spec.fields.iter().filter(|f| f.is_version) {
        let col = find_column(table, &field.column, field.ident.span())?;
        let norm = normalized_sql_base(&col.data_type);
        if !norm.is_empty()
            && !norm.contains("INT")
            && !norm.contains("SERIAL")
            && norm != "NUMERIC"
            && norm != "DECIMAL"
        {
            return Err(syn::Error::new_spanned(
                &field.ident,
                format!(
                    "schema-check: `#[version]` column '{}.{}' expects an integer SQL type, found '{}'",
                    table.name, col.name, col.data_type
                ),
            ));
        }
    }
    for col_name in spec.returning_cols {
        let _ = find_column(table, col_name, spec.span)?;
    }
    for (col_name, col_span) in spec.scoped_cols {
        let _ = find_column(table, col_name, *col_span)?;
    }
    Ok(())
}

pub(crate) fn check_deletable_against(
    schema: &SnapshotSchema,
    table_raw: &str,
    where_clause: Option<&str>,
    returning_cols: &[String],
    scoped_cols: &[(String, Span)],
    span: Span,
) -> syn::Result<()> {
    let table = find_table(schema, table_raw, span)?;
    if let Some(w) = where_clause {
        for col_name in extract_clause_lhs_columns(w) {
            let _ = find_column(table, &col_name, span)?;
        }
    }
    for col_name in returning_cols {
        let _ = find_column(table, col_name, span)?;
    }
    for (col_name, col_span) in scoped_cols {
        let _ = find_column(table, col_name, *col_span)?;
    }
    Ok(())
}

pub(crate) fn check_queryable_against(
    schema: &SnapshotSchema,
    spec: &QueryableCheck<'_>,
) -> syn::Result<()> {
    let table = find_table(schema, spec.table_raw, spec.span)?;
    if spec.has_joins {
        return Ok(());
    }
    if spec.has_custom_select
        && spec.select_clause.trim() != "*"
        && spec.select_clause.trim() != ":cols"
    {
        for part in spec.select_clause.split(',') {
            let trimmed = part.trim();
            let bare = trimmed
                .split('.')
                .next_back()
                .unwrap_or(trimmed)
                .trim_matches('"');
            if validate_simple_ident(bare).is_ok() {
                let _ = find_column(table, bare, spec.span)?;
            }
        }
    }
    if let Some(w) = spec.where_clause {
        for col_name in extract_clause_lhs_columns(w) {
            let _ = find_column(table, &col_name, spec.span)?;
        }
    }
    for (col_name, col_span) in spec.scoped_cols {
        let _ = find_column(table, col_name, *col_span)?;
    }
    Ok(())
}

pub(crate) fn check_filterable_against(
    schema: &SnapshotSchema,
    table_raw: &str,
    has_joins: bool,
    filter_cols: &[(String, Span)],
    order_by_allowed: &[String],
    scoped_cols: &[(String, Span)],
    span: Span,
) -> syn::Result<()> {
    let table = find_table(schema, table_raw, span)?;
    if has_joins {
        return Ok(());
    }
    for (col_name, col_span) in filter_cols {
        let _ = find_column(table, col_name, *col_span)?;
    }
    for col_name in order_by_allowed {
        let _ = find_column(table, col_name, span)?;
    }
    for (col_name, col_span) in scoped_cols {
        let _ = find_column(table, col_name, *col_span)?;
    }
    Ok(())
}

pub(crate) fn check_from_row_against(
    schema: &SnapshotSchema,
    table_raw: &str,
    fields: &[FieldInfo],
    span: Span,
) -> syn::Result<()> {
    let table = find_table(schema, table_raw, span)?;
    for field in fields {
        let col = find_column(table, &field.column, field.ident.span())?;
        if col.nullable && !field.is_option {
            return Err(syn::Error::new_spanned(
                &field.ident,
                format!(
                    "schema-check: column '{}.{}' is nullable in schema, expected `Option<...>`",
                    table.name, col.name
                ),
            ));
        }
        if let Err(msg) = is_type_compatible(&schema.dialect, &col.data_type, field) {
            return Err(syn::Error::new_spanned(
                &field.ident,
                format!("schema-check on '{}.{}': {msg}", table.name, col.name),
            ));
        }
    }
    Ok(())
}
