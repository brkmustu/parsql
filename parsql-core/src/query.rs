//! Zero-overhead dynamic query primitives and SQL buffer.

use std::fmt::Write as _;
use std::marker::PhantomData;

use crate::dialect::{validate_identifier, Dialect};
use crate::error::{ParsqlError, Result};

/// Comparison operator used in dynamic `WHERE` conditions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterOp {
    /// Equality (`=`).
    Eq,
    /// Inequality (`!=`).
    Ne,
    /// Greater than (`>`).
    Gt,
    /// Greater than or equal (`>=`).
    Gte,
    /// Less than (`<`).
    Lt,
    /// Less than or equal (`<=`).
    Lte,
    /// Case-sensitive pattern match (`LIKE`).
    Like,
    /// Case-insensitive pattern match (`ILIKE` on PostgreSQL, `LOWER(...) LIKE LOWER(...)` otherwise).
    ILike,
    /// Membership check (`IN (...)`); requires [`SqlBuffer::push_in_condition`].
    In,
    /// Null check (`IS NULL`).
    IsNull,
    /// Non-null check (`IS NOT NULL`).
    IsNotNull,
}

/// Sort direction for `ORDER BY` clauses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDirection {
    /// Ascending order (`ASC`).
    Asc,
    /// Descending order (`DESC`).
    Desc,
}

impl SortDirection {
    /// Returns the uppercase SQL keyword for this direction.
    pub fn as_sql(&self) -> &'static str {
        match self {
            Self::Asc => "ASC",
            Self::Desc => "DESC",
        }
    }
}

/// Runtime sort specification validated against an allowed column whitelist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SortSpec {
    /// Column name to sort by.
    pub column: String,
    /// Sort direction.
    pub direction: SortDirection,
}

impl SortSpec {
    /// Creates an ascending sort specification for `column`.
    pub fn asc(column: impl Into<String>) -> Self {
        Self {
            column: column.into(),
            direction: SortDirection::Asc,
        }
    }

    /// Creates a descending sort specification for `column`.
    pub fn desc(column: impl Into<String>) -> Self {
        Self {
            column: column.into(),
            direction: SortDirection::Desc,
        }
    }

    /// Validates that `self.column` is a valid identifier and appears in `allowed`.
    pub fn validate_against(&self, allowed: &[&str]) -> Result<()> {
        validate_identifier(&self.column)?;
        if !allowed.contains(&self.column.as_str()) {
            return Err(ParsqlError::InvalidOrderBy {
                column: self.column.clone(),
            });
        }
        Ok(())
    }
}

/// Runtime pagination parameters (`LIMIT` and `OFFSET`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pagination {
    /// Maximum number of rows to return.
    pub limit: Option<u64>,
    /// Number of rows to skip before returning results.
    pub offset: Option<u64>,
}

impl Pagination {
    /// Creates a [`Pagination`] with explicit `limit` and `offset`.
    pub fn new(limit: Option<u64>, offset: Option<u64>) -> Self {
        Self { limit, offset }
    }

    /// Creates a [`Pagination`] from a 1-based `page` number and `per_page` size.
    ///
    /// A `page` value of `0` is treated as page `1`.
    pub fn page(page: u64, per_page: u64) -> Self {
        let normalized_page = page.max(1);
        let offset = normalized_page.saturating_sub(1).saturating_mul(per_page);
        Self {
            limit: Some(per_page),
            offset: Some(offset),
        }
    }
}

/// Keyset (seek/cursor) pagination parameters for deterministic O(log N) paging without `OFFSET`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Keyset<K> {
    /// Exclusive lower/upper cursor boundary returned by the previous page (`None` for the first page).
    pub after: Option<K>,
    /// Maximum number of rows to fetch in this slice.
    pub limit: u64,
}

impl<K> Keyset<K> {
    /// Creates a [`Keyset`] requesting the first `limit` rows with no cursor boundary.
    #[must_use]
    pub const fn first(limit: u64) -> Self {
        Self { after: None, limit }
    }

    /// Creates a [`Keyset`] requesting up to `limit` rows strictly after `cursor`.
    #[must_use]
    pub const fn after(cursor: K, limit: u64) -> Self {
        Self {
            after: Some(cursor),
            limit,
        }
    }

    /// Returns a copy configured with `limit + 1` so callers can detect `has_more`
    /// via [`CursorPage::from_fetched`] without an extra `COUNT(*)` query.
    #[must_use]
    pub const fn for_cursor_page(mut self) -> Self {
        self.limit = self.limit.saturating_add(1);
        self
    }
}

