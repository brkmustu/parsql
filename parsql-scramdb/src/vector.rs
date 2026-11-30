//! ScramDB pgvector-compatible SQL & ANODE approximate nearest-neighbor vector search helpers.

use parsql_core::dialect::{validate_identifier, Dialect, Postgres};
use parsql_core::error::{ParsqlError, Result};
use parsql_core::trace_sql;
use parsql_core::traits::FromRow;
use std::fmt::Write as _;
use tokio_postgres::{Client, Row};

/// Vector distance metrics supported by ScramDB's pgvector SQL surface and `ANODE` index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DistanceMetric {
    /// Euclidean (L2) distance (`<->` / `vector_l2_ops`).
    L2,
    /// Negative inner product (`<#>` / `vector_ip_ops`).
    InnerProduct,
    /// Cosine distance (`<=>` / `vector_cosine_ops`).
    Cosine,
}

impl DistanceMetric {
    /// Distance SQL operator for ordering or filtering.
    #[must_use]
    pub const fn operator(self) -> &'static str {
        match self {
            Self::L2 => "<->",
            Self::InnerProduct => "<#>",
            Self::Cosine => "<=>",
        }
    }

    /// Operator class used with `CREATE INDEX ... USING anode (col <op_class>)`.
    #[must_use]
    pub const fn anode_op_class(self) -> &'static str {
        match self {
            Self::L2 => "vector_l2_ops",
            Self::InnerProduct => "vector_ip_ops",
            Self::Cosine => "vector_cosine_ops",
        }
    }
}

/// Formats an `&[f32]` embedding slice as a pgvector text literal (`"[0.1,0.2,...]"`).
///
/// Rejects empty embeddings or non-finite (`NaN` / `Infinity`) elements.
pub fn format_vector_literal(values: &[f32]) -> Result<String> {
    if values.is_empty() {
        return Err(ParsqlError::InvalidQuery(
            "Embedding vector cannot be empty".to_string(),
        ));
    }

    let mut out = String::with_capacity(values.len() * 8 + 2);
    out.push('[');
    for (idx, val) in values.iter().enumerate() {
        if !val.is_finite() {
            return Err(ParsqlError::InvalidQuery(format!(
                "Embedding vector contains non-finite value at index {idx}"
            )));
        }
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "{val}");
    }
    out.push(']');
    Ok(out)
}

/// Builds `CREATE INDEX ["<name>" ]ON "<table>" USING anode ("<column>" <op_class>)`.
pub fn build_anode_index_sql(
    table: &str,
    column: &str,
    index_name: Option<&str>,
    metric: DistanceMetric,
) -> Result<String> {
    validate_identifier(table)?;
    validate_identifier(column)?;
    if let Some(name) = index_name {
        validate_identifier(name)?;
    }

    let mut sql = String::from("CREATE INDEX ");
    if let Some(name) = index_name {
        Postgres::write_quoted_ident(&mut sql, name)?;
        sql.push(' ');
    }
    sql.push_str("ON ");
    Postgres::write_quoted_ident(&mut sql, table)?;
    sql.push_str(" USING anode (");
    Postgres::write_quoted_ident(&mut sql, column)?;
    sql.push(' ');
    sql.push_str(metric.anode_op_class());
    sql.push(')');
    Ok(sql)
}

/// Creates a ScramDB `ANODE` vector index on `table(column)`.
pub async fn create_anode_index(
    client: &Client,
    table: &str,
    column: &str,
    index_name: Option<&str>,
    metric: DistanceMetric,
) -> Result<()> {
    let sql = build_anode_index_sql(table, column, index_name, metric)?;
    trace_sql!(&sql, dialect = "scramdb");
    client
        .batch_execute(&sql)
        .await
        .map_err(|e| ParsqlError::Database(e.to_string()))
}

/// Builder for similarity search queries using ScramDB's `<->` / `<#>` / `<=>` operators.
#[derive(Debug, Clone)]
pub struct VectorSearchQuery {
    table: String,
    vector_column: String,
    select_columns: Vec<String>,
    metric: DistanceMetric,
    where_clause: Option<String>,
    limit: usize,
}

