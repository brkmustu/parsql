//! Integration tests for parsql-cli migration operations
//! Tests core functionality with real SQLite database

use parsql_cli::{config::Config, MigrateCommands, OutputFormat, commands::migrate};
use std::fs;
use std::path::Path;
use anyhow::Result;

// Import the migration handling function
mod common;
use common::{setup_test_env, create_test_migration, assert_migration_applied};

#[tokio::test]
async fn test_migration_lifecycle() -> Result<()> {
    let temp_dir = setup_test_env()?;
    let config = Config::default_with_directory(temp_dir.path().join("migrations").to_str().unwrap());
    let db_path = temp_dir.path().join("test.db");
    let database_url = format!("sqlite:{}", db_path.display());

    // Test 1: Create a migration
    create_test_migration(&config.migrations.directory, "create_users", "sql")?;
    
    // Verify migration file was created
    let migrations_dir = Path::new(&config.migrations.directory);
    let migration_files: Vec<_> = fs::read_dir(migrations_dir)?
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry.file_name().to_string_lossy().contains("create_users")
        })
        .collect();
    
    assert_eq!(migration_files.len(), 2, "Should create both up and down migration files");

    // Test 2: Run migrations
    let result = migrate::handle_command(
        MigrateCommands::Run {
            database_url: Some(database_url.clone()),
            dir: None,
            dry_run: false,
            target: None,
        },
        &database_url,
        &config,
        false,
    );
    
    assert!(result.is_ok(), "Migration run should succeed");

    // Test 3: Check status
    let result = migrate::handle_command(
        MigrateCommands::Status {
            database_url: Some(database_url.clone()),
            dir: None,
            detailed: true,
        },
        &database_url,
        &config,
        false,
    );
    
    assert!(result.is_ok(), "Status check should succeed");

    // Test 4: Verify migration was applied
    assert_migration_applied(&database_url, "users")?;

    Ok(())
}

#[tokio::test]
async fn test_rollback_functionality() -> Result<()> {
    let temp_dir = setup_test_env()?;
    let config = Config::default_with_directory(temp_dir.path().join("migrations").to_str().unwrap());
    let db_path = temp_dir.path().join("test.db");
    let database_url = format!("sqlite:{}", db_path.display());

    // Create and run initial migration
    create_test_migration(&config.migrations.directory, "create_posts", "sql")?;
    std::thread::sleep(std::time::Duration::from_millis(10)); // Ensure different timestamps
    
    // Run migrations
    migrate::handle_command(
        MigrateCommands::Run {
            database_url: Some(database_url.clone()),
            dir: None,
            dry_run: false,
            target: None,
        },
        &database_url,
        &config,
        false,
    )?;

    // Verify table exists
    assert_migration_applied(&database_url, "posts")?;

    // Create second migration
    std::thread::sleep(std::time::Duration::from_millis(10)); // Ensure different timestamps
    create_test_migration(&config.migrations.directory, "add_comments", "sql")?;
    
    // Run migrations
    migrate::handle_command(
        MigrateCommands::Run {
            database_url: Some(database_url.clone()),
            dir: None,
            dry_run: false,
            target: None,
        },
        &database_url,
        &config,
        false,
    )?;

    // Get the first migration version for rollback
    let first_version = get_first_migration_version(&config.migrations.directory)?;

    // Test rollback
    let result = migrate::handle_command(
        MigrateCommands::Rollback {
            to: first_version,
            database_url: Some(database_url.clone()),
            dir: None,
            dry_run: false,
        },
        &database_url,
        &config,
        false,
    );

    assert!(result.is_ok(), "Rollback should succeed");

    Ok(())
}

#[tokio::test]
async fn test_dry_run_mode() -> Result<()> {
    let temp_dir = setup_test_env()?;
    let config = Config::default_with_directory(temp_dir.path().join("migrations").to_str().unwrap());
    let db_path = temp_dir.path().join("test.db");
    let database_url = format!("sqlite:{}", db_path.display());

    // Create test migration
    create_test_migration(&config.migrations.directory, "create_categories", "sql")?;

    // Test dry run
    let result = migrate::handle_command(
        MigrateCommands::Run {
            database_url: Some(database_url.clone()),
            dir: None,
            dry_run: true,
            target: None,
        },
        &database_url,
        &config,
        false,
    );

    assert!(result.is_ok(), "Dry run should succeed");

    // Verify no actual changes were made (database file shouldn't exist)
    assert!(!db_path.exists(), "Dry run should not create database file");

    Ok(())
}

