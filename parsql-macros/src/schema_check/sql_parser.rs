use proc_macro2::Span;
use syn::Type;

use super::snapshot::{
    find_column, find_table, is_sqlite_implicit_rowid, SnapshotColumn, SnapshotSchema,
    SnapshotTable,
};
use super::type_check::check_single_column_scalar_type;
use crate::ident::{extract_bare_table_name, validate_simple_ident};

fn skip_cast_or_named_param(bytes: &[u8], i: &mut usize) {
    let len = bytes.len();
    if *i + 1 < len && bytes[*i + 1] == b':' {
        *i += 2;
        while *i < len && bytes[*i].is_ascii_whitespace() {
            *i += 1;
        }
        while *i < len {
            if bytes[*i] == b'"' {
                *i += 1;
                while *i < len {
                    if bytes[*i] == b'"' {
                        *i += 1;
                        if *i < len && bytes[*i] == b'"' {
                            *i += 1;
                        } else {
                            break;
                        }
                    } else {
                        *i += 1;
                    }
                }
            } else if bytes[*i].is_ascii_alphanumeric()
                || matches!(bytes[*i], b'_' | b'.' | b'[' | b']')
            {
                *i += 1;
            } else {
                break;
            }
        }
    } else {
        *i += 1;
        while *i < len && (bytes[*i].is_ascii_alphanumeric() || bytes[*i] == b'_') {
            *i += 1;
        }
    }
}

pub(super) fn extract_clause_lhs_columns(clause: &str) -> Vec<String> {
    let mut cols = Vec::new();
    let bytes = clause.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        if bytes[i] == b'\'' {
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
                    i += 1;
                }
            }
            continue;
        }
        if bytes[i] == b':' {
            skip_cast_or_named_param(bytes, &mut i);
            continue;
        }
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' || bytes[i] == b'"' {
            let is_quoted = bytes[i] == b'"';
            if is_quoted {
                i += 1;
            }
            let start = i;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'.')
            {
                i += 1;
            }
            let token = &clause[start..i];
            if is_quoted && i < len && bytes[i] == b'"' {
                i += 1;
            }
            let mut j = i;
            while j < len && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let rest = &clause[j..];
            let rest_upper = rest.to_ascii_uppercase();
            let is_lhs = rest.starts_with('=')
                || rest.starts_with("!=")
                || rest.starts_with("<>")
                || rest.starts_with("<=")
                || rest.starts_with(">=")
                || rest.starts_with('<')
                || rest.starts_with('>')
                || rest_upper.starts_with("IN ")
                || rest_upper.starts_with("IN(")
                || rest_upper.starts_with("LIKE ")
                || rest_upper.starts_with("ILIKE ")
                || rest_upper.starts_with("IS NULL")
                || rest_upper.starts_with("IS NOT NULL");

            if is_lhs && !token.is_empty() {
                let clean = token.trim_matches('"');
                let bare = clean.split('.').next_back().unwrap_or(clean);
                if validate_simple_ident(bare).is_ok()
                    && !matches!(
                        bare.to_ascii_uppercase().as_str(),
                        "AND" | "OR" | "NOT" | "NULL" | "TRUE" | "FALSE" | "WHERE"
                    )
                {
                    cols.push(clean.to_string());
                }
            }
            continue;
        }
        i += 1;
    }
    cols
}

fn find_top_level_keyword(haystack_upper: &str, kw: &str) -> Option<usize> {
    let bytes = haystack_upper.as_bytes();
    let len = bytes.len();
    let kw_bytes = kw.as_bytes();
    let mut depth = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                if i + 1 < len && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if b == b'"' {
                if i + 1 < len && bytes[i + 1] == b'"' {
                    i += 2;
                    continue;
                }
                in_double = false;
            }
            i += 1;
            continue;
        }
        if depth == 0 && bytes[i..].starts_with(kw_bytes) {
            return Some(i);
        }
        match b {
            b'\'' => in_single = true,
            b'"' => in_double = true,
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    None
}

fn split_top_level_commas(s: &str) -> Vec<&str> {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut depth = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                if i + 1 < len && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if b == b'"' {
                if i + 1 < len && bytes[i + 1] == b'"' {
                    i += 2;
                    continue;
                }
                in_double = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' => in_single = true,
            b'"' => in_double = true,
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if start <= len && !s.is_empty() {
        out.push(&s[start..]);
    }
    out
}

fn is_subquery_open(after_open_paren: &str) -> bool {
    let trimmed = after_open_paren.trim_start();
    if trimmed.len() >= 6 && trimmed[..6].eq_ignore_ascii_case("SELECT") {
        let next = trimmed.as_bytes().get(6).copied();
        return next.is_none_or(|b| b.is_ascii_whitespace() || b == b'*' || b == b'(');
    }
    false
}

fn contains_subquery(sql: &str) -> bool {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                if i + 1 < len && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if b == b'"' {
                if i + 1 < len && bytes[i + 1] == b'"' {
                    i += 2;
                    continue;
                }
                in_double = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' => in_single = true,
            b'"' => in_double = true,
            b'(' if is_subquery_open(&sql[i + 1..]) => return true,
            _ => {
                let is_boundary =
                    i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
                if is_boundary
                    && i + 6 <= len
                    && sql[i..i + 6].eq_ignore_ascii_case("EXISTS")
                {
                    let rest = sql[i + 6..].trim_start();
                    if rest.starts_with('(') {
                        return true;
                    }
                }
            }
        }
        i += 1;
    }
    false
}