impl VectorSearchQuery {
    /// Creates a new vector search targeting `table` and `vector_column` (defaulting to L2 distance and `LIMIT 10`).
    #[must_use]
    pub fn new(table: impl Into<String>, vector_column: impl Into<String>) -> Self {
        Self {
            table: table.into(),
            vector_column: vector_column.into(),
            select_columns: Vec::new(),
            metric: DistanceMetric::L2,
            where_clause: None,
            limit: 10,
        }
    }

    /// Sets explicit result columns (if empty, `SELECT *` is emitted).
    #[must_use]
    pub fn select_columns(mut self, columns: &[&str]) -> Self {
        self.select_columns = columns.iter().map(|s| (*s).to_string()).collect();
        self
    }

    /// Sets the distance metric (`L2`, `InnerProduct`, or `Cosine`).
    #[must_use]
    pub const fn metric(mut self, metric: DistanceMetric) -> Self {
        self.metric = metric;
        self
    }

    /// Attaches an optional raw `WHERE` predicate (must not be empty).
    #[must_use]
    pub fn where_clause(mut self, clause: impl Into<String>) -> Self {
        self.where_clause = Some(clause.into());
        self
    }

    /// Sets the maximum number of nearest neighbors returned.
    #[must_use]
    pub const fn limit(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }

    /// Validates all identifiers and constructs the parameterized PostgreSQL/ScramDB `SELECT` statement.
    ///
    /// `param_index` specifies the `$N` placeholder index (typically `1`) that binds the `vector` text literal.
    pub fn build_sql(&self, param_index: usize) -> Result<String> {
        if param_index == 0 {
            return Err(ParsqlError::InvalidQuery(
                "Parameter index must be 1-based".to_string(),
            ));
        }
        if self.limit == 0 {
            return Err(ParsqlError::InvalidQuery(
                "Vector search LIMIT must be greater than zero".to_string(),
            ));
        }
        validate_identifier(&self.table)?;
        validate_identifier(&self.vector_column)?;

        let mut sql = String::from("SELECT ");
        if self.select_columns.is_empty() {
            sql.push('*');
        } else {
            for (i, col) in self.select_columns.iter().enumerate() {
                if i > 0 {
                    sql.push_str(", ");
                }
                Postgres::write_quoted_ident(&mut sql, col)?;
            }
        }

        sql.push_str(" FROM ");
        Postgres::write_quoted_ident(&mut sql, &self.table)?;

        if let Some(ref pred) = self.where_clause {
            let trimmed = pred.trim();
            if trimmed.is_empty() {
                return Err(ParsqlError::InvalidQuery(
                    "WHERE clause cannot be empty".to_string(),
                ));
            }
            sql.push_str(" WHERE ");
            sql.push_str(trimmed);
        }

        sql.push_str(" ORDER BY ");
        Postgres::write_quoted_ident(&mut sql, &self.vector_column)?;
        let _ = write!(
            sql,
            " {} ${param_index}::text::vector LIMIT {}",
            self.metric.operator(),
            self.limit
        );

        Ok(sql)
    }
}

/// Executes a [`VectorSearchQuery`] against `client` using the given `embedding` vector and maps rows via [`FromRow`].
pub async fn vector_search<R>(
    client: &Client,
    query: &VectorSearchQuery,
    embedding: &[f32],
) -> Result<Vec<R>>
where
    R: FromRow<Row>,
    R::Error: Into<ParsqlError>,
{
    let literal = format_vector_literal(embedding)?;
    let sql = query.build_sql(1)?;
    trace_sql!(&sql, dialect = "scramdb");

    let rows = client
        .query(&sql, &[&literal])
        .await
        .map_err(|e| ParsqlError::Database(e.to_string()))?;

    rows.iter()
        .map(|row| R::from_row(row).map_err(Into::into))
        .collect()
}