#[tokio::test]
async fn test_migration_validation() -> Result<()> {
    let temp_dir = setup_test_env()?;
    let config = Config::default_with_directory(temp_dir.path().join("migrations").to_str().unwrap());

    // Create test migrations
    create_test_migration(&config.migrations.directory, "migration_one", "sql")?;
    create_test_migration(&config.migrations.directory, "migration_two", "sql")?;

    // Test validation
    let result = migrate::handle_command(
        MigrateCommands::Validate {
            dir: None,
            check_gaps: true,
            verify_checksums: true,
            format: OutputFormat::Text,
        },
        "",
        &config,
        false,
    );

    assert!(result.is_ok(), "Validation should succeed");

    Ok(())
}

#[tokio::test]
async fn test_list_migrations() -> Result<()> {
    let temp_dir = setup_test_env()?;
    let config = Config::default_with_directory(temp_dir.path().join("migrations").to_str().unwrap());

    // Create test migrations
    create_test_migration(&config.migrations.directory, "list_test_one", "sql")?;
    create_test_migration(&config.migrations.directory, "list_test_two", "sql")?;

    // Test list command
    let result = migrate::handle_command(
        MigrateCommands::List {
            dir: None,
            pending: false,
            applied: false,
        },
        "",
        &config,
        false,
    );

    assert!(result.is_ok(), "List command should succeed");

    Ok(())
}

#[tokio::test]
async fn test_target_version_migration() -> Result<()> {
    let temp_dir = setup_test_env()?;
    let config = Config::default_with_directory(temp_dir.path().join("migrations").to_str().unwrap());
    let db_path = temp_dir.path().join("test.db");
    let database_url = format!("sqlite:{}", db_path.display());

    // Create multiple migrations
    create_test_migration(&config.migrations.directory, "first_migration", "sql")?;
    std::thread::sleep(std::time::Duration::from_millis(10)); // Ensure different timestamps
    create_test_migration(&config.migrations.directory, "second_migration", "sql")?;
    std::thread::sleep(std::time::Duration::from_millis(10));
    create_test_migration(&config.migrations.directory, "third_migration", "sql")?;

    // Get the first migration version
    let first_version = get_first_migration_version(&config.migrations.directory)?;

    // Run migrations up to the first version only
    let result = migrate::handle_command(
        MigrateCommands::Run {
            database_url: Some(database_url.clone()),
            dir: None,
            dry_run: false,
            target: Some(first_version),
        },
        &database_url,
        &config,
        false,
    );

    assert!(result.is_ok(), "Target version migration should succeed");

    Ok(())
}

fn get_first_migration_version(directory: &str) -> Result<i64> {
    let migrations_dir = Path::new(directory);
    let mut versions = Vec::new();

    for entry in fs::read_dir(migrations_dir)? {
        let entry = entry?;
        let file_name = entry.file_name().to_string_lossy().to_string();
        
        if file_name.ends_with(".up.sql") {
            let parts: Vec<&str> = file_name.splitn(2, '_').collect();
            if let Ok(version) = parts[0].parse::<i64>() {
                versions.push(version);
            }
        }
    }

    versions.sort();
    versions.first().copied()
        .ok_or_else(|| anyhow::anyhow!("No migrations found"))
}