fn strip_subquery_parens(clause: &str) -> String {
    let bytes = clause.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                if i + 1 < len && bytes[i + 1] == b'\'' {
                    out.push_str("''");
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            let ch = clause[i..].chars().next().expect("valid utf-8");
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if in_double {
            if b == b'"' {
                if i + 1 < len && bytes[i + 1] == b'"' {
                    out.push_str("\"\"");
                    i += 2;
                    continue;
                }
                in_double = false;
            }
            let ch = clause[i..].chars().next().expect("valid utf-8");
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if b == b'\'' {
            in_single = true;
            out.push('\'');
            i += 1;
            continue;
        }
        if b == b'"' {
            in_double = true;
            out.push('"');
            i += 1;
            continue;
        }
        if b == b'(' && is_subquery_open(&clause[i + 1..]) {
            let mut depth = 1usize;
            let mut sub_single = false;
            let mut sub_double = false;
            i += 1;
            while i < len && depth > 0 {
                let sb = bytes[i];
                if sub_single {
                    if sb == b'\'' {
                        if i + 1 < len && bytes[i + 1] == b'\'' {
                            i += 2;
                            continue;
                        }
                        sub_single = false;
                    }
                } else if sub_double {
                    if sb == b'"' {
                        if i + 1 < len && bytes[i + 1] == b'"' {
                            i += 2;
                            continue;
                        }
                        sub_double = false;
                    }
                } else {
                    match sb {
                        b'\'' => sub_single = true,
                        b'"' => sub_double = true,
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                }
                i += 1;
            }
            out.push_str("()");
            continue;
        }
        let ch = clause[i..].chars().next().expect("valid utf-8");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn split_projection_alias(item: &str) -> (&str, Option<String>) {
    let bytes = item.as_bytes();
    let len = bytes.len();
    let mut depth = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut last_as: Option<usize> = None;
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                if i + 1 < len && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if b == b'"' {
                if i + 1 < len && bytes[i + 1] == b'"' {
                    i += 2;
                    continue;
                }
                in_double = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' => in_single = true,
            b'"' => in_double = true,
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            _ if depth == 0
                && i + 4 <= len
                && bytes[i].is_ascii_whitespace()
                && item[i + 1..i + 3].eq_ignore_ascii_case("AS")
                && bytes[i + 3].is_ascii_whitespace() =>
            {
                last_as = Some(i);
            }
            _ => {}
        }
        i += 1;
    }

    if let Some(pos) = last_as {
        let left = item[..pos].trim();
        let alias = item[pos + 3..].trim().trim_matches('"');
        if validate_simple_ident(alias).is_ok() {
            return (left, Some(alias.to_string()));
        }
    }
    (item.trim(), None)
}

fn strip_order_dir(part: &str) -> &str {
    let mut s = part.trim();
    loop {
        let upper = s.to_ascii_uppercase();
        if upper.ends_with(" NULLS FIRST") {
            s = s[..s.len() - " NULLS FIRST".len()].trim_end();
        } else if upper.ends_with(" NULLS LAST") {
            s = s[..s.len() - " NULLS LAST".len()].trim_end();
        } else if upper.ends_with(" ASC") {
            s = s[..s.len() - " ASC".len()].trim_end();
        } else if upper.ends_with(" DESC") {
            s = s[..s.len() - " DESC".len()].trim_end();
        } else {
            break;
        }
    }
    s
}

struct TableBinding<'a> {
    table: Option<&'a SnapshotTable>,
    qualifier: String,
    schema_qualifier: Option<String>,
    virtual_columns: Option<Vec<String>>,
}

struct ParsedFromClause<'a> {
    bindings: Vec<TableBinding<'a>>,
    on_clauses: Vec<&'a str>,
    using_clauses: Vec<&'a str>,
    has_opaque: bool,
}

enum FromTokenKind<'a> {
    Comma,
    Paren(&'a str),
    Word(&'a str),
    Other,
}

struct FromToken<'a> {
    kind: FromTokenKind<'a>,
    start: usize,
    end: usize,
}

fn clean_ident_segment(seg: &str) -> String {
    let trimmed = seg.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        trimmed[1..trimmed.len() - 1].replace("\"\"", "\"")
    } else {
        trimmed.to_string()
    }
}

