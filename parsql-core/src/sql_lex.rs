//! Zero-dependency lexical scanning helpers for SQL comments, quoted strings,
//! quoted identifiers, and `PostgreSQL` dollar-quoted literals with 1-based line tracking.

/// Metadata returned when skipping a SQL line (`-- ...`) or block (`/* ... */`) comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommentSpan<'a> {
    /// Byte offset immediately after the comment (for `-- ...`, points at `\n` or `sql.len()`).
    pub next_pos: usize,
    /// 1-based line number where the comment started.
    pub start_line: usize,
    /// Inner comment text excluding the opening `--` / `/*` and closing `*/` delimiters.
    pub body: &'a str,
    /// `true` for block comments (`/* ... */`), `false` for line comments (`-- ...`).
    pub is_block: bool,
}

/// Parses a `PostgreSQL` dollar-quote opening tag (`$$` or `$tag$`) at byte offset `start`.
///
/// Tag identifiers follow `PostgreSQL` rules: an optional ASCII letter or underscore followed
/// by zero or more ASCII alphanumeric characters or underscores, enclosed by `$`.
#[must_use]
pub fn parse_dollar_quote_tag(sql: &str, start: usize) -> Option<&str> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    if bytes.get(start) != Some(&b'$') {
        return None;
    }
    if start + 1 < len && bytes[start + 1] == b'$' {
        return Some(&sql[start..start + 2]);
    }
    if start + 1 < len && (bytes[start + 1].is_ascii_alphabetic() || bytes[start + 1] == b'_') {
        let mut j = start + 2;
        while j < len && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
            j += 1;
        }
        if j < len && bytes[j] == b'$' {
            return Some(&sql[start..=j]);
        }
    }
    None
}

/// Consumes a `PostgreSQL` dollar-quoted literal starting at `start` with opening `tag`.
///
/// Increments `line` for each newline encountered inside the literal and returns the byte
/// offset immediately after the matching closing `tag` (or `sql.len()` if unterminated).
pub fn consume_dollar_quoted(sql: &str, start: usize, tag: &str, line: &mut usize) -> usize {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut pos = start.saturating_add(tag.len()).min(len);
    while pos < len {
        if sql[pos..].starts_with(tag) {
            return pos + tag.len();
        }
        if bytes[pos] == b'\n' {
            *line += 1;
        }
        let c = sql[pos..].chars().next().expect("valid utf-8");
        pos += c.len_utf8();
    }
    len
}

/// Consumes a SQL quoted literal or identifier starting at `start` (e.g. `'` or `"`).
///
/// Handles doubled-quote escaping (`''` or `""`), increments `line` for each newline inside
/// the span, and returns the byte offset immediately after the closing quote (or `sql.len()` if
/// unterminated).
pub fn consume_quoted(sql: &str, start: usize, quote: u8, line: &mut usize) -> usize {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    if start >= len {
        return len;
    }
    let mut i = start + 1;
    while i < len {
        if bytes[i] == b'\n' {
            *line += 1;
        }
        if bytes[i] == quote {
            i += 1;
            if i < len && bytes[i] == quote {
                i += 1;
            } else {
                break;
            }
        } else {
            let c = sql[i..].chars().next().expect("valid utf-8");
            i += c.len_utf8();
        }
    }
    i
}

/// Consumes a single-quoted SQL string literal (`'...'` with `''` escaping) starting at `start`.
pub fn consume_single_quoted(sql: &str, start: usize, line: &mut usize) -> usize {
    consume_quoted(sql, start, b'\'', line)
}

/// Consumes a double-quoted SQL identifier (`"..."` with `""` escaping) starting at `start`.
pub fn consume_double_quoted(sql: &str, start: usize, line: &mut usize) -> usize {
    consume_quoted(sql, start, b'"', line)
}