/// Result page produced by [`Keyset::for_cursor_page`] + [`CursorPage::from_fetched`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorPage<T> {
    /// Items belonging to the current page (at most the requested `limit`).
    pub items: Vec<T>,
    /// `true` when at least one additional row exists beyond [`Self::items`].
    pub has_more: bool,
}

impl<T> CursorPage<T> {
    /// Constructs a [`CursorPage`] from `rows` fetched using [`Keyset::for_cursor_page`],
    /// truncating to `limit` and recording whether additional rows exist.
    #[must_use]
    pub fn from_fetched(mut rows: Vec<T>, limit: u64) -> Self {
        let max_len = usize::try_from(limit).unwrap_or(usize::MAX);
        let has_more = rows.len() > max_len;
        if has_more {
            rows.truncate(max_len);
        }
        Self {
            items: rows,
            has_more,
        }
    }

    /// Extracts the next page cursor from the last item in [`Self::items`] when [`Self::has_more`] is `true`.
    #[must_use]
    pub fn next_cursor<K>(&self, extract: impl FnOnce(&T) -> K) -> Option<K> {
        if self.has_more {
            self.items.last().map(extract)
        } else {
            None
        }
    }
}

/// Single-buffer SQL builder parameterized by [`Dialect`].
///
/// Tracks 1-based parameter numbering and `WHERE` / `AND` chaining without
/// intermediate allocations.
#[derive(Debug, Clone)]
pub struct SqlBuffer<D: Dialect> {
    sql: String,
    param_index: usize,
    has_where: bool,
    _dialect: PhantomData<D>,
}

impl<D: Dialect> Default for SqlBuffer<D> {
    fn default() -> Self {
        Self::new()
    }
}

impl<D: Dialect> SqlBuffer<D> {
    /// Creates an empty [`SqlBuffer`].
    pub fn new() -> Self {
        Self {
            sql: String::new(),
            param_index: 0,
            has_where: false,
            _dialect: PhantomData,
        }
    }

    /// Creates an empty [`SqlBuffer`] preallocated with `cap` bytes.
    pub fn with_capacity(cap: usize) -> Self {
        Self {
            sql: String::with_capacity(cap),
            param_index: 0,
            has_where: false,
            _dialect: PhantomData,
        }
    }

    /// Appends raw SQL text directly to the buffer.
    pub fn push_raw(&mut self, s: &str) {
        self.sql.push_str(s);
    }

    /// Validates and appends a quoted identifier to the buffer.
    pub fn push_ident(&mut self, ident: &str) -> Result<()> {
        D::write_quoted_ident(&mut self.sql, ident)
    }

    /// Allocates and appends the next 1-based parameter placeholder, returning its index.
    pub fn push_placeholder(&mut self) -> usize {
        self.param_index += 1;
        let idx = self.param_index;
        D::write_placeholder(&mut self.sql, idx);
        idx
    }

    /// Appends a `WHERE` (or `AND`) condition for `column` and `op`.
    ///
    /// Returns `Ok(Some(index))` when a parameter placeholder was emitted, or
    /// `Ok(None)` for `IS NULL` / `IS NOT NULL`. Returns [`ParsqlError::InvalidQuery`]
    /// if `op` is [`FilterOp::In`] (use [`Self::push_in_condition`] instead).
    pub fn push_where_condition(&mut self, column: &str, op: FilterOp) -> Result<Option<usize>> {
        if op == FilterOp::In {
            return Err(ParsqlError::InvalidQuery(
                "use push_in_condition for FilterOp::In".to_string(),
            ));
        }
        validate_identifier(column)?;

        self.push_where_or_and();

        match op {
            FilterOp::IsNull => {
                D::write_quoted_ident(&mut self.sql, column)?;
                self.sql.push_str(" IS NULL");
                Ok(None)
            }
            FilterOp::IsNotNull => {
                D::write_quoted_ident(&mut self.sql, column)?;
                self.sql.push_str(" IS NOT NULL");
                Ok(None)
            }
            FilterOp::ILike => {
                if D::supports_ilike() {
                    D::write_quoted_ident(&mut self.sql, column)?;
                    self.sql.push_str(" ILIKE ");
                    let idx = self.push_placeholder();
                    Ok(Some(idx))
                } else {
                    self.sql.push_str("LOWER(");
                    D::write_quoted_ident(&mut self.sql, column)?;
                    self.sql.push_str(") LIKE LOWER(");
                    let idx = self.push_placeholder();
                    self.sql.push(')');
                    Ok(Some(idx))
                }
            }
            FilterOp::Eq
            | FilterOp::Ne
            | FilterOp::Gt
            | FilterOp::Gte
            | FilterOp::Lt
            | FilterOp::Lte
            | FilterOp::Like => {
                let op_sql = match op {
                    FilterOp::Eq => " = ",
                    FilterOp::Ne => " != ",
                    FilterOp::Gt => " > ",
                    FilterOp::Gte => " >= ",
                    FilterOp::Lt => " < ",
                    FilterOp::Lte => " <= ",
                    FilterOp::Like => " LIKE ",
                    FilterOp::ILike | FilterOp::In | FilterOp::IsNull | FilterOp::IsNotNull => {
                        unreachable!()
                    }
                };
                D::write_quoted_ident(&mut self.sql, column)?;
                self.sql.push_str(op_sql);
                let idx = self.push_placeholder();
                Ok(Some(idx))
            }
            FilterOp::In => unreachable!(),
        }
    }