fn split_qualified_ref(raw: &str) -> Option<Vec<String>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let bytes = trimmed.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut segs = Vec::with_capacity(3);

    while i < len {
        let seg = if bytes[i] == b'"' {
            i += 1;
            let start = i;
            while i < len {
                if bytes[i] == b'"' {
                    if i + 1 < len && bytes[i + 1] == b'"' {
                        i += 2;
                    } else {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            if i >= len || bytes[i] != b'"' {
                return None;
            }
            let s = trimmed[start..i].replace("\"\"", "\"");
            i += 1;
            s
        } else {
            let start = i;
            while i < len && bytes[i] != b'.' {
                i += 1;
            }
            trimmed[start..i].trim().to_string()
        };

        if validate_simple_ident(&seg).is_err() {
            return None;
        }
        segs.push(seg);
        if segs.len() > 3 {
            return None;
        }

        if i < len {
            if bytes[i] == b'.' {
                i += 1;
                if i >= len {
                    return None;
                }
            } else {
                return None;
            }
        }
    }

    Some(segs)
}

fn validate_wildcard_prefix(
    bindings: &[TableBinding<'_>],
    prefix: &str,
    full_expr: &str,
    span: Span,
) -> syn::Result<()> {
    let Some(segs) = split_qualified_ref(prefix) else {
        return Err(syn::Error::new(
            span,
            format!("schema-check: invalid table or alias qualifier in '{full_expr}'"),
        ));
    };
    match segs.as_slice() {
        [q] => {
            if bindings
                .iter()
                .any(|b| b.qualifier.eq_ignore_ascii_case(q))
            {
                Ok(())
            } else {
                Err(syn::Error::new(
                    span,
                    format!("schema-check: unknown table or alias '{q}' in '{full_expr}'"),
                ))
            }
        }
        [sch, tbl] => {
            let target = format!("{sch}.{tbl}");
            if bindings.iter().any(|b| {
                b.schema_qualifier
                    .as_deref()
                    .is_some_and(|sq| sq.eq_ignore_ascii_case(&target))
            }) {
                Ok(())
            } else {
                Err(syn::Error::new(
                    span,
                    format!("schema-check: unknown table or alias '{target}' in '{full_expr}'"),
                ))
            }
        }
        _ => Err(syn::Error::new(
            span,
            format!("schema-check: invalid qualifier in '{full_expr}'"),
        )),
    }
}

fn resolve_column_ref<'a>(
    schema: &SnapshotSchema,
    bindings: &[TableBinding<'a>],
    has_opaque: bool,
    col_ref: &str,
    span: Span,
) -> syn::Result<Option<(&'a SnapshotTable, &'a SnapshotColumn)>> {
    let Some(segs) = split_qualified_ref(col_ref) else {
        return Ok(None);
    };
    match segs.as_slice() {
        [col] => {
            if is_sqlite_implicit_rowid(&schema.dialect, col) {
                return Ok(None);
            }
            let mut matches: Vec<(&'a SnapshotTable, &'a SnapshotColumn)> = Vec::new();
            let mut virtual_matches = 0usize;
            for b in bindings {
                if let Some(tbl) = b.table
                    && let Some(c) = tbl.columns.iter().find(|c| c.name.eq_ignore_ascii_case(col))
                {
                    matches.push((tbl, c));
                } else if let Some(vcols) = &b.virtual_columns
                    && vcols.iter().any(|vc| vc.eq_ignore_ascii_case(col))
                {
                    virtual_matches += 1;
                }
            }
            let total_matches = matches.len() + virtual_matches;
            if matches.len() == 1 && virtual_matches == 0 {
                return Ok(Some(matches[0]));
            }
            if total_matches >= 1 || has_opaque || bindings.is_empty() {
                return Ok(None);
            }
            if bindings.len() == 1 {
                if let Some(tbl) = bindings[0].table {
                    return Err(syn::Error::new(
                        span,
                        format!(
                            "schema-check: column '{col_ref}' does not exist on table '{}'",
                            tbl.name
                        ),
                    ));
                }
                return Err(syn::Error::new(
                    span,
                    format!(
                        "schema-check: column '{col_ref}' does not exist on alias '{}'",
                        bindings[0].qualifier
                    ),
                ));
            }
            let table_names: Vec<&str> = bindings
                .iter()
                .map(|b| b.table.map_or(b.qualifier.as_str(), |t| t.name.as_str()))
                .collect();
            Err(syn::Error::new(
                span,
                format!(
                    "schema-check: column '{col_ref}' does not exist on any table in query ({})",
                    table_names.join(", ")
                ),
            ))
        }
        [qual, col] => {
            let matching: Vec<&TableBinding<'a>> = bindings
                .iter()
                .filter(|b| b.qualifier.eq_ignore_ascii_case(qual))
                .collect();
            if matching.is_empty() {
                return Err(syn::Error::new(
                    span,
                    format!("schema-check: unknown table or alias '{qual}' in '{col_ref}'"),
                ));
            }
            for b in &matching {
                if b.table.is_none() && b.virtual_columns.is_none() {
                    return Ok(None);
                }
            }
            if matching.iter().any(|b| b.table.is_some())
                && is_sqlite_implicit_rowid(&schema.dialect, col)
            {
                return Ok(None);
            }
            for b in &matching {
                if let Some(tbl) = b.table
                    && let Some(found) =
                        tbl.columns.iter().find(|c| c.name.eq_ignore_ascii_case(col))
                {
                    return Ok(Some((tbl, found)));
                }
                if let Some(vcols) = &b.virtual_columns
                    && vcols.iter().any(|vc| vc.eq_ignore_ascii_case(col))
                {
                    return Ok(None);
                }
            }
            if let Some(tbl) = matching[0].table {
                Err(syn::Error::new(
                    span,
                    format!(
                        "schema-check: column '{col_ref}' does not exist on table '{}'",
                        tbl.name
                    ),
                ))
            } else {
                Err(syn::Error::new(
                    span,
                    format!(
                        "schema-check: column '{col_ref}' does not exist on alias '{}'",
                        matching[0].qualifier
                    ),
                ))
            }
        }
        [sch, tbl_name, col] => {
            let target = format!("{sch}.{tbl_name}");
            let Some(binding) = bindings.iter().find(|b| {
                b.schema_qualifier
                    .as_deref()
                    .is_some_and(|sq| sq.eq_ignore_ascii_case(&target))
            }) else {
                return Err(syn::Error::new(
                    span,
                    format!("schema-check: unknown table or alias '{target}' in '{col_ref}'"),
                ));
            };
            let Some(tbl) = binding.table else {
                return Ok(None);
            };
            if is_sqlite_implicit_rowid(&schema.dialect, col) {
                return Ok(None);
            }
            let found = find_column(tbl, col, span)?;
            Ok(Some((tbl, found)))
        }
        _ => Ok(None),
    }
}

fn single_table_binding<'a>(
    table: &'a SnapshotTable,
    alias: Option<String>,
) -> TableBinding<'a> {
    if let Some(a) = alias {
        TableBinding {
            table: Some(table),
            qualifier: a,
            schema_qualifier: None,
            virtual_columns: None,
        }
    } else {
        let schema_qualifier = if table.schema.is_empty() {
            None
        } else {
            Some(format!("{}.{}", table.schema, table.name))
        };
        TableBinding {
            table: Some(table),
            qualifier: table.name.clone(),
            schema_qualifier,
            virtual_columns: None,
        }
    }
}

fn strip_select_modifiers(trimmed: &str) -> &str {
    let mut s = trimmed.trim_start();
    if s.len() >= 9 && s[..9].eq_ignore_ascii_case("DISTINCT ") {
        s = s[9..].trim_start();
        if s.len() >= 2
            && s[..2].eq_ignore_ascii_case("ON")
            && s.as_bytes()
                .get(2)
                .is_some_and(|b| b.is_ascii_whitespace() || *b == b'(')
        {
            let after_on = s[2..].trim_start();
            if let Some(after_open) = after_on.strip_prefix('(') {
                let bytes = after_open.as_bytes();
                let mut depth = 1usize;
                let mut in_single = false;
                let mut in_double = false;
                let mut i = 0usize;
                while i < bytes.len() && depth > 0 {
                    let b = bytes[i];
                    if in_single {
                        if b == b'\'' {
                            if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                                i += 2;
                                continue;
                            }
                            in_single = false;
                        }
                    } else if in_double {
                        if b == b'"' {
                            if i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                                i += 2;
                                continue;
                            }
                            in_double = false;
                        }
                    } else {
                        match b {
                            b'\'' => in_single = true,
                            b'"' => in_double = true,
                            b'(' => depth += 1,
                            b')' => depth -= 1,
                            _ => {}
                        }
                    }
                    i += 1;
                }
                s = after_open[i..].trim_start();
            }
        }
    } else if s.len() >= 4 && s[..4].eq_ignore_ascii_case("ALL ") {
        s = s[4..].trim_start();
    }
    s
}

fn is_sql_scalar_keyword(ident: &str) -> bool {
    matches!(
        ident.to_ascii_uppercase().as_str(),
        "NULL"
            | "TRUE"
            | "FALSE"
            | "CURRENT_TIMESTAMP"
            | "CURRENT_DATE"
            | "CURRENT_TIME"
            | "LOCALTIME"
            | "LOCALTIMESTAMP"
            | "USER"
            | "CURRENT_USER"
            | "SESSION_USER"
    )
}

