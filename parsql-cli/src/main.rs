//! Parsql CLI - Command-line interface for parsql database toolkit.

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use colored::Colorize;
use parsql_cli::{commands, config, ui, MigrateCommands, OutputFormat, SchemaCommands};

/// Parsql database toolkit CLI.
#[derive(Parser)]
#[command(
    name = "parsql",
    version,
    author,
    about = "Type-safe SQL toolkit for Rust",
    long_about = None
)]
struct Cli {
    /// Database URL (can also be set via DATABASE_URL env var)
    #[arg(long, env = "DATABASE_URL", global = true)]
    database_url: Option<String>,

    /// Configuration file path
    #[arg(long, default_value = "parsql.toml", global = true)]
    config: String,

    /// Named configuration profile from parsql.toml (e.g. dev, staging, prod)
    #[arg(long, env = "PARSQL_PROFILE", global = true)]
    profile: Option<String>,

    /// Enable verbose output
    #[arg(short, long, global = true)]
    verbose: bool,

    /// Launch interactive TUI mode
    #[arg(short, long)]
    interactive: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Database migration commands
    #[command(alias = "m")]
    Migrate {
        #[command(subcommand)]
        action: MigrateCommands,
    },

    /// Introspect live database schema (tables, columns, indexes, foreign keys)
    Schema {
        #[command(subcommand)]
        action: Option<SchemaCommands>,

        /// Target database URL (overrides global --database-url)
        #[arg(long)]
        database_url: Option<String>,

        /// Output schema in JSON format
        #[arg(long)]
        json: bool,
    },

    /// Start the Model Context Protocol (MCP) stdio server for AI coding agents
    Mcp {
        /// Optional default database URL (overrides global --database-url)
        #[arg(long)]
        database_url: Option<String>,

        /// Enable mutating migration_apply tool (read-only + local file creation by default)
        #[arg(long)]
        allow_migrate: bool,

        /// Allow per-call database_url overrides in MCP tool arguments
        #[arg(long)]
        allow_url_override: bool,

        /// Allow EXPLAIN ANALYZE execution in explain_query MCP tool
        #[arg(long)]
        allow_analyze: bool,
    },

    /// Print parsql CLI version information
    Version {
        /// Output version metadata as JSON
        #[arg(long)]
        json: bool,
    },

