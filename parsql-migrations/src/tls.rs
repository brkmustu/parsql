//! `PostgreSQL` connection helpers with `rustls` TLS and `sslmode` parsing.

#[cfg(any(feature = "postgres", feature = "tokio-postgres"))]
use crate::error::{MigrationError, Result};
use std::borrow::Cow;

/// Rewrites `scramdb://` connection URIs to `postgresql://` for wire-protocol drivers.
#[must_use]
pub fn normalize_postgres_url(url: &str) -> Cow<'_, str> {
    if let Some(rest) = url.strip_prefix("scramdb://") {
        Cow::Owned(format!("postgresql://{rest}"))
    } else {
        Cow::Borrowed(url)
    }
}

/// Parsed `PostgreSQL` `sslmode` option from a connection URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SslMode {
    /// Never use TLS (`sslmode=disable`).
    Disable,
    /// Try TLS first and fall back to plaintext on connection/handshake failure (`sslmode=prefer`).
    Prefer,
    /// Require TLS (`sslmode=require`).
    Require,
    /// Require TLS and verify CA (`sslmode=verify-ca`).
    VerifyCa,
    /// Require TLS and verify CA + hostname (`sslmode=verify-full`).
    VerifyFull,
}

/// Parses `sslmode=...` from a `PostgreSQL` URL or libpq keyword string (defaults to [`SslMode::Prefer`]).
#[must_use]
pub fn parse_ssl_mode(url: &str) -> SslMode {
    let query_part = url.split_once('?').map_or("", |(_, q)| q);
    for pair in query_part.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k.eq_ignore_ascii_case("sslmode")
        {
            return match v.to_ascii_lowercase().as_str() {
                "disable" => SslMode::Disable,
                "require" => SslMode::Require,
                "verify-ca" => SslMode::VerifyCa,
                "verify-full" => SslMode::VerifyFull,
                _ => SslMode::Prefer,
            };
        }
    }
    for token in url.split_whitespace() {
        if let Some((k, v)) = token.split_once('=')
            && k.eq_ignore_ascii_case("sslmode")
        {
            return match v.to_ascii_lowercase().as_str() {
                "disable" => SslMode::Disable,
                "require" => SslMode::Require,
                "verify-ca" => SslMode::VerifyCa,
                "verify-full" => SslMode::VerifyFull,
                _ => SslMode::Prefer,
            };
        }
    }
    SslMode::Prefer
}

#[cfg(all(feature = "tls", any(feature = "postgres", feature = "tokio-postgres")))]
fn build_rustls_connector() -> tokio_postgres_rustls::MakeRustlsConnect {
    let mut root_store = rustls::RootCertStore::empty();
    root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("default TLS protocol versions are valid")
        .with_root_certificates(root_store)
        .with_no_client_auth();
    tokio_postgres_rustls::MakeRustlsConnect::new(config)
}

/// Connects synchronously to `PostgreSQL` respecting `sslmode` (`disable`, `prefer`, `require`, `verify-ca`, `verify-full`).
///
/// # Errors
/// Returns an error if the connection fails or if TLS is required without the `tls` feature enabled.
#[cfg(feature = "postgres")]
pub fn connect_postgres_sync(url: &str) -> Result<postgres::Client> {
    let normalized = normalize_postgres_url(url);
    let url = normalized.as_ref();
    let mode = parse_ssl_mode(url);
    match mode {
        SslMode::Disable => {
            postgres::Client::connect(url, postgres::NoTls)
                .map_err(|e| MigrationError::database(e.to_string()))
        }
        SslMode::Prefer => {
            #[cfg(feature = "tls")]
            {
                let tls = build_rustls_connector();
                if let Ok(client) = postgres::Client::connect(url, tls) {
                    return Ok(client);
                }
            }
            postgres::Client::connect(url, postgres::NoTls)
                .map_err(|e| MigrationError::database(e.to_string()))
        }
        SslMode::Require | SslMode::VerifyCa | SslMode::VerifyFull => {
            #[cfg(feature = "tls")]
            {
                let tls = build_rustls_connector();
                postgres::Client::connect(url, tls)
                    .map_err(|e| MigrationError::database(e.to_string()))
            }
            #[cfg(not(feature = "tls"))]
            {
                Err(MigrationError::Custom(
                    "TLS sslmode requested, but parsql-migrations was compiled without the 'tls' feature"
                        .to_string(),
                ))
            }
        }
    }
}

/// Connects asynchronously to `PostgreSQL` respecting `sslmode`.
///
/// # Errors
/// Returns an error if the connection fails or if TLS is required without the `tls` feature enabled.
#[cfg(feature = "tokio-postgres")]
pub async fn connect_postgres_async(url: &str) -> Result<tokio_postgres::Client> {
    let normalized = normalize_postgres_url(url);
    let url = normalized.as_ref();
    let mode = parse_ssl_mode(url);
    match mode {
        SslMode::Disable => {
            let (client, connection) = tokio_postgres::connect(url, tokio_postgres::NoTls)
                .await
                .map_err(|e| MigrationError::database(e.to_string()))?;
            tokio::spawn(async move {
                let _ = connection.await;
            });
            Ok(client)
        }
        SslMode::Prefer => {
            #[cfg(feature = "tls")]
            {
                let tls = build_rustls_connector();
                if let Ok((client, connection)) = tokio_postgres::connect(url, tls).await {
                    tokio::spawn(async move {
                        let _ = connection.await;
                    });
                    return Ok(client);
                }
            }
            let (client, connection) = tokio_postgres::connect(url, tokio_postgres::NoTls)
                .await
                .map_err(|e| MigrationError::database(e.to_string()))?;
            tokio::spawn(async move {
                let _ = connection.await;
            });
            Ok(client)
        }
        SslMode::Require | SslMode::VerifyCa | SslMode::VerifyFull => {
            #[cfg(feature = "tls")]
            {
                let tls = build_rustls_connector();
                let (client, connection) = tokio_postgres::connect(url, tls)
                    .await
                    .map_err(|e| MigrationError::database(e.to_string()))?;
                tokio::spawn(async move {
                    let _ = connection.await;
                });
                Ok(client)
            }
            #[cfg(not(feature = "tls"))]
            {
                Err(MigrationError::Custom(
                    "TLS sslmode requested, but parsql-migrations was compiled without the 'tls' feature"
                        .to_string(),
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_ssl_mode() {
        assert_eq!(parse_ssl_mode("postgresql://localhost/db"), SslMode::Prefer);
        assert_eq!(
            parse_ssl_mode("postgresql://localhost/db?sslmode=disable"),
            SslMode::Disable
        );
        assert_eq!(
            parse_ssl_mode("postgresql://localhost/db?sslmode=require"),
            SslMode::Require
        );
        assert_eq!(
            parse_ssl_mode("postgresql://localhost/db?sslmode=verify-full"),
            SslMode::VerifyFull
        );
        assert_eq!(
            parse_ssl_mode("host=localhost dbname=app sslmode=verify-ca"),
            SslMode::VerifyCa
        );
        assert_eq!(
            normalize_postgres_url("scramdb://scramdb@localhost:5432/app"),
            "postgresql://scramdb@localhost:5432/app"
        );
        assert_eq!(
            normalize_postgres_url("postgresql://localhost/app"),
            "postgresql://localhost/app"
        );
    }
}