fn validate_projection_list(
    schema: &SnapshotSchema,
    bindings: &[TableBinding<'_>],
    has_opaque: bool,
    projection_raw: &str,
    result_ty: Option<&Type>,
    allow_scalar_check: bool,
    span: Span,
) -> syn::Result<Vec<String>> {
    let stripped = strip_select_modifiers(projection_raw.trim());
    if stripped == "*" || stripped == "1" {
        return Ok(Vec::new());
    }
    let items = split_top_level_commas(stripped);
    let single = items.len() == 1;
    let tuple_elems = match result_ty {
        Some(Type::Tuple(tup)) if tup.elems.len() == items.len() => Some(&tup.elems),
        _ => None,
    };
    let mut aliases = Vec::new();
    for (idx, expr) in items.iter().enumerate() {
        let (left, alias) = split_projection_alias(expr);
        if let Some(a) = alias {
            aliases.push(a);
        }
        if left == "*" || left.contains('(') || left.contains(' ') {
            continue;
        }
        if let Some(prefix) = left.strip_suffix(".*") {
            validate_wildcard_prefix(bindings, prefix, left, span)?;
            continue;
        }
        let left_no_cast = left.split("::").next().unwrap_or(left).trim();
        if left_no_cast.is_empty()
            || left_no_cast.starts_with('\'')
            || left_no_cast.starts_with('$')
            || left_no_cast.starts_with('?')
            || left_no_cast.starts_with(':')
            || is_sql_scalar_keyword(left_no_cast)
        {
            continue;
        }
        if let Some((table, col)) =
            resolve_column_ref(schema, bindings, has_opaque, left_no_cast, span)?
            && allow_scalar_check
        {
            if let Some(elems) = tuple_elems {
                check_single_column_scalar_type(schema, table, col, Some(&elems[idx]), span)?;
            } else if single {
                check_single_column_scalar_type(schema, table, col, result_ty, span)?;
            }
        }
    }
    Ok(aliases)
}

fn validate_returning_clause(
    schema: &SnapshotSchema,
    bindings: &[TableBinding<'_>],
    has_opaque: bool,
    normalized: &str,
    upper: &str,
    result_ty: Option<&Type>,
    span: Span,
) -> syn::Result<()> {
    if let Some(ret_idx) = find_top_level_keyword(upper, " RETURNING ") {
        let tail = &normalized[ret_idx + " RETURNING ".len()..];
        let _ = validate_projection_list(
            schema,
            bindings,
            has_opaque,
            tail,
            result_ty,
            true,
            span,
        )?;
    }
    Ok(())
}

fn is_non_column_order_or_group_expr(expr: &str) -> bool {
    if expr.is_empty()
        || expr.contains('(')
        || expr.contains(')')
        || expr
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '+' | '-' | '*' | '/' | '=' | '<' | '>' | '|'))
        || expr.chars().all(|c| c.is_ascii_digit())
    {
        return true;
    }
    matches!(
        expr.to_ascii_uppercase().as_str(),
        "CASE"
            | "NULL"
            | "TRUE"
            | "FALSE"
            | "NOT"
            | "EXISTS"
            | "COALESCE"
            | "LOWER"
            | "UPPER"
            | "CAST"
            | "EXTRACT"
            | "CURRENT_TIMESTAMP"
            | "CURRENT_DATE"
    )
}

fn validate_group_and_order_columns(
    schema: &SnapshotSchema,
    bindings: &[TableBinding<'_>],
    has_opaque: bool,
    normalized: &str,
    upper: &str,
    aliases: &[String],
    span: Span,
) -> syn::Result<()> {
    if let Some(gb_idx) = find_top_level_keyword(upper, " GROUP BY ") {
        let tail = &normalized[gb_idx + " GROUP BY ".len()..];
        let up = tail.to_ascii_uppercase();
        let end = [
            " HAVING ",
            " ORDER BY ",
            " LIMIT ",
            " OFFSET ",
            " RETURNING ",
            " FOR UPDATE",
            " FOR NO KEY",
            " FOR SHARE",
            " FOR KEY",
            " WINDOW ",
            " FETCH ",
        ]
        .iter()
        .filter_map(|kw| find_top_level_keyword(&up, kw))
        .min()
        .unwrap_or(tail.len());
        for part in split_top_level_commas(&tail[..end]) {
            let expr = part.trim();
            if is_non_column_order_or_group_expr(expr) {
                continue;
            }
            let bare = clean_ident_segment(expr);
            if !expr.contains('.') && aliases.iter().any(|a| a.eq_ignore_ascii_case(&bare)) {
                continue;
            }
            let _ = resolve_column_ref(schema, bindings, has_opaque, expr, span)?;
        }
    }
    if let Some(ob_idx) = find_top_level_keyword(upper, " ORDER BY ") {
        let tail = &normalized[ob_idx + " ORDER BY ".len()..];
        let up = tail.to_ascii_uppercase();
        let end = [
            " LIMIT ",
            " OFFSET ",
            " RETURNING ",
            " FOR UPDATE",
            " FOR NO KEY",
            " FOR SHARE",
            " FOR KEY",
            " FETCH ",
        ]
        .iter()
        .filter_map(|kw| find_top_level_keyword(&up, kw))
        .min()
        .unwrap_or(tail.len());
        for part in split_top_level_commas(&tail[..end]) {
            let expr = strip_order_dir(part);
            if is_non_column_order_or_group_expr(expr) {
                continue;
            }
            let bare = clean_ident_segment(expr);
            if !expr.contains('.') && aliases.iter().any(|a| a.eq_ignore_ascii_case(&bare)) {
                continue;
            }
            let _ = resolve_column_ref(schema, bindings, has_opaque, expr, span)?;
        }
    }
    Ok(())
}

fn extract_clause_qualified_columns(clause: &str) -> Vec<String> {
    let mut cols = Vec::new();
    let bytes = clause.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        if bytes[i] == b'\'' {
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
                    i += 1;
                }
            }
            continue;
        }
        if bytes[i] == b':' {
            skip_cast_or_named_param(bytes, &mut i);
            continue;
        }
        let prev_ok = i == 0
            || !(bytes[i - 1].is_ascii_alphanumeric()
                || matches!(bytes[i - 1], b'_' | b'.' | b']' | b')' | b'$' | b'?'));
        if prev_ok && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' || bytes[i] == b'"') {
            let start = i;
            let mut seg_count = 0usize;
            let mut valid = true;
            loop {
                if i >= len {
                    valid = false;
                    break;
                }
                if bytes[i] == b'"' {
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
                            i += 1;
                        }
                    }
                    seg_count += 1;
                } else if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
                    i += 1;
                    while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                        i += 1;
                    }
                    seg_count += 1;
                } else {
                    valid = false;
                    break;
                }
                if i < len && bytes[i] == b'.' {
                    i += 1;
                    if seg_count >= 3 {
                        valid = false;
                        break;
                    }
                } else {
                    break;
                }
            }
            if valid && seg_count >= 2 {
                let token = &clause[start..i];
                let mut j = i;
                while j < len && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j >= len || bytes[j] != b'(' {
                    cols.push(token.to_string());
                }
            }
            continue;
        }
        i += 1;
    }
    cols
}

