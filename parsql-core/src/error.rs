//! Error types for `parsql-core`.

use thiserror::Error;

/// Portable database error classification for clean downstream HTTP/domain error mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DbErrorKind {
    /// Unique index or primary key constraint violation (`23505`, SQLite `CONSTRAINT_UNIQUE`/`PRIMARYKEY`).
    UniqueViolation,
    /// Foreign key constraint violation (`23503`, SQLite `CONSTRAINT_FOREIGNKEY`).
    ForeignKeyViolation,
    /// Not-null constraint violation (`23502`, SQLite `CONSTRAINT_NOTNULL`).
    NotNullViolation,
    /// Check constraint violation (`23514`, SQLite `CONSTRAINT_CHECK`).
    CheckViolation,
    /// Transaction serialization or deadlock retryable failure (`40001`, `40P01`).
    SerializationFailure,
    /// Lock wait timeout, statement timeout, or busy database (`55P03`, `57014`, SQLite `BUSY`/`LOCKED`).
    Busy,
    /// Optimistic concurrency or revision conflict (`affected == 0`).
    Conflict,
    /// Any other structured constraint or database error classification.
    Other,
}

/// Unified error type returned by `parsql` core primitives and adapters.
#[derive(Debug, Error)]
pub enum ParsqlError {
    /// Error returned by the underlying database driver.
    #[error("database error: {0}")]
    Database(String),

    /// Structured constraint, concurrency, or busy error mapped from driver error codes.
    #[error("database {kind:?} error: {message}")]
    Constraint {
        /// Portable error classification.
        kind: DbErrorKind,
        /// Driver SQLSTATE code (PostgreSQL) or numeric code string (SQLite), when available.
        sqlstate: Option<String>,
        /// Constraint name when reported by the database backend.
        constraint: Option<String>,
        /// Underlying driver error message.
        message: String,
    },

    /// Optimistic concurrency conflict (for example, `UPDATE`/`DELETE` matched zero rows).
    #[error("conflict: {0}")]
    Conflict(String),

    /// Parameter encoding or JSON serialization failure prior to query execution.
    #[error("parameter serialization error: {0}")]
    Serialization(String),

    /// Error acquiring or managing a pooled database connection.
    #[error("connection pool error: {0}")]
    ConnectionPool(String),

    /// Requested record was not found.
    #[error("record not found")]
    NotFound,

    /// Failed to decode a column value into the target Rust type.
    #[error("failed to decode column '{column}': {message}")]
    ColumnDecode {
        /// Name or index of the column that failed decoding.
        column: String,
        /// Underlying decode error message.
        message: String,
    },

    /// SQL identifier failed safety validation.
    #[error("invalid SQL identifier: '{0}'")]
    InvalidIdentifier(String),

    /// Column is not present in the allowed `ORDER BY` whitelist.
    #[error("column '{column}' is not allowed in ORDER BY")]
    InvalidOrderBy {
        /// Rejected column name.
        column: String,
    },

    /// Query construction error (for example, invalid operator usage).
    #[error("invalid query: {0}")]
    InvalidQuery(String),

    /// Error starting, committing, or rolling back a transaction.
    #[error("transaction error: {0}")]
    Transaction(String),

    /// Catch-all error for adapter-specific conditions.
    #[error("{0}")]
    Other(String),
}

impl ParsqlError {
    /// Returns the portable [`DbErrorKind`] classification when this error represents a
    /// constraint, conflict, serialization, or busy condition.
    #[must_use]
    pub fn kind(&self) -> Option<DbErrorKind> {
        match self {
            Self::Constraint { kind, .. } => Some(*kind),
            Self::Conflict(_) => Some(DbErrorKind::Conflict),
            _ => None,
        }
    }

    /// Returns the driver SQLSTATE / code string when available.
    #[must_use]
    pub fn sqlstate(&self) -> Option<&str> {
        match self {
            Self::Constraint { sqlstate, .. } => sqlstate.as_deref(),
            _ => None,
        }
    }

    /// Returns the database constraint name when reported by the backend.
    #[must_use]
    pub fn constraint(&self) -> Option<&str> {
        match self {
            Self::Constraint { constraint, .. } => constraint.as_deref(),
            _ => None,
        }
    }

    /// Returns `true` if this error is [`ParsqlError::NotFound`].
    #[must_use]
    pub fn is_not_found(&self) -> bool {
        matches!(self, Self::NotFound)
    }

    /// Returns `true` if this error represents a unique constraint violation.
    #[must_use]
    pub fn is_unique_violation(&self) -> bool {
        matches!(self.kind(), Some(DbErrorKind::UniqueViolation))
    }

    /// Returns `true` if this error represents a foreign key constraint violation.
    #[must_use]
    pub fn is_foreign_key_violation(&self) -> bool {
        matches!(self.kind(), Some(DbErrorKind::ForeignKeyViolation))
    }

    /// Returns `true` if this error represents a uniqueness or optimistic concurrency conflict.
    #[must_use]
    pub fn is_conflict(&self) -> bool {
        matches!(
            self.kind(),
            Some(DbErrorKind::UniqueViolation | DbErrorKind::Conflict)
        )
    }

    /// Returns `true` if retrying the transaction or operation may succeed.
    #[must_use]
    pub fn is_retryable(&self) -> bool {
        matches!(
            self.kind(),
            Some(DbErrorKind::SerializationFailure | DbErrorKind::Busy)
        )
    }

    /// Maps a PostgreSQL 5-character SQLSTATE code into a structured [`ParsqlError`].
    #[must_use]
    pub fn from_pg_sqlstate(
        sqlstate: &str,
        constraint: Option<&str>,
        message: impl Into<String>,
    ) -> Self {
        let message = message.into();
        let kind = match sqlstate {
            "23505" => Some(DbErrorKind::UniqueViolation),
            "23503" => Some(DbErrorKind::ForeignKeyViolation),
            "23502" => Some(DbErrorKind::NotNullViolation),
            "23514" => Some(DbErrorKind::CheckViolation),
            "40001" | "40P01" => Some(DbErrorKind::SerializationFailure),
            "55P03" | "57014" => Some(DbErrorKind::Busy),
            code if code.starts_with("23") => Some(DbErrorKind::Other),
            _ => None,
        };

        if let Some(kind) = kind {
            Self::Constraint {
                kind,
                sqlstate: Some(sqlstate.to_string()),
                constraint: constraint.map(ToString::to_string),
                message,
            }
        } else {
            Self::Database(message)
        }
    }

    /// Ensures `affected > 0`, returning [`ParsqlError::Conflict`] otherwise (useful for optimistic locking).
    pub fn require_affected(affected: u64, context: impl Into<String>) -> ParsqlResult<()> {
        if affected == 0 {
            Err(Self::Conflict(context.into()))
        } else {
            Ok(())
        }
    }
}

/// Convenience `Result` alias using [`ParsqlError`] (preferred export in backend preludes to avoid
/// shadowing `std::result::Result`).
pub type ParsqlResult<T> = std::result::Result<T, ParsqlError>;

/// Internal crate alias for [`ParsqlResult`].
pub type Result<T> = ParsqlResult<T>;