#[tokio::test]
async fn test_lint_command_non_strict_and_strict() -> Result<()> {
    let temp_dir = setup_test_env()?;
    let migrations_dir = temp_dir.path().join("migrations");
    let config = Config::default_with_directory(migrations_dir.to_str().unwrap());

    fs::write(
        migrations_dir.join("1_create_items.up.sql"),
        "CREATE TABLE items (id BIGINT PRIMARY KEY, name TEXT NOT NULL);",
    )?;
    fs::write(
        migrations_dir.join("1_create_items.down.sql"),
        "DROP TABLE IF EXISTS items;",
    )?;

    migrate::handle_command(
        MigrateCommands::Lint {
            dialect: Some("postgres".to_string()),
            dir: None,
            since: None,
            file: None,
            strict: true,
            format: OutputFormat::Text,
        },
        "",
        &config,
        false,
    )?;

    fs::write(
        migrations_dir.join("2_drop_items.up.sql"),
        "DROP TABLE items;",
    )?;
    fs::write(
        migrations_dir.join("2_drop_items.down.sql"),
        "CREATE TABLE items (id BIGINT PRIMARY KEY);",
    )?;

    // Non-strict reports issues but exits Ok
    migrate::handle_command(
        MigrateCommands::Lint {
            dialect: Some("postgres".to_string()),
            dir: None,
            since: None,
            file: None,
            strict: false,
            format: OutputFormat::Text,
        },
        "",
        &config,
        false,
    )?;

    // Strict fails on error-severity DDL
    let strict_res = migrate::handle_command(
        MigrateCommands::Lint {
            dialect: Some("postgres".to_string()),
            dir: None,
            since: None,
            file: None,
            strict: true,
            format: OutputFormat::Text,
        },
        "",
        &config,
        false,
    );
    assert!(strict_res.is_err(), "Strict lint should fail on DROP TABLE");

    Ok(())
}

#[tokio::test]
async fn test_schema_command_text_and_json() -> Result<()> {
    let temp_dir = setup_test_env()?;
    let migrations_dir = temp_dir.path().join("migrations");
    let config = Config::default_with_directory(migrations_dir.to_str().unwrap());
    let db_path = temp_dir.path().join("schema.db");
    let database_url = format!("sqlite:{}", db_path.display());

    fs::write(
        migrations_dir.join("1_schema_setup.up.sql"),
        "CREATE TABLE accounts (id INTEGER PRIMARY KEY, email TEXT NOT NULL UNIQUE);
         CREATE TABLE orders (id INTEGER PRIMARY KEY, account_id INTEGER NOT NULL REFERENCES accounts(id));
         CREATE INDEX idx_orders_account ON orders(account_id);",
    )?;
    fs::write(
        migrations_dir.join("1_schema_setup.down.sql"),
        "DROP TABLE IF EXISTS orders; DROP TABLE IF EXISTS accounts;",
    )?;

    // Run migrations
    migrate::handle_command(
        MigrateCommands::Run {
            database_url: Some(database_url.clone()),
            dir: None,
            dry_run: false,
            target: None,
        },
        &database_url,
        &config,
        false,
    )?;

    parsql_cli::commands::schema::handle_command(&database_url, &config, false)?;
    parsql_cli::commands::schema::handle_command(&database_url, &config, true)?;

    Ok(())
}

#[tokio::test]
async fn test_multi_format_directory_execution() -> Result<()> {
    let temp_dir = setup_test_env()?;
    let migrations_dir = temp_dir.path().join("migrations");
    let config = Config::default_with_directory(migrations_dir.to_str().unwrap());
    let db_path = temp_dir.path().join("multi.db");
    let database_url = format!("sqlite:{}", db_path.display());

    // Parsql pair
    fs::write(
        migrations_dir.join("1_init.up.sql"),
        "CREATE TABLE mf_users (id INTEGER PRIMARY KEY);",
    )?;
    fs::write(
        migrations_dir.join("1_init.down.sql"),
        "DROP TABLE IF EXISTS mf_users;",
    )?;

    // SQLx single file with reversible marker
    fs::write(
        migrations_dir.join("2_add_posts.sql"),
        "-- migrate:up\nCREATE TABLE mf_posts (id INTEGER PRIMARY KEY);\n-- migrate:down\nDROP TABLE IF EXISTS mf_posts;\n",
    )?;

    // Diesel subdirectory
    let diesel_dir = migrations_dir.join("3_add_tags");
    fs::create_dir_all(&diesel_dir)?;
    fs::write(
        diesel_dir.join("up.sql"),
        "CREATE TABLE mf_tags (id INTEGER PRIMARY KEY);",
    )?;
    fs::write(diesel_dir.join("down.sql"), "DROP TABLE IF EXISTS mf_tags;")?;

    // Run migrations
    migrate::handle_command(
        MigrateCommands::Run {
            database_url: Some(database_url.clone()),
            dir: None,
            dry_run: false,
            target: None,
        },
        &database_url,
        &config,
        false,
    )?;

    assert_migration_applied(&database_url, "mf_users")?;
    assert_migration_applied(&database_url, "mf_posts")?;
    assert_migration_applied(&database_url, "mf_tags")?;

    migrate::handle_command(
        MigrateCommands::Status {
            database_url: Some(database_url),
            dir: None,
            detailed: true,
        },
        "",
        &config,
        false,
    )?;

    Ok(())
}

