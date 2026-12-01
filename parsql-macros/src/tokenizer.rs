use std::fmt::Write as _;

use proc_macro2::Span;

/// Tracks 1-based positional parameter indices for named `:param` placeholders.
///
/// Repeated occurrences of the same `:param` name reuse the same positional index.
pub(crate) struct ParamRegistry {
    params: Vec<String>,
    start_index: usize,
}

impl ParamRegistry {
    pub(crate) fn new(start_index: usize) -> Self {
        Self {
            params: Vec::new(),
            start_index,
        }
    }

    pub(crate) fn index_for(&mut self, name: &str) -> usize {
        if let Some(pos) = self.params.iter().position(|existing| existing == name) {
            self.start_index + pos
        } else {
            self.params.push(name.to_string());
            self.start_index + self.params.len() - 1
        }
    }

    pub(crate) fn params(&self) -> &[String] {
        &self.params
    }
}

pub(crate) struct TokenizedClause {
    pub(crate) postgres: String,
    pub(crate) sqlite: String,
}

/// Parses a PostgreSQL dollar-quote opening delimiter (`$$` or `$tag$`) starting at `start`.
pub(crate) fn parse_dollar_quote_tag(sql: &str, start: usize) -> Option<&str> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    if bytes.get(start) != Some(&b'$') {
        return None;
    }
    if start + 1 < len && bytes[start + 1] == b'$' {
        return Some(&sql[start..start + 2]);
    }
    if start + 1 < len && is_ident_start(bytes[start + 1]) {
        let mut j = start + 2;
        while j < len && is_ident_continue(bytes[j]) {
            j += 1;
        }
        if j < len && bytes[j] == b'$' {
            return Some(&sql[start..=j]);
        }
    }
    None
}