    /// Appends a `WHERE` (or `AND`) `column IN (...)` condition with `count` placeholders.
    ///
    /// When `count == 0`, emits `1 = 0` so the predicate safely matches no rows
    /// without producing invalid `IN ()` SQL.
    pub fn push_in_condition(&mut self, column: &str, count: usize) -> Result<Vec<usize>> {
        validate_identifier(column)?;
        self.push_where_or_and();

        if count == 0 {
            self.sql.push_str("1 = 0");
            return Ok(Vec::new());
        }

        D::write_quoted_ident(&mut self.sql, column)?;
        self.sql.push_str(" IN (");
        let mut indices = Vec::with_capacity(count);
        for i in 0..count {
            if i > 0 {
                self.sql.push_str(", ");
            }
            indices.push(self.push_placeholder());
        }
        self.sql.push(')');
        Ok(indices)
    }

    /// Validates `sort` against `allowed` and appends an `ORDER BY` clause.
    pub fn push_order_by(&mut self, sort: &SortSpec, allowed: &[&str]) -> Result<()> {
        sort.validate_against(allowed)?;
        self.sql.push_str(" ORDER BY ");
        D::write_quoted_ident(&mut self.sql, &sort.column)?;
        self.sql.push(' ');
        self.sql.push_str(sort.direction.as_sql());
        Ok(())
    }

    /// Appends `LIMIT` and/or `OFFSET` clauses from `pagination`.
    pub fn push_pagination(&mut self, pagination: Pagination) {
        if let Some(limit) = pagination.limit {
            let _ = write!(self.sql, " LIMIT {limit}");
        } else if pagination.offset.is_some() && D::requires_limit_for_offset() {
            self.sql.push_str(" LIMIT -1");
        }
        if let Some(offset) = pagination.offset {
            let _ = write!(self.sql, " OFFSET {offset}");
        }
    }

    /// Appends a keyset cursor comparison (`WHERE` / `AND`) for 1 or more keyset columns.
    ///
    /// Emits `"col" > $1` (or `<`) for a single column and SQL row-value tuples
    /// `("col1", "col2") > ($1, $2)` for composite cursors.
    pub fn push_keyset_condition(
        &mut self,
        columns: &[&str],
        direction: SortDirection,
    ) -> Result<Vec<usize>> {
        if columns.is_empty() {
            return Err(ParsqlError::InvalidQuery(
                "push_keyset_condition requires at least one column".to_string(),
            ));
        }
        for col in columns {
            validate_identifier(col)?;
        }

        self.push_where_or_and();
        let op = match direction {
            SortDirection::Asc => " > ",
            SortDirection::Desc => " < ",
        };

        let mut indices = Vec::with_capacity(columns.len());
        if columns.len() == 1 {
            D::write_quoted_ident(&mut self.sql, columns[0])?;
            self.sql.push_str(op);
            indices.push(self.push_placeholder());
        } else {
            self.sql.push('(');
            for (i, col) in columns.iter().enumerate() {
                if i > 0 {
                    self.sql.push_str(", ");
                }
                D::write_quoted_ident(&mut self.sql, col)?;
            }
            self.sql.push(')');
            self.sql.push_str(op);
            self.sql.push('(');
            for i in 0..columns.len() {
                if i > 0 {
                    self.sql.push_str(", ");
                }
                indices.push(self.push_placeholder());
            }
            self.sql.push(')');
        }
        Ok(indices)
    }

