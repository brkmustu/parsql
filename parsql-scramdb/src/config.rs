//! Connection configuration and URL helpers for ScramDB.

use std::fmt;
use std::time::Duration;

/// TLS mode matching PostgreSQL/ScramDB `sslmode` options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScramDbSslMode {
    /// Connect without TLS (`sslmode=disable`).
    Disable,
    /// Attempt TLS first and fall back to plaintext on handshake failure (`sslmode=prefer`).
    Prefer,
    /// Require TLS (`sslmode=require`).
    Require,
    /// Require TLS with CA verification (`sslmode=verify-ca`).
    VerifyCa,
    /// Require TLS with full CA and hostname verification (`sslmode=verify-full`).
    VerifyFull,
}

impl ScramDbSslMode {
    /// Returns the `sslmode` string value used in connection strings.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Disable => "disable",
            Self::Prefer => "prefer",
            Self::Require => "require",
            Self::VerifyCa => "verify-ca",
            Self::VerifyFull => "verify-full",
        }
    }
}

/// Parses `sslmode=...` from a ScramDB/PostgreSQL URL or keyword connection string.
#[must_use]
pub fn parse_ssl_mode(url: &str) -> ScramDbSslMode {
    let query_part = url.split_once('?').map_or("", |(_, q)| q);
    for pair in query_part.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k.eq_ignore_ascii_case("sslmode")
        {
            return match v.to_ascii_lowercase().as_str() {
                "disable" => ScramDbSslMode::Disable,
                "require" => ScramDbSslMode::Require,
                "verify-ca" => ScramDbSslMode::VerifyCa,
                "verify-full" => ScramDbSslMode::VerifyFull,
                _ => ScramDbSslMode::Prefer,
            };
        }
    }
    for token in url.split_whitespace() {
        if let Some((k, v)) = token.split_once('=')
            && k.eq_ignore_ascii_case("sslmode")
        {
            return match v.to_ascii_lowercase().as_str() {
                "disable" => ScramDbSslMode::Disable,
                "require" => ScramDbSslMode::Require,
                "verify-ca" => ScramDbSslMode::VerifyCa,
                "verify-full" => ScramDbSslMode::VerifyFull,
                _ => ScramDbSslMode::Prefer,
            };
        }
    }
    ScramDbSslMode::Prefer
}

/// Rewrites `scramdb://` scheme URIs into `postgresql://` for standard wire-protocol drivers.
///
/// Standard `postgresql://`, `postgres://`, and keyword strings (`host=... dbname=...`)
/// are returned unchanged.
#[must_use]
pub fn normalize_scramdb_url(url: &str) -> String {
    if let Some(rest) = url.strip_prefix("scramdb://") {
        format!("postgresql://{rest}")
    } else {
        url.to_string()
    }
}

/// Connection configuration builder for ScramDB.
#[derive(Clone, PartialEq, Eq)]
pub struct ScramDbConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: Option<String>,
    pub dbname: String,
    pub ssl_mode: ScramDbSslMode,
    pub max_pool_size: Option<usize>,
    pub wait_timeout: Option<Duration>,
    pub create_timeout: Option<Duration>,
    pub recycle_timeout: Option<Duration>,
    pub statement_cache_capacity: Option<usize>,
    raw_url: Option<String>,
}

impl fmt::Debug for ScramDbConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScramDbConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| "***"))
            .field("dbname", &self.dbname)
            .field("ssl_mode", &self.ssl_mode)
            .field("max_pool_size", &self.max_pool_size)
            .field("wait_timeout", &self.wait_timeout)
            .field("create_timeout", &self.create_timeout)
            .field("recycle_timeout", &self.recycle_timeout)
            .field("statement_cache_capacity", &self.statement_cache_capacity)
            .field("has_raw_url", &self.raw_url.is_some())
            .finish()
    }
}

impl Default for ScramDbConfig {
    fn default() -> Self {
        Self {
            host: "localhost".to_string(),
            port: 5432,
            user: "scramdb".to_string(),
            password: None,
            dbname: "scramdb".to_string(),
            ssl_mode: ScramDbSslMode::Prefer,
            max_pool_size: None,
            wait_timeout: None,
            create_timeout: None,
            recycle_timeout: None,
            statement_cache_capacity: None,
            raw_url: None,
        }
    }
}