/// Tokenizes a SQL clause containing named `:param` placeholders into dialect-specific
/// positional placeholders (`$N` for PostgreSQL, `?N` for SQLite).
///
/// Single-quoted strings, dollar-quoted strings (`$$...$$`, `$tag$...$tag$`),
/// double-quoted identifiers, `--` / `/* ... */` comments, and `::` PostgreSQL type casts
/// are preserved verbatim. Bare legacy `$` or `?` placeholders produce a compile-time error
/// guiding the user to `:field_name`, while PostgreSQL JSONB `?` operators (`? 'key'`, `?|`,
/// `?&`) are allowed.
pub(crate) fn tokenize_clause(
    clause: &str,
    allowed_fields: &[String],
    registry: &mut ParamRegistry,
    span: Span,
) -> syn::Result<TokenizedClause> {
    let mut pg = String::with_capacity(clause.len() + 8);
    let mut sq = String::with_capacity(clause.len() + 8);

    let bytes = clause.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        let ch = clause[i..].chars().next().expect("valid utf-8 boundary");
        let ch_len = ch.len_utf8();

        match ch {
            // Single-quoted SQL string literal (handles '' escapes)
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
                        let c = clause[i..].chars().next().expect("valid utf-8");
                        i += c.len_utf8();
                    }
                }
                let slice = &clause[start..i];
                pg.push_str(slice);
                sq.push_str(slice);
            }
            // Double-quoted SQL identifier (handles "" escapes)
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
                        let c = clause[i..].chars().next().expect("valid utf-8");
                        i += c.len_utf8();
                    }
                }
                let slice = &clause[start..i];
                pg.push_str(slice);
                sq.push_str(slice);
            }
            // Line comment: -- ... \n
            '-' if i + 1 < len && bytes[i + 1] == b'-' => {
                let start = i;
                i += 2;
                while i < len && bytes[i] != b'\n' {
                    let c = clause[i..].chars().next().expect("valid utf-8");
                    i += c.len_utf8();
                }
                let slice = &clause[start..i];
                pg.push_str(slice);
                sq.push_str(slice);
            }
            // Block comment: /* ... */
            '/' if i + 1 < len && bytes[i + 1] == b'*' => {
                let start = i;
                i += 2;
                while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    let c = clause[i..].chars().next().expect("valid utf-8");
                    i += c.len_utf8();
                }
                if i + 1 < len {
                    i += 2;
                } else {
                    i = len;
                }
                let slice = &clause[start..i];
                pg.push_str(slice);
                sq.push_str(slice);
            }
            // PostgreSQL type cast operator ::
            ':' if i + 1 < len && bytes[i + 1] == b':' => {
                pg.push_str("::");
                sq.push_str("::");
                i += 2;
            }
            // Named parameter :ident
            ':' => {
                if i + 1 < len && is_ident_start(bytes[i + 1]) {
                    let ident_start = i + 1;
                    let mut ident_end = ident_start + 1;
                    while ident_end < len && is_ident_continue(bytes[ident_end]) {
                        ident_end += 1;
                    }
                    let name = &clause[ident_start..ident_end];
                    if !allowed_fields.iter().any(|f| f == name) {
                        return Err(syn::Error::new(
                            span,
                            format!("unknown parameter ':{name}': no matching field on struct"),
                        ));
                    }
                    let idx = registry.index_for(name);
                    let _ = write!(pg, "${idx}");
                    let _ = write!(sq, "?{idx}");
                    i = ident_end;
                } else {
                    pg.push(':');
                    sq.push(':');
                    i += 1;
                }
            }
            // PostgreSQL dollar-quoted string literal ($$...$$ or $tag$...$tag$) or legacy '$'
            '$' => {
                if let Some(tag) = parse_dollar_quote_tag(clause, i) {
                    let after_open = i + tag.len();
                    let end = if let Some(rel) = clause[after_open..].find(tag) {
                        after_open + rel + tag.len()
                    } else {
                        len
                    };
                    let slice = &clause[i..end];
                    pg.push_str(slice);
                    sq.push_str(slice);
                    i = end;
                } else {
                    return Err(syn::Error::new(
                        span,
                        "legacy '$' placeholder is removed in v0.6.0; use named ':field_name' placeholders instead",
                    ));
                }
            }
            // Legacy '?' placeholder check (allow JSONB ? 'key', ?| / ?& or ?digits/?ident)
            '?' => {
                let prev_ok = i > 0 && is_question_neighbor(bytes[i - 1]);
                let next_ok = i + 1 < len && is_question_neighbor(bytes[i + 1]);
                let mut lookahead = i + 1;
                while lookahead < len && bytes[lookahead].is_ascii_whitespace() {
                    lookahead += 1;
                }
                let followed_by_single_quote = lookahead < len && bytes[lookahead] == b'\'';
                if prev_ok || next_ok || followed_by_single_quote {
                    pg.push('?');
                    sq.push('?');
                    i += 1;
                } else {
                    return Err(syn::Error::new(
                        span,
                        "legacy '?' placeholder is removed in v0.6.0; use named ':field_name' placeholders instead",
                    ));
                }
            }
            _ => {
                pg.push(ch);
                sq.push(ch);
                i += ch_len;
            }
        }
    }

    Ok(TokenizedClause {
        postgres: pg,
        sqlite: sq,
    })
}

