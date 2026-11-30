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

/// Tokenizes a SQL clause containing named `:param` placeholders into dialect-specific
/// positional placeholders (`$N` for PostgreSQL, `?N` for SQLite).
///
/// Single-quoted strings, double-quoted identifiers, `--` / `/* ... */` comments, and
/// `::` PostgreSQL type casts are preserved verbatim. Bare legacy `$` or `?` placeholders
/// produce a compile-time error guiding the user to `:field_name`.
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
            // Legacy '$' placeholder check (allow $$ dollar-quoting)
            '$' => {
                if i + 1 < len && bytes[i + 1] == b'$' {
                    pg.push_str("$$");
                    sq.push_str("$$");
                    i += 2;
                } else {
                    return Err(syn::Error::new(
                        span,
                        "legacy '$' placeholder is removed in v0.6.0; use named ':field_name' placeholders instead",
                    ));
                }
            }
            // Legacy '?' placeholder check (allow JSONB ?| / ?& or ?digits/?ident)
            '?' => {
                let prev_ok = i > 0 && is_question_neighbor(bytes[i - 1]);
                let next_ok = i + 1 < len && is_question_neighbor(bytes[i + 1]);
                if prev_ok || next_ok {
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
}
