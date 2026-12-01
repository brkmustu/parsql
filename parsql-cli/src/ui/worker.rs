//! Non-blocking background worker for TUI database and filesystem operations.

use parsql_migrations::{
    CreatedMigrationFiles, DatabaseSchema, DetailedMigrationStatus, EngineRunOutcome, LintDialect,
    LintReport, Migration, MigrationConfig, MigrationEngine, SqlFileMigration, lint_migration,
};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

/// Requests dispatched from the TUI event loop to the background worker thread.
pub enum WorkerRequest {
    LoadStatus {
        migrations_dir: String,
        migration_config: MigrationConfig,
        database_url: Option<String>,
        dialect: LintDialect,
    },
    RunMigrations {
        migrations_dir: String,
        migration_config: MigrationConfig,
        database_url: String,
        target: Option<i64>,
        dry_run: bool,
    },
    Rollback {
        migrations_dir: String,
        migration_config: MigrationConfig,
        database_url: String,
        target: i64,
        dry_run: bool,
    },
    LintAll {
        migrations_dir: String,
        migration_config: MigrationConfig,
        dialect: LintDialect,
    },
    IntrospectSchema {
        migrations_dir: String,
        migration_config: MigrationConfig,
        database_url: String,
    },
    TestConnection {
        database_url: String,
    },
    CreateMigration {
        migrations_dir: String,
        migration_config: MigrationConfig,
        name: String,
        migration_type: String,
    },
}

/// Responses sent back to the TUI event loop.
pub enum WorkerResponse {
    StatusLoaded {
        statuses: Vec<DetailedMigrationStatus>,
        connected_url: Option<String>,
        lint_results: Vec<(SqlFileMigration, LintReport)>,
        dialect: LintDialect,
        connection_error: Option<String>,
    },
    RunFinished {
        outcome: EngineRunOutcome,
    },
    RollbackFinished {
        outcome: EngineRunOutcome,
    },
    LintFinished {
        results: Vec<(SqlFileMigration, LintReport)>,
        dialect: LintDialect,
    },
    SchemaLoaded {
        schema: DatabaseSchema,
    },
    ConnectionTested {
        url: String,
        info: String,
    },
    MigrationCreated {
        created: CreatedMigrationFiles,
    },
    Error {
        operation: &'static str,
        message: String,
    },
}

/// Handle to the background worker thread.
pub struct MigrationWorker {
    tx: Sender<WorkerRequest>,
    rx: Receiver<WorkerResponse>,
}

impl MigrationWorker {
    /// Spawns the background worker thread.
    #[must_use]
    pub fn spawn() -> Self {
        let (req_tx, req_rx) = mpsc::channel::<WorkerRequest>();
        let (res_tx, res_rx) = mpsc::channel::<WorkerResponse>();

        thread::spawn(move || {
            while let Ok(request) = req_rx.recv() {
                let response = handle_request(request);
                if res_tx.send(response).is_err() {
                    break;
                }
            }
        });

        Self {
            tx: req_tx,
            rx: res_rx,
        }
    }

    /// Sends a request to the worker thread.
    pub fn send(&self, request: WorkerRequest) -> bool {
        self.tx.send(request).is_ok()
    }

    /// Polls for a completed response without blocking.
    pub fn try_recv(&self) -> Option<WorkerResponse> {
        self.rx.try_recv().ok()
    }
}