/// Extracts SQL identifier chains (e.g. `"tenant_id"` or `"u.tenant_id"`) from a tokenized
/// SQL clause, ignoring string literals (`'...'`, `$$...$$`, `$tag$...$tag$`), comments,
/// and `$N` positional placeholders.
pub(crate) fn extract_clause_identifiers(tokenized_pg: &str) -> Vec<String> {
    let mut idents = Vec::new();
    let bytes = tokenized_pg.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        // Skip single-quoted string
        if b == b'\'' {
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
                    let c = tokenized_pg[i..].chars().next().expect("valid utf-8");
                    i += c.len_utf8();
                }
            }
            continue;
        }
        // Skip line comment
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Skip block comment
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = if i + 1 < len { i + 2 } else { len };
            continue;
        }
        // Skip dollar-quoted string or $N placeholder
        if b == b'$' {
            if let Some(tag) = parse_dollar_quote_tag(tokenized_pg, i) {
                let after_open = i + tag.len();
                i = if let Some(rel) = tokenized_pg[after_open..].find(tag) {
                    after_open + rel + tag.len()
                } else {
                    len
                };
            } else {
                i += 1;
                while i < len && bytes[i].is_ascii_digit() {
                    i += 1;
                }
            }
            continue;
        }
        // Read identifier or qualified identifier chain (ident | "ident")(.(ident | "ident"))*
        if b == b'"' || is_ident_start(b) {
            let mut parts = Vec::new();
            loop {
                if i < len && bytes[i] == b'"' {
                    i += 1;
                    let mut part = String::new();
                    while i < len {
                        if bytes[i] == b'"' {
                            i += 1;
                            if i < len && bytes[i] == b'"' {
                                part.push('"');
                                i += 1;
                            } else {
                                break;
                            }
                        } else {
                            let c = tokenized_pg[i..].chars().next().expect("valid utf-8");
                            part.push(c);
                            i += c.len_utf8();
                        }
                    }
                    if !part.is_empty() {
                        parts.push(part);
                    }
                } else if i < len && is_ident_start(bytes[i]) {
                    let start = i;
                    i += 1;
                    while i < len && is_ident_continue(bytes[i]) {
                        i += 1;
                    }
                    parts.push(tokenized_pg[start..i].to_string());
                } else {
                    break;
                }

                let mut dot_pos = i;
                while dot_pos < len && bytes[dot_pos].is_ascii_whitespace() {
                    dot_pos += 1;
                }
                if dot_pos < len && bytes[dot_pos] == b'.' {
                    let mut next_pos = dot_pos + 1;
                    while next_pos < len && bytes[next_pos].is_ascii_whitespace() {
                        next_pos += 1;
                    }
                    if next_pos < len && (bytes[next_pos] == b'"' || is_ident_start(bytes[next_pos]))
                    {
                        i = next_pos;
                        continue;
                    }
                }
                break;
            }
            if !parts.is_empty() {
                idents.push(parts.join("."));
            }
            continue;
        }

        let c = tokenized_pg[i..].chars().next().expect("valid utf-8");
        i += c.len_utf8();
    }

    idents
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_question_neighbor(b: u8) -> bool {
    b == b'|' || b == b'&' || b.is_ascii_alphanumeric() || b == b'_'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_named_params_and_dedup() {
        let fields = vec!["q".to_string(), "active".to_string()];
        let mut reg = ParamRegistry::new(1);
        let tok = tokenize_clause(
            "(name LIKE :q OR email LIKE :q) AND active = :active",
            &fields,
            &mut reg,
            Span::call_site(),
        )
        .unwrap();

        assert_eq!(tok.postgres, "(name LIKE $1 OR email LIKE $1) AND active = $2");
        assert_eq!(tok.sqlite, "(name LIKE ?1 OR email LIKE ?1) AND active = ?2");
        assert_eq!(reg.params(), &["q".to_string(), "active".to_string()]);
    }

    #[test]
    fn test_strings_comments_and_pg_casts_preserved() {
        let fields = vec!["id".to_string(), "created_after".to_string()];
        let mut reg = ParamRegistry::new(1);
        let tok = tokenize_clause(
            "id = :id::bigint AND note != ':id' /* :id */ AND created_at::date > :created_after -- :id",
            &fields,
            &mut reg,
            Span::call_site(),
        )
        .unwrap();

        assert_eq!(
            tok.postgres,
            "id = $1::bigint AND note != ':id' /* :id */ AND created_at::date > $2 -- :id"
        );
        assert_eq!(
            tok.sqlite,
            "id = ?1::bigint AND note != ':id' /* :id */ AND created_at::date > ?2 -- :id"
        );
        assert_eq!(reg.params(), &["id".to_string(), "created_after".to_string()]);
    }

    #[test]
    fn test_unknown_param_and_legacy_placeholders_rejected() {
        let fields = vec!["id".to_string()];

        let mut reg = ParamRegistry::new(1);
        let err = tokenize_clause("id = :missing", &fields, &mut reg, Span::call_site())
            .err()
            .unwrap();
        assert!(err.to_string().contains("unknown parameter ':missing'"));

        let mut reg = ParamRegistry::new(1);
        let err = tokenize_clause("id = $", &fields, &mut reg, Span::call_site())
            .err()
            .unwrap();
        assert!(err.to_string().contains("legacy '$' placeholder"));

        let mut reg = ParamRegistry::new(1);
        let err = tokenize_clause("id = ?", &fields, &mut reg, Span::call_site())
            .err()
            .unwrap();
        assert!(err.to_string().contains("legacy '?' placeholder"));
    }

    #[test]
    fn test_sequential_where_and_having_with_offset() {
        let fields = vec!["active".to_string(), "min_posts".to_string()];
        let mut reg = ParamRegistry::new(1);
        let w = tokenize_clause("active = :active", &fields, &mut reg, Span::call_site()).unwrap();
        let h =
            tokenize_clause("COUNT(*) > :min_posts", &fields, &mut reg, Span::call_site()).unwrap();
        assert_eq!(w.postgres, "active = $1");
        assert_eq!(h.postgres, "COUNT(*) > $2");
        assert_eq!(w.sqlite, "active = ?1");
        assert_eq!(h.sqlite, "COUNT(*) > ?2");
        assert_eq!(reg.params(), &["active".to_string(), "min_posts".to_string()]);
    }

    #[test]
    fn test_dollar_quoted_strings_and_jsonb_question_operator() {
        let fields = vec!["id".to_string()];

        // $$...$$ preserves :missing and ? verbatim
        let mut reg = ParamRegistry::new(1);
        let tok = tokenize_clause(
            "body = $$hello :missing ? world$$ AND id = :id",
            &fields,
            &mut reg,
            Span::call_site(),
        )
        .unwrap();
        assert_eq!(tok.postgres, "body = $$hello :missing ? world$$ AND id = $1");
        assert_eq!(tok.sqlite, "body = $$hello :missing ? world$$ AND id = ?1");
        assert_eq!(reg.params(), &["id".to_string()]);

        // $fn$...$fn$ preserves :missing, ?, and inner $$ verbatim
        let mut reg = ParamRegistry::new(1);
        let tok = tokenize_clause(
            "fn_src = $fn$SELECT :missing, ? FROM t WHERE a = $$x$$;$fn$ AND id = :id",
            &fields,
            &mut reg,
            Span::call_site(),
        )
        .unwrap();
        assert_eq!(
            tok.postgres,
            "fn_src = $fn$SELECT :missing, ? FROM t WHERE a = $$x$$;$fn$ AND id = $1"
        );
        assert_eq!(reg.params(), &["id".to_string()]);

        // PostgreSQL JSONB ? operator with single-quoted key
        let mut reg = ParamRegistry::new(1);
        let tok = tokenize_clause(
            "data ? 'key' AND meta?'tag' AND id = :id",
            &fields,
            &mut reg,
            Span::call_site(),
        )
        .unwrap();
        assert_eq!(tok.postgres, "data ? 'key' AND meta?'tag' AND id = $1");
        assert_eq!(tok.sqlite, "data ? 'key' AND meta?'tag' AND id = ?1");
        assert_eq!(reg.params(), &["id".to_string()]);

        // Legacy WHERE id = ? is still rejected
        let mut reg = ParamRegistry::new(1);
        let err = tokenize_clause("WHERE id = ?", &fields, &mut reg, Span::call_site())
            .err()
            .unwrap();
        assert!(err.to_string().contains("legacy '?' placeholder"));

        let mut reg = ParamRegistry::new(1);
        let err = tokenize_clause("WHERE id = ? AND active = 1", &fields, &mut reg, Span::call_site())
            .err()
            .unwrap();
        assert!(err.to_string().contains("legacy '?' placeholder"));
    }
}