    /// Appends a deterministic multi-column `ORDER BY "col1" DIR, ...` clause for keyset paging.
    pub fn push_keyset_order_by(
        &mut self,
        columns: &[&str],
        direction: SortDirection,
    ) -> Result<()> {
        if columns.is_empty() {
            return Err(ParsqlError::InvalidQuery(
                "push_keyset_order_by requires at least one column".to_string(),
            ));
        }
        for col in columns {
            validate_identifier(col)?;
        }

        self.sql.push_str(" ORDER BY ");
        let dir_sql = direction.as_sql();
        for (i, col) in columns.iter().enumerate() {
            if i > 0 {
                self.sql.push_str(", ");
            }
            D::write_quoted_ident(&mut self.sql, col)?;
            self.sql.push(' ');
            self.sql.push_str(dir_sql);
        }
        Ok(())
    }

    /// Returns the number of parameter placeholders emitted so far.
    pub fn param_count(&self) -> usize {
        self.param_index
    }

    /// Returns the accumulated SQL string slice.
    pub fn as_str(&self) -> &str {
        &self.sql
    }

    /// Consumes the buffer and returns the built SQL string.
    pub fn finish(self) -> String {
        self.sql
    }

    fn push_where_or_and(&mut self) {
        if self.has_where {
            self.sql.push_str(" AND ");
        } else {
            self.sql.push_str(" WHERE ");
            self.has_where = true;
        }
    }
}

/// Builds a multi-row `INSERT INTO ... VALUES (...), (...)` SQL statement for `D`.
///
/// `table_sql` must already be a valid/quoted table reference (e.g. from [`crate::traits::SqlInsert::TABLE_SQL`]).
/// Column names in `columns` are validated and quoted with [`Dialect::write_quoted_ident`].
/// Returns [`ParsqlError::InvalidQuery`] when `columns` is empty or `row_count == 0`.
pub fn build_insert_many_sql<D: Dialect>(
    table_sql: &str,
    columns: &[&str],
    row_count: usize,
    on_conflict_sql: Option<&str>,
) -> Result<String> {
    if columns.is_empty() {
        return Err(ParsqlError::InvalidQuery(
            "insert_many requires at least one column".to_string(),
        ));
    }
    if row_count == 0 {
        return Err(ParsqlError::InvalidQuery(
            "insert_many requires at least one row".to_string(),
        ));
    }

    let estimated_cap = 32
        + table_sql.len()
        + columns.len() * 16
        + row_count * columns.len() * 6
        + on_conflict_sql.map_or(0, |s| s.len() + 1);
    let mut buf: SqlBuffer<D> = SqlBuffer::with_capacity(estimated_cap);

    buf.push_raw("INSERT INTO ");
    buf.push_raw(table_sql);
    buf.push_raw(" (");
    for (i, col) in columns.iter().enumerate() {
        if i > 0 {
            buf.push_raw(", ");
        }
        buf.push_ident(col)?;
    }
    buf.push_raw(") VALUES ");

    for row in 0..row_count {
        if row > 0 {
            buf.push_raw(", ");
        }
        buf.push_raw("(");
        for col_idx in 0..columns.len() {
            if col_idx > 0 {
                buf.push_raw(", ");
            }
            let _ = buf.push_placeholder();
        }
        buf.push_raw(")");
    }

    if let Some(conflict_clause) = on_conflict_sql {
        let trimmed = conflict_clause.trim();
        if !trimmed.is_empty() {
            buf.push_raw(" ");
            buf.push_raw(trimmed);
        }
    }

    Ok(buf.finish())
}

/// Builds a multi-row `INSERT INTO ... VALUES (...), (...) [ON CONFLICT ...] RETURNING ...`
/// SQL statement for `D`.
///
/// Returns [`ParsqlError::InvalidQuery`] when `columns` is empty, `row_count == 0`, or
/// `returning_sql` is empty/whitespace.
pub fn build_insert_many_returning_sql<D: Dialect>(
    table_sql: &str,
    columns: &[&str],
    row_count: usize,
    on_conflict_sql: Option<&str>,
    returning_sql: &str,
) -> Result<String> {
    let trimmed_returning = returning_sql.trim();
    if trimmed_returning.is_empty() {
        return Err(ParsqlError::InvalidQuery(
            "insert_many_returning requires a non-empty RETURNING clause".to_string(),
        ));
    }
    let mut sql = build_insert_many_sql::<D>(table_sql, columns, row_count, on_conflict_sql)?;
    sql.push(' ');
    sql.push_str(trimmed_returning);
    Ok(sql)
}