    /// Initialize a new parsql project
    Init {
        /// Project name
        #[arg(default_value = ".")]
        path: String,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    let is_mcp = matches!(cli.command, Some(Commands::Mcp { .. }));
    let is_json = matches!(
        cli.command,
        Some(Commands::Version { json: true })
            | Some(Commands::Schema {
                action: None,
                json: true,
                ..
            })
            | Some(Commands::Schema {
                action: Some(SchemaCommands::Check {
                    format: OutputFormat::Json,
                    ..
                }),
                ..
            })
            | Some(Commands::Migrate {
                action: MigrateCommands::Lint {
                    format: OutputFormat::Json,
                    ..
                } | MigrateCommands::Validate {
                    format: OutputFormat::Json,
                    ..
                },
            })
    );

    colored::control::set_override(!is_json);

    if let Some(Commands::Version { json }) = cli.command {
        print_version(json);
        return Ok(());
    }

    let mut config = config::load_config(&cli.config)?;
    if let Some(ref profile_name) = cli.profile {
        config.apply_profile(profile_name)?;
    }

    if cli.verbose && !is_mcp && !is_json {
        println!(
            "{}",
            format!("Parsql CLI v{}", env!("CARGO_PKG_VERSION"))
                .bright_blue()
                .bold()
        );
        if let Some(ref active) = config.active_profile {
            println!("Profile: {}", active.cyan());
        }
        println!("{}", "================".bright_blue());
    }

    if cli.interactive || cli.command.is_none() {
        let database_url = cli.database_url.or_else(|| config.database_url.clone());
        return ui::run_tui(database_url, config, cli.verbose);
    }

    match cli.command.expect("checked is_some above") {
        Commands::Migrate { action } => {
            let cmd_url = match &action {
                MigrateCommands::Run { database_url, .. }
                | MigrateCommands::Rollback { database_url, .. }
                | MigrateCommands::Status { database_url, .. }
                | MigrateCommands::AdoptSqlx { database_url, .. } => database_url.clone(),
                _ => None,
            };

            let needs_db = matches!(
                action,
                MigrateCommands::Run { .. }
                    | MigrateCommands::Rollback { .. }
                    | MigrateCommands::Status { .. }
                    | MigrateCommands::AdoptSqlx { .. }
            );

            let resolved_url = cmd_url
                .or(cli.database_url)
                .or_else(|| config.database_url.clone());

            let database_url = if needs_db {
                resolved_url.context(
                    "Database URL not provided. Use --database-url, --profile, or set DATABASE_URL env var",
                )?
            } else {
                resolved_url.unwrap_or_default()
            };

            commands::migrate::handle_command(action, &database_url, &config, cli.verbose)?;
        }

        Commands::Schema {
            action,
            database_url,
            json,
        } => {
            let cmd_url = match &action {
                Some(SchemaCommands::Dump { database_url, .. })
                | Some(SchemaCommands::Check { database_url, .. }) => database_url.clone(),
                None => None,
            };
            let resolve_live_url = || -> Result<String> {
                cmd_url
                    .clone()
                    .or_else(|| database_url.clone())
                    .or_else(|| cli.database_url.clone())
                    .or_else(|| config.database_url.clone())
                    .context(
                        "Database URL not provided. Use --database-url, --profile, or set DATABASE_URL env var",
                    )
            };

            match action {
                None => {
                    let resolved_url = resolve_live_url()?;
                    commands::schema::handle_command(&resolved_url, &config, json)?;
                }
                Some(SchemaCommands::Dump {
                    output,
                    from_migrations,
                    dialect,
                    ..
                }) => {
                    let source = if let Some(path) = from_migrations {
                        commands::schema::SchemaSource::Migrations { path, dialect }
                    } else {
                        commands::schema::SchemaSource::Live(resolve_live_url()?)
                    };
                    commands::schema::handle_dump_from(&source, &config, &output)?;
                }
                Some(SchemaCommands::Check {
                    file,
                    from_migrations,
                    dialect,
                    format,
                    ..
                }) => {
                    let source = if let Some(path) = from_migrations {
                        commands::schema::SchemaSource::Migrations { path, dialect }
                    } else {
                        match resolve_live_url() {
                            Ok(url) => commands::schema::SchemaSource::Live(url),
                            Err(err) => {
                                if format == OutputFormat::Json {
                                    let report = parsql_cli::JsonReport::new(
                                        "schema check",
                                        false,
                                        vec![parsql_cli::JsonDiagnostic {
                                            code: "SCHEMA_MISSING_URL".to_string(),
                                            severity: "error",
                                            file: Some(parsql_cli::normalize_path_str(
                                                std::path::Path::new(&file),
                                            )),
                                            line: None,
                                            message: err.to_string(),
                                        }],
                                    );
                                    println!("{}", serde_json::to_string(&report)?);
                                }
                                return Err(err);
                            }
                        }
                    };
                    commands::schema::handle_check_from(&source, &config, &file, format)?;
                }
            }
        }

        Commands::Mcp {
            database_url,
            allow_migrate,
            allow_url_override,
            allow_analyze,
        } => {
            let resolved_url = database_url
                .or(cli.database_url)
                .or_else(|| config.database_url.clone());

            let mcp_cfg = parsql_mcp::McpServerConfig {
                migrations_dir: std::path::PathBuf::from(&config.migrations.directory),
                migration_config: config.to_parsql_migration_config(),
                database_url: resolved_url,
                active_profile: config.active_profile.clone(),
                allow_migrate,
                allow_url_override,
                allow_analyze,
                verbose: cli.verbose,
            };

            parsql_mcp::run_stdio(mcp_cfg)?;
        }

        Commands::Version { json } => {
            print_version(json);
        }

        Commands::Init { path } => {
            init_project(&path)?;
        }
    }

    Ok(())
}

fn print_version(json: bool) {
    if json {
        println!(
            "{}",
            serde_json::json!({
                "tool": "parsql",
                "version": env!("CARGO_PKG_VERSION"),
            })
        );
    } else {
        println!("parsql {}", env!("CARGO_PKG_VERSION"));
    }
}

fn init_project(path: &str) -> Result<()> {
    use std::fs;
    use std::path::Path;

    let project_path = Path::new(path);

    let migrations_dir = project_path.join("migrations");
    fs::create_dir_all(&migrations_dir).context("Failed to create migrations directory")?;

    let config_path = project_path.join("parsql.toml");
    if !config_path.exists() {
        let default_config = r#"# Parsql configuration file

[migrations]
# Directory containing migration files
directory = "migrations"

# Table name for tracking migrations
table_name = "parsql_migrations"

# Run each migration in a transaction
transaction_per_migration = true

# Allow out-of-order migrations
allow_out_of_order = false

# Verify checksums of applied migrations
verify_checksums = true

# Database connection settings (optional, can use DATABASE_URL instead)
# [database]
# url = "postgresql://user:password@localhost/dbname"

# Environment profiles (activate with --profile dev or PARSQL_PROFILE=dev)
# [profiles.dev]
# database_url = "sqlite:dev.db"
#
# [profiles.prod]
# database_url = "postgresql://user:password@prod-host/dbname?sslmode=verify-full"
"#;

        fs::write(&config_path, default_config).context("Failed to create parsql.toml")?;
        println!("{} Created parsql.toml", "✓".green().bold());
    }

    let gitignore_path = project_path.join(".gitignore");
    if !gitignore_path.exists() {
        fs::write(&gitignore_path, "target/\n*.db\n*.db-journal\n")
            .context("Failed to create .gitignore")?;
        println!("{} Created .gitignore", "✓".green().bold());
    }

    let readme_path = project_path.join("README.md");
    if !readme_path.exists() {
        let readme_content = r#"# Parsql Project

This project uses [parsql](https://github.com/brkmustu/parsql) for database management.

## Getting Started

1. Set your database URL:
   ```bash
   export DATABASE_URL="postgresql://user:password@localhost/dbname"
   # or
   export DATABASE_URL="sqlite:database.db"
   ```

2. Create a new migration:
   ```bash
   parsql migrate create create_users_table
   ```

3. Lint migrations:
   ```bash
   parsql migrate lint --strict
   ```

4. Run migrations & inspect schema:
   ```bash
   parsql migrate run
   parsql schema
   ```
"#;

        fs::write(&readme_path, readme_content).context("Failed to create README.md")?;
        println!("{} Created README.md", "✓".green().bold());
    }

    println!(
        "\n{} Parsql project initialized successfully!",
        "✓".green().bold()
    );
    println!("\nNext steps:");
    println!("  1. Set your DATABASE_URL environment variable or configure [profiles.*] in parsql.toml");
    println!(
        "  2. Create your first migration: {}",
        "parsql migrate create <name>".cyan()
    );
    println!(
        "  3. Lint & run migrations: {}",
        "parsql migrate lint && parsql migrate run".cyan()
    );
    println!(
        "  4. Inspect schema: {}",
        "parsql schema".cyan()
    );

    Ok(())
}
