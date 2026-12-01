//! Asynchronous ScramDB connection and optional deadpool pool builders (`rustls` + `NoTls`).

use crate::config::{normalize_scramdb_url, ScramDbConfig, ScramDbSslMode};
use parsql_core::error::{ParsqlError, Result};
use tokio_postgres::{Client, NoTls};

pub(crate) fn map_pg_err(err: tokio_postgres::Error) -> ParsqlError {
    if let Some(db) = err.as_db_error() {
        ParsqlError::from_pg_sqlstate(db.code().code(), db.constraint(), err.to_string())
    } else {
        ParsqlError::Database(err.to_string())
    }
}

#[cfg(feature = "tls")]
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

async fn connect_no_tls(conn_str: &str) -> Result<Client> {
    let (client, connection) = tokio_postgres::connect(conn_str, NoTls)
        .await
        .map_err(map_pg_err)?;
    tokio::spawn(async move {
        let _ = connection.await;
    });
    Ok(client)
}

#[cfg(feature = "tls")]
async fn connect_tls(conn_str: &str) -> Result<Client> {
    let tls = build_rustls_connector();
    let (client, connection) = tokio_postgres::connect(conn_str, tls)
        .await
        .map_err(map_pg_err)?;
    tokio::spawn(async move {
        let _ = connection.await;
    });
    Ok(client)
}

/// Connects to a ScramDB instance using [`ScramDbConfig`] over the PostgreSQL v3 wire protocol.
pub async fn connect(config: &ScramDbConfig) -> Result<Client> {
    let conn_str = config.to_connection_string();
    match config.ssl_mode {
        ScramDbSslMode::Disable => connect_no_tls(&conn_str).await,
        ScramDbSslMode::Prefer => {
            #[cfg(feature = "tls")]
            {
                if let Ok(client) = connect_tls(&conn_str).await {
                    return Ok(client);
                }
            }
            connect_no_tls(&conn_str).await
        }
        ScramDbSslMode::Require | ScramDbSslMode::VerifyCa | ScramDbSslMode::VerifyFull => {
            #[cfg(feature = "tls")]
            {
                connect_tls(&conn_str).await
            }
            #[cfg(not(feature = "tls"))]
            {
                Err(ParsqlError::Database(
                    "TLS sslmode requested, but parsql-scramdb was compiled without the 'tls' feature"
                        .to_string(),
                ))
            }
        }
    }
}

/// Connects directly using a `scramdb://`, `postgresql://`, or libpq connection string.
pub async fn connect_url(url: &str) -> Result<Client> {
    let cfg = ScramDbConfig::from_url(normalize_scramdb_url(url));
    connect(&cfg).await
}

/// Ensures the target database configured in `config` exists, creating it if missing.
///
/// Connects to the default `"scramdb"` maintenance catalog first (falling back to `"postgres"`
/// when needed) unless the target database is already `"scramdb"` or `"postgres"`.
/// Returns `Ok(true)` if the database was created, or `Ok(false)` if it already existed.
pub async fn ensure_database(config: &ScramDbConfig) -> Result<bool> {
    let Some(target) = config.target_dbname() else {
        return Ok(false);
    };
    if target == "scramdb" || target == "postgres" {
        return Ok(false);
    }
    match ensure_database_with_maintenance_db(config, "scramdb").await {
        Ok(created) => Ok(created),
        Err(first_err) => {
            if let Ok(created) = ensure_database_with_maintenance_db(config, "postgres").await {
                Ok(created)
            } else {
                Err(first_err)
            }
        }
    }
}

/// Ensures the target database configured in `config` exists, using `maintenance_db` for the
/// catalog lookup (`SELECT EXISTS(SELECT 1 FROM pg_database WHERE datname = $1)`) and creation.
///
/// Returns `Ok(true)` if the database was created, or `Ok(false)` if it already existed.
pub async fn ensure_database_with_maintenance_db(
    config: &ScramDbConfig,
    maintenance_db: &str,
) -> Result<bool> {
    let Some(target) = config.target_dbname() else {
        return Ok(false);
    };
    parsql_core::dialect::validate_identifier(&target)?;
    let quoted_target = format!("\"{target}\"");
    if target == maintenance_db {
        return Ok(false);
    }
    let maint_cfg = config.with_dbname_override(maintenance_db);
    let client = connect(&maint_cfg).await?;
    let row = client
        .query_one(
            "SELECT EXISTS(SELECT 1 FROM pg_database WHERE datname = $1)",
            &[&target],
        )
        .await
        .map_err(map_pg_err)?;
    let exists: bool = row.get(0);
    if exists {
        return Ok(false);
    }
    let create_sql = format!("CREATE DATABASE {quoted_target}");
    client
        .batch_execute(&create_sql)
        .await
        .map_err(map_pg_err)?;
    Ok(true)
}

#[cfg(feature = "pool")]
fn build_configured_pool(
    config: &ScramDbConfig,
    mgr: deadpool_postgres::Manager,
) -> Result<deadpool_postgres::Pool> {
    use deadpool_postgres::{Pool, Runtime, Timeouts};

    let mut builder = Pool::builder(mgr);
    if let Some(max_size) = config.max_pool_size {
        builder = builder.max_size(max_size);
    }
    if config.wait_timeout.is_some()
        || config.create_timeout.is_some()
        || config.recycle_timeout.is_some()
    {
        builder = builder.runtime(Runtime::Tokio1).timeouts(Timeouts {
            wait: config.wait_timeout,
            create: config.create_timeout,
            recycle: config.recycle_timeout,
        });
    }
    if config.statement_cache_capacity == Some(0) {
        builder = builder.post_recycle(deadpool_postgres::Hook::sync_fn(
            |obj: &mut deadpool_postgres::ClientWrapper, _| {
                obj.statement_cache.clear();
                Ok(())
            },
        ));
    }
    builder
        .build()
        .map_err(|e| ParsqlError::ConnectionPool(e.to_string()))
}

/// Creates a `deadpool_postgres::Pool` targeting a ScramDB endpoint.
#[cfg(feature = "pool")]
pub fn create_pool(config: &ScramDbConfig) -> Result<deadpool_postgres::Pool> {
    use deadpool_postgres::{Manager, ManagerConfig, RecyclingMethod};
    use std::str::FromStr;

    let conn_str = config.to_connection_string();
    let pg_cfg = tokio_postgres::Config::from_str(&conn_str)
        .map_err(|e| ParsqlError::ConnectionPool(e.to_string()))?;
    let mgr_cfg = ManagerConfig {
        recycling_method: RecyclingMethod::Fast,
    };

    match config.ssl_mode {
        ScramDbSslMode::Disable => {
            let mgr = Manager::from_config(pg_cfg, NoTls, mgr_cfg);
            build_configured_pool(config, mgr)
        }
        ScramDbSslMode::Prefer
        | ScramDbSslMode::Require
        | ScramDbSslMode::VerifyCa
        | ScramDbSslMode::VerifyFull => {
            #[cfg(feature = "tls")]
            {
                let mgr = Manager::from_config(pg_cfg, build_rustls_connector(), mgr_cfg);
                build_configured_pool(config, mgr)
            }
            #[cfg(not(feature = "tls"))]
            {
                if config.ssl_mode == ScramDbSslMode::Prefer {
                    let mgr = Manager::from_config(pg_cfg, NoTls, mgr_cfg);
                    build_configured_pool(config, mgr)
                } else {
                    Err(ParsqlError::ConnectionPool(
                        "TLS sslmode requested, but parsql-scramdb was compiled without the 'tls' feature"
                            .to_string(),
                    ))
                }
            }
        }
    }
}