#[tokio::test]
async fn test_validate_detects_checksum_mismatch() -> Result<()> {
    let temp_dir = setup_test_env()?;
    let migrations_dir = temp_dir.path().join("migrations");
    let config = Config::default_with_directory(migrations_dir.to_str().unwrap());
    let db_path = temp_dir.path().join("checksum.db");
    let database_url = format!("sqlite:{}", db_path.display());

    let up_path = migrations_dir.join("1_create_alpha.up.sql");
    fs::write(&up_path, "CREATE TABLE alpha (id INTEGER PRIMARY KEY);")?;
    fs::write(
        migrations_dir.join("1_create_alpha.down.sql"),
        "DROP TABLE IF EXISTS alpha;",
    )?;

    // Run migrations
    migrate::handle_command(
        MigrateCommands::Run {
            database_url: Some(database_url.clone()),
            dir: None,
            dry_run: false,
            target: None,
        },
        &database_url,
        &config,
        false,
    )?;

    // Mutate applied migration file
    fs::write(
        &up_path,
        "CREATE TABLE alpha (id INTEGER PRIMARY KEY, extra TEXT);",
    )?;

    let validate_res = migrate::handle_command(
        MigrateCommands::Validate {
            dir: None,
            check_gaps: false,
            verify_checksums: true,
            format: OutputFormat::Text,
        },
        &database_url,
        &config,
        false,
    );
    assert!(
        validate_res.is_err(),
        "Validate must fail when applied migration checksum changes on disk"
    );

    Ok(())
}

#[tokio::test]
async fn test_lint_dir_since_scramdb_and_adopt_sqlx() -> Result<()> {
    let temp_dir = setup_test_env()?;
    let custom_dir = temp_dir.path().join("custom_migrations");
    fs::create_dir_all(&custom_dir)?;
    let empty_default = Config::default_with_directory(temp_dir.path().join("unused").to_str().unwrap());

    fs::write(
        custom_dir.join("1_baseline.sql"),
        "CREATE TABLE baseline (id BIGINT PRIMARY KEY);\nCREATE INDEX idx_base ON baseline(id);",
    )?;
    fs::write(
        custom_dir.join("2_scram_ok.up.sql"),
        "CREATE TABLE jobs (id BIGINT PRIMARY KEY); CREATE INDEX idx_jobs ON jobs(id);",
    )?;
    fs::write(
        custom_dir.join("2_scram_ok.down.sql"),
        "DROP TABLE IF EXISTS jobs;",
    )?;

    migrate::handle_command(
        MigrateCommands::Lint {
            dialect: Some("scramdb".to_string()),
            dir: Some(custom_dir.to_string_lossy().into_owned()),
            since: Some(2),
            file: None,
            strict: true,
            format: OutputFormat::Text,
        },
        "",
        &empty_default,
        false,
    )?;

    fs::write(
        custom_dir.join("3_bad_lock.up.sql"),
        "SELECT id FROM jobs FOR UPDATE SKIP LOCKED;",
    )?;
    let bad = migrate::handle_command(
        MigrateCommands::Lint {
            dialect: Some("scramdb".to_string()),
            dir: Some(custom_dir.to_string_lossy().into_owned()),
            since: Some(3),
            file: None,
            strict: true,
            format: OutputFormat::Text,
        },
        "",
        &empty_default,
        false,
    );
    assert!(bad.is_err());

    let db_path = temp_dir.path().join("cli_adopt.db");
    let database_url = format!("sqlite:{}", db_path.display());
    migrate::handle_command(
        MigrateCommands::AdoptSqlx {
            database_url: Some(database_url.clone()),
            dir: Some(custom_dir.to_string_lossy().into_owned()),
            dry_run: true,
        },
        &database_url,
        &empty_default,
        false,
    )?;

    Ok(())
}