fn handle_request(request: WorkerRequest) -> WorkerResponse {
    match request {
        WorkerRequest::LoadStatus {
            migrations_dir,
            migration_config,
            database_url,
            dialect,
        } => load_status_or_disk(&migrations_dir, migration_config, database_url, dialect),

        WorkerRequest::RunMigrations {
            migrations_dir,
            migration_config,
            database_url,
            target,
            dry_run,
        } => {
            let engine = MigrationEngine::new(migrations_dir, migration_config);
            match engine.run(&database_url, target, dry_run) {
                Ok(outcome) => WorkerResponse::RunFinished { outcome },
                Err(err) => WorkerResponse::Error {
                    operation: "run migrations",
                    message: err.to_string(),
                },
            }
        }

        WorkerRequest::Rollback {
            migrations_dir,
            migration_config,
            database_url,
            target,
            dry_run,
        } => {
            let engine = MigrationEngine::new(migrations_dir, migration_config);
            match engine.rollback(&database_url, target, dry_run) {
                Ok(outcome) => WorkerResponse::RollbackFinished { outcome },
                Err(err) => WorkerResponse::Error {
                    operation: "rollback",
                    message: err.to_string(),
                },
            }
        }

        WorkerRequest::LintAll {
            migrations_dir,
            migration_config,
            dialect,
        } => {
            let engine = MigrationEngine::new(migrations_dir, migration_config);
            match engine.lint_all(dialect) {
                Ok(results) => WorkerResponse::LintFinished { results, dialect },
                Err(err) => WorkerResponse::Error {
                    operation: "lint migrations",
                    message: err.to_string(),
                },
            }
        }

        WorkerRequest::IntrospectSchema {
            migrations_dir,
            migration_config,
            database_url,
        } => {
            let engine = MigrationEngine::new(migrations_dir, migration_config);
            match engine.introspect(&database_url) {
                Ok(schema) => WorkerResponse::SchemaLoaded { schema },
                Err(err) => WorkerResponse::Error {
                    operation: "introspect schema",
                    message: err.to_string(),
                },
            }
        }

        WorkerRequest::TestConnection { database_url } => {
            match MigrationEngine::test_connection(&database_url) {
                Ok(info) => WorkerResponse::ConnectionTested {
                    url: database_url,
                    info,
                },
                Err(err) => WorkerResponse::Error {
                    operation: "connect",
                    message: err.to_string(),
                },
            }
        }

        WorkerRequest::CreateMigration {
            migrations_dir,
            migration_config,
            name,
            migration_type,
        } => {
            let engine = MigrationEngine::new(migrations_dir, migration_config);
            let res = match migration_type.as_str() {
                "rust" => engine.create_rust_migration(&name),
                _ => engine.create_sql_migration(&name),
            };
            match res {
                Ok(created) => WorkerResponse::MigrationCreated { created },
                Err(err) => WorkerResponse::Error {
                    operation: "create migration",
                    message: err.to_string(),
                },
            }
        }
    }
}

fn load_status_or_disk(
    migrations_dir: &str,
    migration_config: MigrationConfig,
    database_url: Option<String>,
    dialect: LintDialect,
) -> WorkerResponse {
    let engine = MigrationEngine::new(migrations_dir, migration_config);

    let lint_results = match engine.lint_all(dialect) {
        Ok(res) => res,
        Err(err) => {
            return WorkerResponse::Error {
                operation: "load migrations",
                message: err.to_string(),
            }
        }
    };

    if let Some(ref url) = database_url {
        match engine.status(url) {
            Ok(statuses) => {
                return WorkerResponse::StatusLoaded {
                    statuses,
                    connected_url: Some(url.clone()),
                    lint_results,
                    dialect,
                    connection_error: None,
                };
            }
            Err(err) => {
                // Still show local disk migrations even if live DB fails
                let disk_statuses = map_disk_statuses(&lint_results);
                return WorkerResponse::StatusLoaded {
                    statuses: disk_statuses,
                    connected_url: None,
                    lint_results,
                    dialect,
                    connection_error: Some(err.to_string()),
                };
            }
        }
    }

    let statuses = map_disk_statuses(&lint_results);
    WorkerResponse::StatusLoaded {
        statuses,
        connected_url: None,
        lint_results,
        dialect,
        connection_error: None,
    }
}

fn map_disk_statuses(lint_results: &[(SqlFileMigration, LintReport)]) -> Vec<DetailedMigrationStatus> {
    lint_results
        .iter()
        .map(|(mig, lint)| DetailedMigrationStatus {
            version: mig.version,
            name: mig.name.clone(),
            format: mig.format,
            applied: false,
            applied_at: None,
            execution_time_ms: None,
            local_checksum: mig.checksum(),
            stored_checksum: None,
            checksum_matches: None,
            up_sql: mig.up_sql.clone(),
            down_sql: mig.down_sql.clone(),
            lint: if lint.issues.is_empty() {
                lint_migration(mig, LintDialect::Generic)
            } else {
                lint.clone()
            },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn load_status_or_disk_surfaces_offline_migrations_when_db_fails() {
        let dir = TempDir::new().unwrap();
        let mig_dir = dir.path().join("migrations");
        fs::create_dir_all(&mig_dir).unwrap();
        fs::write(
            mig_dir.join("001_create_items.up.sql"),
            "CREATE TABLE items (id INTEGER PRIMARY KEY);",
        )
        .unwrap();

        let corrupt_db = dir.path().join("corrupt.db");
        fs::write(&corrupt_db, b"not a sqlite db").unwrap();
        let bad_url = format!("sqlite:{}", corrupt_db.display());

        let resp = load_status_or_disk(
            mig_dir.to_str().unwrap(),
            MigrationConfig::default(),
            Some(bad_url),
            LintDialect::Sqlite,
        );

        match resp {
            WorkerResponse::StatusLoaded {
                statuses,
                connected_url,
                connection_error,
                ..
            } => {
                assert!(connected_url.is_none());
                assert!(connection_error.is_some());
                assert_eq!(statuses.len(), 1);
                assert_eq!(statuses[0].version, 1);
                assert_eq!(statuses[0].name, "create_items");
            }
            _ => panic!("Expected StatusLoaded fallback with connection_error"),
        }
    }
}