/// Zero-`unsafe` fixed-capacity compile-time SQL string builder for constructing
/// `const SQL: &'static str` items across generated column lists (`HasColumns`).
#[derive(Debug, Clone, Copy)]
pub struct ConstSqlBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> Default for ConstSqlBuf<N> {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> ConstSqlBuf<N> {
    /// Creates an empty compile-time SQL buffer of capacity `N` bytes.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    /// Appends `s` to the buffer at compile time, returning the updated buffer.
    ///
    /// # Panics
    /// Panics at compile time if `self.len + s.len() > N`.
    #[must_use]
    pub const fn push_str(mut self, s: &str) -> Self {
        let bytes = s.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if self.len >= N {
                panic!("ConstSqlBuf capacity exceeded");
            }
            self.buf[self.len] = bytes[i];
            self.len += 1;
            i += 1;
        }
        self
    }

    /// Computes the exact UTF-8 byte length of `{alias}."{col1}", {alias}."{col2}", ...`
    /// at compile time, returning `0` when `cols` is empty.
    ///
    /// Any embedded `"` inside a column name is counted as 2 bytes (`""`).
    #[must_use]
    pub const fn prefixed_columns_len(alias: &str, cols: &[&str]) -> usize {
        if cols.is_empty() {
            return 0;
        }
        let alias_len = alias.len();
        let mut total = (cols.len() - 1) * 2;
        let mut idx = 0;
        while idx < cols.len() {
            let bytes = cols[idx].as_bytes();
            total += alias_len + 3 + bytes.len();
            let mut b = 0;
            while b < bytes.len() {
                if bytes[b] == b'"' {
                    total += 1;
                }
                b += 1;
            }
            idx += 1;
        }
        total
    }

    /// Appends `{alias}."{col1}", {alias}."{col2}", ...` to the buffer at compile time,
    /// quoting each column name and escaping any embedded `"` as `""`.
    ///
    /// # Panics
    /// Panics at compile time if `self.len + Self::prefixed_columns_len(alias, cols) > N`.
    #[must_use]
    pub const fn push_prefixed_columns(mut self, alias: &str, cols: &[&str]) -> Self {
        macro_rules! push_byte {
            ($byte:expr) => {{
                if self.len >= N {
                    panic!("ConstSqlBuf capacity exceeded");
                }
                self.buf[self.len] = $byte;
                self.len += 1;
            }};
        }
        macro_rules! push_bytes {
            ($bytes:expr) => {{
                let slice: &[u8] = $bytes;
                let mut k = 0;
                while k < slice.len() {
                    push_byte!(slice[k]);
                    k += 1;
                }
            }};
        }

        let alias_bytes = alias.as_bytes();
        let mut idx = 0;
        while idx < cols.len() {
            if idx > 0 {
                push_bytes!(b", ");
            }
            push_bytes!(alias_bytes);
            push_bytes!(b".\"");
            let col_bytes = cols[idx].as_bytes();
            let mut b = 0;
            while b < col_bytes.len() {
                let byte = col_bytes[b];
                if byte == b'"' {
                    push_byte!(b'"');
                    push_byte!(b'"');
                } else {
                    push_byte!(byte);
                }
                b += 1;
            }
            push_byte!(b'"');
            idx += 1;
        }
        self
    }

    /// Returns the populated bytes as a UTF-8 `&str` slice.
    #[must_use]
    pub const fn as_str(&self) -> &str {
        let (slice, _) = self.buf.split_at(self.len);
        match core::str::from_utf8(slice) {
            Ok(s) => s,
            Err(_) => panic!("ConstSqlBuf contains invalid UTF-8"),
        }
    }

    /// Returns the number of bytes written so far.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` if no bytes have been written.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

#[cfg(test)]
mod tests {
    use super::ConstSqlBuf;