fn validate_clause_columns(
    schema: &SnapshotSchema,
    bindings: &[TableBinding<'_>],
    has_opaque: bool,
    clause: &str,
    check_qualified_rhs: bool,
    span: Span,
) -> syn::Result<()> {
    let cleaned = strip_subquery_parens(clause);
    for col in extract_clause_lhs_columns(&cleaned) {
        let _ = resolve_column_ref(schema, bindings, has_opaque, &col, span)?;
    }
    if check_qualified_rhs {
        for col in extract_clause_qualified_columns(&cleaned) {
            let _ = resolve_column_ref(schema, bindings, has_opaque, &col, span)?;
        }
    }
    Ok(())
}

fn tokenize_from_clause(from_clause: &str) -> Vec<FromToken<'_>> {
    let bytes = from_clause.as_bytes();
    let len = bytes.len();
    let mut tokens = Vec::new();
    let mut i = 0usize;

    while i < len {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if bytes[i] == b',' {
            tokens.push(FromToken {
                kind: FromTokenKind::Comma,
                start: i,
                end: i + 1,
            });
            i += 1;
            continue;
        }
        if bytes[i] == b'(' {
            let start = i;
            i += 1;
            let mut depth = 1usize;
            let mut in_single = false;
            let mut in_double = false;
            while i < len && depth > 0 {
                let b = bytes[i];
                if in_single {
                    if b == b'\'' {
                        if i + 1 < len && bytes[i + 1] == b'\'' {
                            i += 2;
                            continue;
                        }
                        in_single = false;
                    }
                } else if in_double {
                    if b == b'"' {
                        if i + 1 < len && bytes[i + 1] == b'"' {
                            i += 2;
                            continue;
                        }
                        in_double = false;
                    }
                } else {
                    match b {
                        b'\'' => in_single = true,
                        b'"' => in_double = true,
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                }
                i += 1;
            }
            tokens.push(FromToken {
                kind: FromTokenKind::Paren(&from_clause[start..i]),
                start,
                end: i,
            });
            continue;
        }
        if bytes[i] == b'\'' {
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
                    i += 1;
                }
            }
            tokens.push(FromToken {
                kind: FromTokenKind::Other,
                start,
                end: i,
            });
            continue;
        }
        if bytes[i] == b'"'
            || bytes[i].is_ascii_alphanumeric()
            || matches!(bytes[i], b'_' | b'$' | b'?')
        {
            let start = i;
            while i < len {
                if bytes[i] == b'"' {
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
                            i += 1;
                        }
                    }
                } else if bytes[i].is_ascii_alphanumeric()
                    || matches!(bytes[i], b'_' | b'.' | b'$' | b'?')
                {
                    i += 1;
                } else {
                    break;
                }
            }
            tokens.push(FromToken {
                kind: FromTokenKind::Word(&from_clause[start..i]),
                start,
                end: i,
            });
            continue;
        }
        let start = i;
        i += 1;
        tokens.push(FromToken {
            kind: FromTokenKind::Other,
            start,
            end: i,
        });
    }

    tokens
}

fn is_join_modifier(word: &str) -> bool {
    matches!(
        word.to_ascii_uppercase().as_str(),
        "INNER" | "LEFT" | "RIGHT" | "FULL" | "CROSS" | "NATURAL" | "OUTER"
    )
}

fn is_join_keyword(word: &str) -> bool {
    word.eq_ignore_ascii_case("JOIN") || word.eq_ignore_ascii_case("STRAIGHT_JOIN")
}