impl ScramDbConfig {
    /// Creates a configuration targeting the default local ScramDB endpoint (`localhost:5432`, user `scramdb`).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a configuration directly from a `scramdb://`, `postgresql://`, or libpq connection string.
    #[must_use]
    pub fn from_url(url: impl Into<String>) -> Self {
        let raw = url.into();
        let ssl_mode = parse_ssl_mode(&raw);
        let normalized = normalize_scramdb_url(&raw);
        Self {
            ssl_mode,
            raw_url: Some(normalized),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn host(mut self, host: impl Into<String>) -> Self {
        self.raw_url = None;
        self.host = host.into();
        self
    }

    #[must_use]
    pub fn port(mut self, port: u16) -> Self {
        self.raw_url = None;
        self.port = port;
        self
    }

    #[must_use]
    pub fn user(mut self, user: impl Into<String>) -> Self {
        self.raw_url = None;
        self.user = user.into();
        self
    }

    #[must_use]
    pub fn password(mut self, password: impl Into<String>) -> Self {
        self.raw_url = None;
        self.password = Some(password.into());
        self
    }

    #[must_use]
    pub fn dbname(mut self, dbname: impl Into<String>) -> Self {
        self.raw_url = None;
        self.dbname = dbname.into();
        self
    }

    /// Targets a ScramDB database branch (ScramDB routes branches via the connection's `dbname`).
    #[must_use]
    pub fn branch(mut self, branch_name: impl Into<String>) -> Self {
        self.dbname = branch_name.into();
        self.raw_url = None;
        self
    }

    #[must_use]
    pub const fn ssl_mode(mut self, mode: ScramDbSslMode) -> Self {
        self.ssl_mode = mode;
        self
    }

    /// Sets the maximum connection pool size used by [`crate::create_pool`].
    #[must_use]
    pub const fn max_pool_size(mut self, max_size: usize) -> Self {
        self.max_pool_size = Some(max_size);
        self
    }

    /// Sets the pool checkout wait timeout used by [`crate::create_pool`].
    #[must_use]
    pub const fn wait_timeout(mut self, timeout: Duration) -> Self {
        self.wait_timeout = Some(timeout);
        self
    }

    /// Sets the connection creation timeout used by [`crate::create_pool`].
    #[must_use]
    pub const fn create_timeout(mut self, timeout: Duration) -> Self {
        self.create_timeout = Some(timeout);
        self
    }

    /// Sets the connection recycle timeout used by [`crate::create_pool`].
    #[must_use]
    pub const fn recycle_timeout(mut self, timeout: Duration) -> Self {
        self.recycle_timeout = Some(timeout);
        self
    }

    /// Configures prepared statement cache capacity hint used by [`crate::create_pool`].
    /// Setting `0` clears pooled statement caches on connection recycle (recommended for
    /// PgBouncer transaction mode).
    #[must_use]
    pub const fn statement_cache_capacity(mut self, capacity: usize) -> Self {
        self.statement_cache_capacity = Some(capacity);
        self
    }

    /// Extracts the target database name from either the builder fields or a URL/keyword string.
    #[must_use]
    pub fn target_dbname(&self) -> Option<String> {
        let Some(ref raw) = self.raw_url else {
            return Some(self.dbname.clone());
        };
        if let Some(after_scheme) = raw
            .strip_prefix("postgresql://")
            .or_else(|| raw.strip_prefix("postgres://"))
        {
            let before_q = after_scheme.split('?').next().unwrap_or(after_scheme);
            if let Some((_, path)) = before_q.split_once('/') {
                let db = path.trim();
                if !db.is_empty() {
                    return Some(db.to_string());
                }
            }
            return None;
        }
        for token in raw.split_whitespace() {
            if let Some((k, v)) = token.split_once('=')
                && k.eq_ignore_ascii_case("dbname")
                && !v.is_empty()
            {
                return Some(v.to_string());
            }
        }
        None
    }

    /// Returns a cloned config pointing at `dbname` (preserving URL host/user/password/query options).
    #[must_use]
    pub fn with_dbname_override(&self, dbname: &str) -> Self {
        let mut out = self.clone();
        out.dbname = dbname.to_string();
        let Some(ref raw) = self.raw_url else {
            return out;
        };
        if let Some((scheme, after_scheme)) = raw
            .strip_prefix("postgresql://")
            .map(|r| ("postgresql://", r))
            .or_else(|| raw.strip_prefix("postgres://").map(|r| ("postgres://", r)))
        {
            let (before_q, query) = match after_scheme.split_once('?') {
                Some((b, q)) => (b, Some(q)),
                None => (after_scheme, None),
            };
            let authority = before_q.split_once('/').map_or(before_q, |(auth, _)| auth);
            let mut rebuilt = format!("{scheme}{authority}/{dbname}");
            if let Some(q) = query {
                rebuilt.push('?');
                rebuilt.push_str(q);
            }
            out.raw_url = Some(rebuilt);
            return out;
        }

        let mut tokens: Vec<String> = Vec::new();
        let mut replaced = false;
        for token in raw.split_whitespace() {
            if let Some((k, _)) = token.split_once('=')
                && k.eq_ignore_ascii_case("dbname")
            {
                tokens.push(format!("dbname={dbname}"));
                replaced = true;
                continue;
            }
            tokens.push(token.to_string());
        }
        if !replaced {
            tokens.push(format!("dbname={dbname}"));
        }
        out.raw_url = Some(tokens.join(" "));
        out
    }

    /// Builds a normalized `tokio-postgres` / libpq connection string.
    #[must_use]
    pub fn to_connection_string(&self) -> String {
        if let Some(ref raw) = self.raw_url {
            return raw.clone();
        }

        let mut parts = vec![
            format!("host={}", self.host),
            format!("port={}", self.port),
            format!("user={}", self.user),
            format!("dbname={}", self.dbname),
            format!("sslmode={}", self.ssl_mode.as_str()),
        ];

        if let Some(ref password) = self.password {
            parts.push(format!("password={password}"));
        }

        parts.join(" ")
    }
}