    fn runtime_prefixed_columns(alias: &str, cols: &[&str]) -> String {
        cols.iter()
            .map(|c| {
                let escaped = c.replace('"', "\"\"");
                format!("{alias}.\"{escaped}\"")
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    #[test]
    fn test_const_sql_buf_prefixed_columns_empty() {
        const EMPTY_LEN: usize = ConstSqlBuf::<0>::prefixed_columns_len("u", &[]);
        const EMPTY_BUF: ConstSqlBuf<EMPTY_LEN> =
            ConstSqlBuf::new().push_prefixed_columns("u", &[]);
        const EMPTY_SQL: &str = EMPTY_BUF.as_str();

        assert_eq!(EMPTY_LEN, 0);
        assert_eq!(EMPTY_SQL, "");
        assert_eq!(EMPTY_SQL.len(), runtime_prefixed_columns("u", &[]).len());
    }

    #[test]
    fn test_const_sql_buf_prefixed_columns_single_and_multiple() {
        const SINGLE_COLS: &[&str] = &["id"];
        const SINGLE_LEN: usize = ConstSqlBuf::<0>::prefixed_columns_len("u", SINGLE_COLS);
        const SINGLE_BUF: ConstSqlBuf<SINGLE_LEN> =
            ConstSqlBuf::new().push_prefixed_columns("u", SINGLE_COLS);
        const SINGLE_SQL: &str = SINGLE_BUF.as_str();

        let expected_single = runtime_prefixed_columns("u", SINGLE_COLS);
        assert_eq!(SINGLE_SQL, "u.\"id\"");
        assert_eq!(SINGLE_SQL, expected_single);
        assert_eq!(SINGLE_LEN, expected_single.len());

        const MULTI_COLS: &[&str] = &["id", "name", "email", "created_at"];
        const MULTI_LEN: usize = ConstSqlBuf::<0>::prefixed_columns_len("usr", MULTI_COLS);
        const MULTI_BUF: ConstSqlBuf<MULTI_LEN> =
            ConstSqlBuf::new().push_prefixed_columns("usr", MULTI_COLS);
        const MULTI_SQL: &str = MULTI_BUF.as_str();

        let expected_multi = runtime_prefixed_columns("usr", MULTI_COLS);
        assert_eq!(
            MULTI_SQL,
            "usr.\"id\", usr.\"name\", usr.\"email\", usr.\"created_at\""
        );
        assert_eq!(MULTI_SQL, expected_multi);
        assert_eq!(MULTI_LEN, expected_multi.len());
    }

    #[test]
    fn test_const_sql_buf_prefixed_columns_embedded_quotes_and_utf8() {
        const COLS: &[&str] = &["a\"b", "\"leading", "ad_ı_ü", "plain\"\"two"];
        const LEN: usize = ConstSqlBuf::<0>::prefixed_columns_len("u", COLS);
        const BUF: ConstSqlBuf<LEN> = ConstSqlBuf::new().push_prefixed_columns("u", COLS);
        const SQL: &str = BUF.as_str();

        let expected = runtime_prefixed_columns("u", COLS);
        assert_eq!(
            SQL,
            "u.\"a\"\"b\", u.\"\"\"leading\", u.\"ad_ı_ü\", u.\"plain\"\"\"\"two\""
        );
        assert_eq!(SQL, expected);
        assert_eq!(LEN, expected.len());
        assert_eq!(BUF.len(), expected.len());
    }

    #[test]
    fn test_push_pagination_sqlite_offset_without_limit() {
        use super::{Pagination, SqlBuffer};
        use crate::dialect::{Postgres, Sqlite};

        let mut sq: SqlBuffer<Sqlite> = SqlBuffer::new();
        sq.push_raw("SELECT * FROM \"users\"");
        sq.push_pagination(Pagination::new(None, Some(25)));
        assert_eq!(sq.finish(), "SELECT * FROM \"users\" LIMIT -1 OFFSET 25");

        let mut pg: SqlBuffer<Postgres> = SqlBuffer::new();
        pg.push_raw("SELECT * FROM \"users\"");
        pg.push_pagination(Pagination::new(None, Some(25)));
        assert_eq!(pg.finish(), "SELECT * FROM \"users\" OFFSET 25");

        let mut sq_both: SqlBuffer<Sqlite> = SqlBuffer::new();
        sq_both.push_raw("SELECT * FROM \"users\"");
        sq_both.push_pagination(Pagination::new(Some(10), Some(25)));
        assert_eq!(
            sq_both.finish(),
            "SELECT * FROM \"users\" LIMIT 10 OFFSET 25"
        );
    }
}