/// Attempts to skip a SQL line comment (`-- ...`) or block comment (`/* ... */`) at `start`.
///
/// Block comments support arbitrary nesting (`/* /* ... */ */`) as in `PostgreSQL`, and track
/// 1-based line numbers across multi-line comments. Line comments stop right before `\n` (so
/// the caller can process the newline itself) or at `sql.len()`.
pub fn skip_comment<'a>(sql: &'a str, start: usize, line: &mut usize) -> Option<CommentSpan<'a>> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    if start + 1 >= len {
        return None;
    }

    if bytes[start] == b'-' && bytes[start + 1] == b'-' {
        let start_line = *line;
        let mut pos = start + 2;
        while pos < len && bytes[pos] != b'\n' {
            let c = sql[pos..].chars().next().expect("valid utf-8");
            pos += c.len_utf8();
        }
        return Some(CommentSpan {
            next_pos: pos,
            start_line,
            body: &sql[start + 2..pos],
            is_block: false,
        });
    }

    if bytes[start] == b'/' && bytes[start + 1] == b'*' {
        let start_line = *line;
        let mut pos = start + 2;
        let mut depth = 1usize;
        let mut content_end = len;
        while pos < len {
            if pos + 1 < len && bytes[pos] == b'/' && bytes[pos + 1] == b'*' {
                depth += 1;
                pos += 2;
                continue;
            }
            if pos + 1 < len && bytes[pos] == b'*' && bytes[pos + 1] == b'/' {
                depth -= 1;
                if depth == 0 {
                    content_end = pos;
                    pos += 2;
                    break;
                }
                pos += 2;
                continue;
            }
            if bytes[pos] == b'\n' {
                *line += 1;
            }
            let c = sql[pos..].chars().next().expect("valid utf-8");
            pos += c.len_utf8();
        }
        return Some(CommentSpan {
            next_pos: pos,
            start_line,
            body: &sql[start + 2..content_end],
            is_block: true,
        });
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_line_and_nested_block_comments_with_line_tracking() {
        let sql = "-- hello -- world\nSELECT /* outer\n/* inner */\nstill comment */ 1";
        let mut line = 1usize;

        let c1 = skip_comment(sql, 0, &mut line).expect("line comment");
        assert!(!c1.is_block);
        assert_eq!(c1.start_line, 1);
        assert_eq!(c1.body, " hello -- world");
        assert_eq!(sql.as_bytes()[c1.next_pos], b'\n');
        assert_eq!(line, 1);

        // Advance past '\n' and "SELECT "
        line += 1;
        let block_start = sql.find("/*").expect("block comment start");
        let c2 = skip_comment(sql, block_start, &mut line).expect("block comment");
        assert!(c2.is_block);
        assert_eq!(c2.start_line, 2);
        assert_eq!(line, 4);
        assert_eq!(c2.body, " outer\n/* inner */\nstill comment ");
        assert_eq!(&sql[c2.next_pos..], " 1");

        // Unterminated block comment consumes cleanly to end without panic
        let unterminated = "/* line1\nline2";
        let mut uline = 1usize;
        let cu = skip_comment(unterminated, 0, &mut uline).expect("unterminated block");
        assert!(cu.is_block);
        assert_eq!(cu.next_pos, unterminated.len());
        assert_eq!(uline, 2);
    }

    #[test]
    fn test_single_and_double_quoted_with_escaping_and_lines() {
        let sql = "'it''s\na ''test''' \"my\"\"col\"";
        let mut line = 1usize;

        let after_str = consume_single_quoted(sql, 0, &mut line);
        assert_eq!(&sql[..after_str], "'it''s\na ''test'''");
        assert_eq!(line, 2);

        let ident_start = after_str + 1;
        let after_ident = consume_double_quoted(sql, ident_start, &mut line);
        assert_eq!(&sql[ident_start..after_ident], "\"my\"\"col\"");
        assert_eq!(line, 2);
    }

    #[test]
    fn test_dollar_quoted_tags_and_line_tracking() {
        assert_eq!(parse_dollar_quote_tag("$$body$$", 0), Some("$$"));
        assert_eq!(parse_dollar_quote_tag("$fn_1$body$fn_1$", 0), Some("$fn_1$"));
        assert_eq!(parse_dollar_quote_tag("$1", 0), None);
        assert_eq!(parse_dollar_quote_tag("$bad-tag$", 0), None);

        let sql = "AS $pl_1$\nBEGIN\n  PERFORM 'x';\nEND;\n$pl_1$ LANGUAGE plpgsql;";
        let start = sql.find("$pl_1$").unwrap();
        let tag = parse_dollar_quote_tag(sql, start).unwrap();
        let mut line = 1usize;
        let end = consume_dollar_quoted(sql, start, tag, &mut line);
        assert_eq!(line, 5);
        assert_eq!(&sql[end..], " LANGUAGE plpgsql;");

        let bare = "$$a\nb$$;";
        let bare_tag = parse_dollar_quote_tag(bare, 0).unwrap();
        let mut bare_line = 1usize;
        let bare_end = consume_dollar_quoted(bare, 0, bare_tag, &mut bare_line);
        assert_eq!(bare_line, 2);
        assert_eq!(&bare[bare_end..], ";");
    }
}