fn join_prefix_len(tokens: &[FromToken<'_>]) -> Option<usize> {
    let mut i = 0usize;
    while i < tokens.len() {
        match tokens[i].kind {
            FromTokenKind::Word(w) if is_join_keyword(w) => return Some(i + 1),
            FromTokenKind::Word(w) if is_join_modifier(w) => i += 1,
            _ => return None,
        }
    }
    None
}

fn is_from_clause_keyword(word: &str) -> bool {
    is_join_keyword(word)
        || is_join_modifier(word)
        || matches!(
            word.to_ascii_uppercase().as_str(),
            "ON" | "USING"
                | "WHERE"
                | "GROUP"
                | "HAVING"
                | "ORDER"
                | "LIMIT"
                | "OFFSET"
                | "RETURNING"
                | "UNION"
                | "INTERSECT"
                | "EXCEPT"
                | "FOR"
                | "WINDOW"
                | "FETCH"
                | "SET"
                | "VALUES"
                | "WITH"
                | "AS"
        )
}

fn parse_optional_alias(tokens: &[FromToken<'_>], pos: &mut usize) -> Option<String> {
    match tokens.get(*pos).map(|t| &t.kind) {
        Some(FromTokenKind::Word(w)) if w.eq_ignore_ascii_case("AS") => {
            if let Some(FromTokenKind::Word(alias_raw)) = tokens.get(*pos + 1).map(|t| &t.kind) {
                let clean = clean_ident_segment(alias_raw);
                *pos += 2;
                return Some(clean);
            }
            None
        }
        Some(FromTokenKind::Word(w)) if !is_from_clause_keyword(w) => {
            let clean = clean_ident_segment(w);
            *pos += 1;
            Some(clean)
        }
        _ => None,
    }
}

fn parse_optional_column_aliases(
    tokens: &[FromToken<'_>],
    pos: &mut usize,
) -> Option<Vec<String>> {
    let Some(FromTokenKind::Paren(inner)) = tokens.get(*pos).map(|t| &t.kind) else {
        return None;
    };
    let trimmed = inner
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))?
        .trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut cols = Vec::new();
    for raw in split_top_level_commas(trimmed) {
        let col = clean_ident_segment(raw);
        if validate_simple_ident(&col).is_err() {
            return None;
        }
        cols.push(col);
    }
    *pos += 1;
    Some(cols)
}

fn skip_optional_with_ordinality(tokens: &[FromToken<'_>], pos: &mut usize) {
    if matches!(
        tokens.get(*pos).map(|t| &t.kind),
        Some(FromTokenKind::Word(w)) if w.eq_ignore_ascii_case("WITH")
    ) && matches!(
        tokens.get(*pos + 1).map(|t| &t.kind),
        Some(FromTokenKind::Word(w)) if w.eq_ignore_ascii_case("ORDINALITY")
    ) {
        *pos += 2;
    }
}

fn push_virtual_binding(
    tokens: &[FromToken<'_>],
    pos: &mut usize,
    bindings: &mut Vec<TableBinding<'_>>,
    has_opaque: &mut bool,
) {
    skip_optional_with_ordinality(tokens, pos);
    if let Some(alias) = parse_optional_alias(tokens, pos) {
        let virtual_columns = parse_optional_column_aliases(tokens, pos);
        if virtual_columns.is_none() {
            *has_opaque = true;
        }
        bindings.push(TableBinding {
            table: None,
            qualifier: alias,
            schema_qualifier: None,
            virtual_columns,
        });
    } else {
        *has_opaque = true;
    }
}

fn parse_from_bindings<'a>(
    schema: &'a SnapshotSchema,
    from_clause: &'a str,
    span: Span,
) -> syn::Result<ParsedFromClause<'a>> {
    let tokens = tokenize_from_clause(from_clause);
    let mut pos = 0usize;
    let mut bindings = Vec::new();
    let mut on_clauses = Vec::new();
    let mut using_clauses = Vec::new();
    let mut has_opaque = false;

    while pos < tokens.len() {
        while matches!(
            tokens.get(pos).map(|t| &t.kind),
            Some(FromTokenKind::Word(w))
                if w.eq_ignore_ascii_case("ONLY") || w.eq_ignore_ascii_case("LATERAL")
        ) {
            pos += 1;
        }
        if pos >= tokens.len() {
            break;
        }

        match tokens[pos].kind {
            FromTokenKind::Paren(_) => {
                pos += 1;
                push_virtual_binding(&tokens, &mut pos, &mut bindings, &mut has_opaque);
            }
            FromTokenKind::Word(table_raw) => {
                pos += 1;
                if matches!(
                    tokens.get(pos).map(|t| &t.kind),
                    Some(FromTokenKind::Paren(_))
                ) {
                    pos += 1;
                    push_virtual_binding(&tokens, &mut pos, &mut bindings, &mut has_opaque);
                } else {
                    let table = find_table(schema, table_raw, span)?;
                    let alias = parse_optional_alias(&tokens, &mut pos);
                    if let Some(alias_name) = alias {
                        bindings.push(TableBinding {
                            table: Some(table),
                            qualifier: alias_name,
                            schema_qualifier: None,
                            virtual_columns: None,
                        });
                    } else if let Some((opt_sch, bare_tbl)) = extract_bare_table_name(table_raw) {
                        let schema_qualifier = opt_sch.map(|s| format!("{s}.{bare_tbl}"));
                        bindings.push(TableBinding {
                            table: Some(table),
                            qualifier: bare_tbl,
                            schema_qualifier,
                            virtual_columns: None,
                        });
                    } else {
                        bindings.push(TableBinding {
                            table: Some(table),
                            qualifier: table.name.clone(),
                            schema_qualifier: None,
                            virtual_columns: None,
                        });
                    }
                }
            }
            _ => {
                pos += 1;
                continue;
            }
        }

        if matches!(
            tokens.get(pos).map(|t| &t.kind),
            Some(FromTokenKind::Word(w)) if w.eq_ignore_ascii_case("ON")
        ) {
            pos += 1;
            let cond_start = tokens.get(pos).map(|t| t.start);
            while pos < tokens.len()
                && !matches!(tokens[pos].kind, FromTokenKind::Comma)
                && join_prefix_len(&tokens[pos..]).is_none()
            {
                pos += 1;
            }
            if let Some(cs) = cond_start
                && pos > 0
                && tokens[pos - 1].end >= cs
            {
                on_clauses.push(&from_clause[cs..tokens[pos - 1].end]);
            }
        } else if matches!(
            tokens.get(pos).map(|t| &t.kind),
            Some(FromTokenKind::Word(w)) if w.eq_ignore_ascii_case("USING")
        ) {
            pos += 1;
            if let Some(FromTokenKind::Paren(inner)) = tokens.get(pos).map(|t| &t.kind) {
                let trimmed = inner
                    .strip_prefix('(')
                    .and_then(|s| s.strip_suffix(')'))
                    .unwrap_or(inner);
                using_clauses.push(trimmed);
                pos += 1;
            }
        }

        if matches!(tokens.get(pos).map(|t| &t.kind), Some(FromTokenKind::Comma)) {
            pos += 1;
        } else if let Some(jlen) = join_prefix_len(&tokens[pos..]) {
            pos += jlen;
        } else {
            while pos < tokens.len()
                && !matches!(tokens[pos].kind, FromTokenKind::Comma)
                && join_prefix_len(&tokens[pos..]).is_none()
            {
                pos += 1;
            }
            if matches!(tokens.get(pos).map(|t| &t.kind), Some(FromTokenKind::Comma)) {
                pos += 1;
            } else if let Some(jlen) = join_prefix_len(&tokens[pos..]) {
                pos += jlen;
            }
        }
    }

    Ok(ParsedFromClause {
        bindings,
        on_clauses,
        using_clauses,
        has_opaque,
    })
}

fn extract_single_table_alias(after_table: &str, stop_keywords: &[&str]) -> Option<String> {
    let mut iter = after_table.split_whitespace();
    let first = iter.next()?;
    let candidate = if first.eq_ignore_ascii_case("AS") {
        iter.next()?
    } else {
        first
    };
    if candidate.starts_with('(') {
        return None;
    }
    let cleaned = clean_ident_segment(candidate);
    if stop_keywords
        .iter()
        .any(|kw| cleaned.eq_ignore_ascii_case(kw))
    {
        return None;
    }
    if validate_simple_ident(&cleaned).is_ok() {
        Some(cleaned)
    } else {
        None
    }
}

fn validate_from_join_clauses(
    schema: &SnapshotSchema,
    bindings: &[TableBinding<'_>],
    on_clauses: &[&str],
    using_clauses: &[&str],
    has_opaque: bool,
    span: Span,
) -> syn::Result<()> {
    for on_clause in on_clauses {
        validate_clause_columns(schema, bindings, has_opaque, on_clause, true, span)?;
    }
    for using_clause in using_clauses {
        for raw_col in split_top_level_commas(using_clause) {
            let col = clean_ident_segment(raw_col);
            if validate_simple_ident(&col).is_ok() {
                let _ = resolve_column_ref(schema, bindings, has_opaque, &col, span)?;
            }
        }
    }
    Ok(())
}

fn split_top_level_eq(item: &str) -> Option<(&str, &str)> {
    let bytes = item.as_bytes();
    let len = bytes.len();
    let mut depth = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                if i + 1 < len && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if b == b'"' {
                if i + 1 < len && bytes[i + 1] == b'"' {
                    i += 2;
                    continue;
                }
                in_double = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' => in_single = true,
            b'"' => in_double = true,
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b'=' if depth == 0 => {
                return Some((&item[..i], &item[i + 1..]));
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn validate_update_set_clause(
    schema: &SnapshotSchema,
    target_table: &SnapshotTable,
    bindings: &[TableBinding<'_>],
    has_opaque: bool,
    set_clause: &str,
    span: Span,
) -> syn::Result<()> {
    for raw_assign in split_top_level_commas(set_clause) {
        let assign = raw_assign.trim();
        if assign.is_empty() {
            continue;
        }
        if let Some((raw_lhs, rhs)) = split_top_level_eq(assign) {
            let lhs = raw_lhs.trim();
            if lhs.starts_with('(') && lhs.ends_with(')') {
                for raw_col in split_top_level_commas(&lhs[1..lhs.len() - 1]) {
                    let col = clean_ident_segment(raw_col);
                    if validate_simple_ident(&col).is_ok() {
                        let _ = find_column(target_table, &col, span)?;
                    }
                }
            } else if let Some(segs) = split_qualified_ref(lhs) {
                match segs.as_slice() {
                    [col] => {
                        let _ = find_column(target_table, col, span)?;
                    }
                    [qual, col] => {
                        if !bindings[0].qualifier.eq_ignore_ascii_case(qual) {
                            return Err(syn::Error::new(
                                span,
                                format!(
                                    "schema-check: unknown target table or alias '{qual}' in SET '{lhs}'"
                                ),
                            ));
                        }
                        let _ = find_column(target_table, col, span)?;
                    }
                    _ => {}
                }
            }
            validate_clause_columns(schema, bindings, has_opaque, rhs, true, span)?;
        }
    }
    Ok(())
}

pub(crate) fn check_inline_sql_against_snapshot(
    schema: &SnapshotSchema,
    sql: &str,
    result_ty: Option<&Type>,
    span: Span,
) -> syn::Result<()> {
    let normalized = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    let normalized = normalized.trim_end_matches(';').trim_end().to_string();
    let upper = normalized.to_ascii_uppercase();

    if upper.starts_with("WITH ")
        || find_top_level_keyword(&upper, " UNION ").is_some()
        || find_top_level_keyword(&upper, " INTERSECT ").is_some()
        || find_top_level_keyword(&upper, " EXCEPT ").is_some()
    {
        return Ok(());
    }

    if let Some(after_from_idx) = find_top_level_keyword(&upper, " FROM ") {
        if upper.starts_with("SELECT ") {
            let select_part = &normalized["SELECT ".len()..after_from_idx];
            let after_from = normalized[after_from_idx + " FROM ".len()..].trim_start();
            let from_clause = trim_sql_tail_with_where(after_from);
            if from_clause.trim().is_empty() {
                return Ok(());
            }
            let parsed_from = parse_from_bindings(schema, from_clause, span)?;
            if parsed_from.bindings.is_empty() && !parsed_from.has_opaque {
                return Ok(());
            }
            let allow_scalar = find_top_level_keyword(&upper, " GROUP BY ").is_none()
                && !contains_subquery(select_part);
            let aliases = validate_projection_list(
                schema,
                &parsed_from.bindings,
                parsed_from.has_opaque,
                select_part,
                result_ty,
                allow_scalar,
                span,
            )?;
            validate_from_join_clauses(
                schema,
                &parsed_from.bindings,
                &parsed_from.on_clauses,
                &parsed_from.using_clauses,
                parsed_from.has_opaque,
                span,
            )?;
            if let Some(where_idx) = find_top_level_keyword(&upper, " WHERE ") {
                let tail = &normalized[where_idx + " WHERE ".len()..];
                let clause = trim_sql_tail(tail);
                validate_clause_columns(
                    schema,
                    &parsed_from.bindings,
                    parsed_from.has_opaque,
                    clause,
                    true,
                    span,
                )?;
            }
            validate_group_and_order_columns(
                schema,
                &parsed_from.bindings,
                parsed_from.has_opaque,
                &normalized,
                &upper,
                &aliases,
                span,
            )?;
            return Ok(());
        }
        if upper.starts_with("DELETE FROM ") {
            let after_from = normalized["DELETE FROM ".len()..].trim_start();
            let Some(table_token) = after_from.split_whitespace().next() else {
                return Ok(());
            };
            let table = find_table(schema, table_token, span)?;
            let after_table = after_from[table_token.len()..].trim_start();
            let alias =
                extract_single_table_alias(after_table, &["USING", "WHERE", "RETURNING"]);
            let bindings = [single_table_binding(table, alias)];
            let has_using = find_top_level_keyword(&upper, " USING ").is_some();
            if !has_using && let Some(where_idx) = find_top_level_keyword(&upper, " WHERE ") {
                let tail = &normalized[where_idx + " WHERE ".len()..];
                let clause = trim_sql_tail(tail);
                validate_clause_columns(schema, &bindings, false, clause, true, span)?;
            }
            validate_returning_clause(
                schema,
                &bindings,
                false,
                &normalized,
                &upper,
                result_ty,
                span,
            )?;
            return Ok(());
        }
    }

    if upper.starts_with("INSERT INTO ") {
        let after_into = normalized["INSERT INTO ".len()..].trim_start();
        let table_end = after_into
            .find(|c: char| c.is_whitespace() || c == '(')
            .unwrap_or(after_into.len());
        let table_token = &after_into[..table_end];
        if table_token.is_empty() {
            return Ok(());
        }
        let table = find_table(schema, table_token, span)?;
        let mut rest = after_into[table_end..].trim_start();
        let mut alias = None;
        if rest.len() >= 3 && rest[..3].eq_ignore_ascii_case("AS ") {
            let after_as = rest[3..].trim_start();
            let end = after_as
                .find(|c: char| c.is_whitespace() || c == '(')
                .unwrap_or(after_as.len());
            let cand = clean_ident_segment(&after_as[..end]);
            if validate_simple_ident(&cand).is_ok() {
                alias = Some(cand);
            }
            rest = after_as[end..].trim_start();
        }
        let bindings = [single_table_binding(table, alias)];
        if let Some(after_open) = rest.strip_prefix('(')
            && let Some(close_idx) = after_open.find(')')
        {
            for raw_col in after_open[..close_idx].split(',') {
                let col = raw_col.trim().trim_matches('"');
                if validate_simple_ident(col).is_ok() {
                    let _ = find_column(table, col, span)?;
                }
            }
        }
        if let Some(oc_idx) = find_top_level_keyword(&upper, " ON CONFLICT") {
            let after_oc = normalized[oc_idx + " ON CONFLICT".len()..].trim_start();
            if let Some(after_open) = after_oc.strip_prefix('(')
                && let Some(close_idx) = after_open.find(')')
            {
                for raw_col in after_open[..close_idx].split(',') {
                    let col = raw_col.trim().trim_matches('"');
                    if validate_simple_ident(col).is_ok() {
                        let _ = find_column(table, col, span)?;
                    }
                }
            }
            let after_oc_upper = after_oc.to_ascii_uppercase();
            if let Some(du_idx) = find_top_level_keyword(&after_oc_upper, " DO UPDATE SET ") {
                let after_set = &after_oc[du_idx + " DO UPDATE SET ".len()..];
                let set_upper = after_set.to_ascii_uppercase();
                let end_idx = find_top_level_keyword(&set_upper, " WHERE ")
                    .or_else(|| find_top_level_keyword(&set_upper, " RETURNING "))
                    .unwrap_or(after_set.len());
                let cleaned_set = strip_subquery_parens(&after_set[..end_idx]);
                for col in extract_clause_lhs_columns(&cleaned_set) {
                    let _ = find_column(table, &col, span)?;
                }
            }
        }
        validate_returning_clause(
            schema,
            &bindings,
            false,
            &normalized,
            &upper,
            result_ty,
            span,
        )?;
        return Ok(());
    }

    if upper.starts_with("UPDATE ") {
        let after_update = normalized["UPDATE ".len()..].trim_start();
        let Some(table_token) = after_update.split_whitespace().next() else {
            return Ok(());
        };
        let table = find_table(schema, table_token, span)?;
        let after_table = after_update[table_token.len()..].trim_start();
        let alias =
            extract_single_table_alias(after_table, &["SET", "FROM", "WHERE", "RETURNING"]);
        let mut bindings = vec![single_table_binding(table, alias)];
        let mut has_opaque = false;

        if let Some(from_idx) = find_top_level_keyword(&upper, " FROM ") {
            let from_tail = normalized[from_idx + " FROM ".len()..].trim_start();
            let from_clause = trim_sql_tail_with_where(from_tail);
            if !from_clause.trim().is_empty() {
                let parsed_from = parse_from_bindings(schema, from_clause, span)?;
                has_opaque = parsed_from.has_opaque;
                bindings.extend(parsed_from.bindings);
                validate_from_join_clauses(
                    schema,
                    &bindings,
                    &parsed_from.on_clauses,
                    &parsed_from.using_clauses,
                    has_opaque,
                    span,
                )?;
            }
        }

        if let Some(set_idx) = find_top_level_keyword(&upper, " SET ") {
            let after_set = &normalized[set_idx + " SET ".len()..];
            let set_upper = after_set.to_ascii_uppercase();
            let end_idx = [
                find_top_level_keyword(&set_upper, " FROM "),
                find_top_level_keyword(&set_upper, " WHERE "),
                find_top_level_keyword(&set_upper, " RETURNING "),
            ]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(after_set.len());
            let set_clause = strip_subquery_parens(&after_set[..end_idx]);
            validate_update_set_clause(schema, table, &bindings, has_opaque, &set_clause, span)?;
        }

        if let Some(where_idx) = find_top_level_keyword(&upper, " WHERE ") {
            let tail = &normalized[where_idx + " WHERE ".len()..];
            let clause = trim_sql_tail(tail);
            validate_clause_columns(schema, &bindings, has_opaque, clause, true, span)?;
        }

        validate_returning_clause(
            schema,
            &bindings,
            has_opaque,
            &normalized,
            &upper,
            result_ty,
            span,
        )?;
    }

    Ok(())
}

fn trim_sql_tail_with_where(tail: &str) -> &str {
    let up = tail.to_ascii_uppercase();
    let cut = [
        " WHERE ",
        " GROUP BY ",
        " HAVING ",
        " ORDER BY ",
        " LIMIT ",
        " OFFSET ",
        " RETURNING ",
        " FOR UPDATE",
        " FOR NO KEY",
        " FOR SHARE",
        " FOR KEY",
        " WINDOW ",
        " FETCH ",
    ]
    .iter()
    .filter_map(|kw| find_top_level_keyword(&up, kw))
    .min()
    .unwrap_or(tail.len());
    &tail[..cut]
}

fn trim_sql_tail(tail: &str) -> &str {
    let up = tail.to_ascii_uppercase();
    let cut = [
        " GROUP BY ",
        " HAVING ",
        " ORDER BY ",
        " LIMIT ",
        " OFFSET ",
        " RETURNING ",
        " FOR UPDATE",
        " FOR NO KEY",
        " FOR SHARE",
        " FOR KEY",
        " WINDOW ",
        " FETCH ",
    ]
    .iter()
    .filter_map(|kw| find_top_level_keyword(&up, kw))
    .min()
    .unwrap_or(tail.len());
    &tail[..cut]
}
