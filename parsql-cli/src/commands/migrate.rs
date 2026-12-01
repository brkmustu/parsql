//! Migration command implementations backed by `parsql_migrations::MigrationEngine`.

use crate::config::Config;
use crate::utils;
use crate::{
    lint_severity_str, normalize_path_str, JsonDiagnostic, JsonReport, MigrateCommands,
    OutputFormat,
};
use anyhow::{Context, Result};
use colored::Colorize;
use parsql_migrations::{
    lint_migration, lint_sql, DatabaseKind, LintDialect, LintReport, LintSeverity, MigrationEngine,
    MigrationFormat,
};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

/// Executes a `parsql migrate` subcommand using the unified [`MigrationEngine`].
pub fn handle_command(
    command: MigrateCommands,
    database_url: &str,
    config: &Config,
    verbose: bool,
) -> Result<()> {
    let dir_override = match &command {
        MigrateCommands::Create { dir, .. }
        | MigrateCommands::Run { dir, .. }
        | MigrateCommands::Rollback { dir, .. }
        | MigrateCommands::Status { dir, .. }
        | MigrateCommands::Validate { dir, .. }
        | MigrateCommands::List { dir, .. }
        | MigrateCommands::Lint { dir, .. }
        | MigrateCommands::AdoptSqlx { dir, .. } => dir.as_deref(),
    };
    let migrations_dir = dir_override.unwrap_or(&config.migrations.directory);
    let engine = MigrationEngine::new(migrations_dir, config.to_parsql_migration_config());

    match command {
        MigrateCommands::Create {
            name,
            migration_type,
            ..
        } => create_migration(&engine, &name, &migration_type),

        MigrateCommands::Run {
            database_url: cmd_url,
            dry_run,
            target,
            ..
        } => {
            let url = cmd_url.as_deref().unwrap_or(database_url);
            run_migrations(&engine, url, dry_run, target, verbose)
        }

        MigrateCommands::Rollback {
            to,
            database_url: cmd_url,
            dry_run,
            ..
        } => {
            let url = cmd_url.as_deref().unwrap_or(database_url);
            rollback_migrations(&engine, url, to, dry_run, verbose)
        }

        MigrateCommands::Status {
            database_url: cmd_url,
            detailed,
            ..
        } => {
            let url = cmd_url.as_deref().unwrap_or(database_url);
            show_status(&engine, url, detailed)
        }

        MigrateCommands::Validate {
            check_gaps,
            verify_checksums,
            format,
            ..
        } => validate_migrations(
            &engine,
            database_url,
            check_gaps,
            verify_checksums,
            verbose,
            format,
        ),

        MigrateCommands::List {
            pending, applied, ..
        } => list_migrations(&engine, database_url, pending, applied),

        MigrateCommands::Lint {
            dialect,
            since,
            file,
            strict,
            format,
            ..
        } => lint_migrations(
            &engine,
            database_url,
            dialect.as_deref(),
            since,
            file.as_deref(),
            strict,
            format,
        ),

        MigrateCommands::AdoptSqlx {
            database_url: cmd_url,
            dry_run,
            ..
        } => {
            let url = cmd_url.as_deref().unwrap_or(database_url);
            adopt_sqlx_migrations(&engine, url, dry_run)
        }
    }
}

fn format_label(format: MigrationFormat) -> &'static str {
    match format {
        MigrationFormat::Parsql => "parsql",
        MigrationFormat::Sqlx => "sqlx",
        MigrationFormat::Diesel => "diesel",
    }
}

fn resolve_lint_dialect(dialect: Option<&str>, database_url: &str) -> Result<LintDialect> {
    match dialect.map(str::to_ascii_lowercase).as_deref() {
        Some("postgres" | "postgresql" | "pg") => Ok(LintDialect::Postgres),
        Some("scramdb") => Ok(LintDialect::ScramDb),
        Some("sqlite") => Ok(LintDialect::Sqlite),
        Some("generic") => Ok(LintDialect::Generic),
        Some(other) => {
            anyhow::bail!(
                "Unsupported lint dialect '{other}'. Expected postgres, scramdb, sqlite, or generic"
            )
        }
        None if database_url.starts_with("scramdb://") => Ok(LintDialect::ScramDb),
        None if !database_url.is_empty() => Ok(DatabaseKind::from_url(database_url)
            .map_or(LintDialect::Generic, DatabaseKind::as_lint_dialect)),
        None => Ok(LintDialect::Generic),
    }
}

fn create_migration(engine: &MigrationEngine, name: &str, migration_type: &str) -> Result<()> {
    match migration_type {
        "sql" => {
            let created = engine
                .create_sql_migration(name)
                .context("Failed to create SQL migration files")?;
            utils::print_success(&format!(
                "Created SQL migration version {} ({})",
                created.version, created.name
            ));
            println!("  {} {}", "UP:".green(), created.primary_path.display());
            if let Some(ref down) = created.secondary_path {
                println!("  {} {}", "DOWN:".yellow(), down.display());
            }
        }
        "rust" => {
            let created = engine
                .create_rust_migration(name)
                .context("Failed to create Rust migration file")?;
            utils::print_success(&format!(
                "Created Rust migration version {} ({})",
                created.version, created.name
            ));
            println!("  {} {}", "FILE:".cyan(), created.primary_path.display());
        }
        other => anyhow::bail!("Unsupported migration type: {other}"),
    }

    Ok(())
}

fn run_migrations(
    engine: &MigrationEngine,
    database_url: &str,
    dry_run: bool,
    target: Option<i64>,
    verbose: bool,
) -> Result<()> {
    let migrations = engine
        .load_migrations()
        .context("Failed to load migrations")?;

    if migrations.is_empty() {
        utils::print_info("No migration files found");
        return Ok(());
    }

    if verbose {
        utils::print_info(&format!("Found {} migration file(s)", migrations.len()));
    }

    let outcome = engine
        .run(database_url, target, dry_run)
        .context("Failed to run migrations")?;

    if outcome.dry_run {
        utils::print_warning("DRY RUN MODE - No changes will be made to the database");
        if outcome.planned.is_empty() {
            utils::print_info("No migrations would be applied");
        } else {
            println!(
                "\n{} {} migration(s) would be applied:",
                "Planned:".cyan().bold(),
                outcome.planned.len()
            );
            for item in &outcome.planned {
                println!("  {} {} - {}", "+".green(), item.version, item.name);
            }
        }
        return Ok(());
    }

    if let Some(report) = outcome.report {
        if !report.skipped.is_empty() && verbose {
            utils::print_info(&format!(
                "Skipped {} already-applied migration(s)",
                report.skipped.len()
            ));
        }

        if report.successful_count() > 0 {
            utils::print_success(&format!(
                "Applied {} migration(s)",
                report.successful_count()
            ));
            for res in &report.successful {
                println!(
                    "  {} Version {} - {} ({}ms)",
                    "✓".green(),
                    res.version,
                    res.name,
                    res.execution_time_ms
                );
            }
        } else if report.failed_count() == 0 {
            utils::print_info("Database is up to date");
        }

        if report.failed_count() > 0 {
            utils::print_error(&format!(
                "Failed to apply {} migration(s)",
                report.failed_count()
            ));
            for res in &report.failed {
                println!(
                    "  {} Version {}: {}",
                    "✗".red(),
                    res.version,
                    res.error.as_deref().unwrap_or("Unknown error")
                );
            }
            anyhow::bail!("Some migrations failed");
        }
    }

    Ok(())
}

fn rollback_migrations(
    engine: &MigrationEngine,
    database_url: &str,
    target_version: i64,
    dry_run: bool,
    _verbose: bool,
) -> Result<()> {
    let outcome = engine
        .rollback(database_url, target_version, dry_run)
        .context("Failed to rollback migrations")?;

    if outcome.dry_run {
        utils::print_warning("DRY RUN MODE - No changes will be made to the database");
        if outcome.planned.is_empty() {
            utils::print_info("No migrations would be rolled back");
        } else {
            println!(
                "\n{} {} migration(s) would be rolled back:",
                "Planned rollback:".cyan().bold(),
                outcome.planned.len()
            );
            for item in &outcome.planned {
                println!("  {} {} - {}", "↩".yellow(), item.version, item.name);
            }
        }
        return Ok(());
    }

    if let Some(report) = outcome.report {
        if report.successful_count() > 0 {
            utils::print_success(&format!(
                "Rolled back {} migration(s)",
                report.successful_count()
            ));
            for res in &report.successful {
                println!("  {} Version {} - {}", "↩".cyan(), res.version, res.name);
            }
        } else if report.failed_count() == 0 {
            utils::print_info("No migrations to roll back");
        }

        if report.failed_count() > 0 {
            utils::print_error(&format!(
                "Failed to rollback {} migration(s)",
                report.failed_count()
            ));
            for res in &report.failed {
                println!(
                    "  {} Version {}: {}",
                    "✗".red(),
                    res.version,
                    res.error.as_deref().unwrap_or("Unknown error")
                );
            }
            anyhow::bail!("Some rollbacks failed");
        }
    }

    Ok(())
}

fn show_status(engine: &MigrationEngine, database_url: &str, detailed: bool) -> Result<()> {
    let statuses = engine
        .status(database_url)
        .context("Failed to query migration status")?;

    println!("\n{}", "Migration Status:".bold());
    println!("{}", "=".repeat(72));

    if statuses.is_empty() {
        println!("No migration files found");
        return Ok(());
    }

    let mut applied_count = 0usize;
    let mut pending_count = 0usize;

    for st in &statuses {
        let state_badge = if st.applied {
            applied_count += 1;
            "✓ APPLIED".green().to_string()
        } else {
            pending_count += 1;
            "○ PENDING".yellow().to_string()
        };

        let checksum_badge = match st.checksum_matches {
            Some(true) => "sha256:ok".green().to_string(),
            Some(false) => "sha256:MISMATCH".red().bold().to_string(),
            None => "sha256:-".dimmed().to_string(),
        };

        let lint_badge = if st.lint.error_count > 0 {
            format!("lint:{}E", st.lint.error_count).red().to_string()
        } else if st.lint.warning_count > 0 {
            format!("lint:{}W", st.lint.warning_count)
                .yellow()
                .to_string()
        } else {
            "lint:ok".green().to_string()
        };

        println!(
            "{:14} {:28} [{:6}] {}  {}  {}",
            st.version,
            st.name,
            format_label(st.format),
            state_badge,
            checksum_badge,
            lint_badge
        );

        if detailed {
            println!("    Local checksum : {}", st.local_checksum);
            if let Some(ref stored) = st.stored_checksum {
                println!("    Stored checksum: {stored}");
            }
            if let Some(applied_at) = st.applied_at {
                println!("    Applied at     : {applied_at}");
            }
            if let Some(ms) = st.execution_time_ms {
                println!("    Duration       : {ms}ms");
            }
            if !st.lint.issues.is_empty() {
                for issue in &st.lint.issues {
                    println!(
                        "    [{}] {} (line {}): {}",
                        issue.severity.label(),
                        issue.rule_id,
                        issue.line,
                        issue.message
                    );
                }
            }
        }
    }

    println!("{}", "-".repeat(72));
    println!(
        "Total: {} migration(s) ({} applied, {} pending)",
        statuses.len(),
        applied_count,
        pending_count
    );

    Ok(())
}

fn validate_migrations(
    engine: &MigrationEngine,
    database_url: &str,
    check_gaps: bool,
    verify_checksums: bool,
    verbose: bool,
    format: OutputFormat,
) -> Result<()> {
    let db_opt = (!database_url.is_empty()).then_some(database_url);

    if format == OutputFormat::Json {
        let report = build_validate_json_report(engine, db_opt, check_gaps, verify_checksums)?;
        println!("{}", serde_json::to_string(&report)?);
        if !report.ok {
            anyhow::bail!("Migration validation failed");
        }
        return Ok(());
    }

    let summary = engine
        .validate(db_opt, check_gaps, verify_checksums)
        .context("Failed to validate migrations")?;

    utils::print_info(&format!(
        "Validated {} migration(s) (lint: {} error(s), {} warning(s), {} info)",
        summary.total_migrations,
        summary.lint_report.error_count,
        summary.lint_report.warning_count,
        summary.lint_report.info_count
    ));

    if verbose {
        for issue in &summary.lint_report.issues {
            println!(
                "  [{}] {} line {}: {}",
                issue.severity.label(),
                issue.rule_id,
                issue.line,
                issue.message
            );
        }
    }

    if !summary.gaps.is_empty() {
        for gap in &summary.gaps {
            utils::print_warning(&format!(
                "Non-contiguous version gap between {} and {}",
                gap.previous_version, gap.next_version
            ));
        }
    }

    if !summary.checksum_mismatches.is_empty() {
        for ver in &summary.checksum_mismatches {
            utils::print_error(&format!("Checksum mismatch detected for migration {ver}"));
        }
        anyhow::bail!(
            "Checksum mismatch detected for {} migration(s)",
            summary.checksum_mismatches.len()
        );
    }

    utils::print_success("All migrations are valid");
    Ok(())
}

/// Builds the machine-readable JSON report for `parsql migrate validate --format json`.
pub fn build_validate_json_report(
    engine: &MigrationEngine,
    database_url: Option<&str>,
    check_gaps: bool,
    verify_checksums: bool,
) -> Result<JsonReport> {
    let summary = match engine.validate(database_url, check_gaps, verify_checksums) {
        Ok(s) => s,
        Err(err) => {
            return Ok(JsonReport::new(
                "migrate validate",
                false,
                vec![JsonDiagnostic {
                    code: "MIG_VALIDATE".to_string(),
                    severity: "error",
                    file: None,
                    line: None,
                    message: err.to_string(),
                }],
            ));
        }
    };

    let mut diagnostics = Vec::new();
    let migrations = engine.load_migrations().unwrap_or_default();
    let path_by_version: HashMap<i64, String> = migrations
        .iter()
        .map(|m| (m.version, normalize_path_str(&m.up_path)))
        .collect();

    for gap in &summary.gaps {
        diagnostics.push(JsonDiagnostic {
            code: "MIG_GAP".to_string(),
            severity: "warning",
            file: None,
            line: None,
            message: format!(
                "Non-contiguous version gap between {} and {}",
                gap.previous_version, gap.next_version
            ),
        });
    }

    for ver in &summary.checksum_mismatches {
        diagnostics.push(JsonDiagnostic {
            code: "MIG_CHECKSUM".to_string(),
            severity: "error",
            file: path_by_version.get(ver).cloned(),
            line: None,
            message: format!("Checksum mismatch detected for migration {ver}"),
        });
    }

    let dialect = if database_url.is_some_and(|u| u.starts_with("scramdb://")) {
        LintDialect::ScramDb
    } else {
        database_url
            .and_then(|u| DatabaseKind::from_url(u).ok())
            .map_or(LintDialect::Generic, DatabaseKind::as_lint_dialect)
    };
    if migrations.is_empty() {
        for issue in &summary.lint_report.issues {
            diagnostics.push(JsonDiagnostic {
                code: issue.rule_id.clone(),
                severity: lint_severity_str(issue.severity),
                file: None,
                line: Some(issue.line),
                message: issue.message.clone(),
            });
        }
    } else {
        for mig in &migrations {
            let file_path = normalize_path_str(&mig.up_path);
            let rep = lint_migration(mig, dialect);
            for issue in rep.issues {
                diagnostics.push(JsonDiagnostic {
                    code: issue.rule_id,
                    severity: lint_severity_str(issue.severity),
                    file: Some(file_path.clone()),
                    line: Some(issue.line),
                    message: issue.message,
                });
            }
        }
    }

    let ok = summary.checksum_mismatches.is_empty();
    Ok(JsonReport::new("migrate validate", ok, diagnostics))
}

fn list_migrations(
    engine: &MigrationEngine,
    database_url: &str,
    pending: bool,
    applied: bool,
) -> Result<()> {
    if (pending || applied) && !database_url.is_empty() {
        let statuses = engine
            .status(database_url)
            .context("Failed to query migration status")?;
        println!("\n{}", "Migrations:".bold());
        println!("{}", "=".repeat(60));
        for st in statuses {
            if pending && st.applied {
                continue;
            }
            if applied && !st.applied {
                continue;
            }
            let badge = if st.applied { "applied" } else { "pending" };
            println!(
                "{:14} {:30} [{:6}] {}",
                st.version,
                st.name,
                format_label(st.format),
                badge
            );
        }
        return Ok(());
    }

    let migrations = engine
        .load_migrations()
        .context("Failed to list migration files")?;

    println!("\n{}", "Available Migrations:".bold());
    println!("{}", "=".repeat(60));
    if migrations.is_empty() {
        println!("No migration files found");
        return Ok(());
    }

    for mig in &migrations {
        let down_tag = if mig.down_sql.is_some() {
            "up+down"
        } else {
            "up only"
        };
        println!(
            "{:14} {:30} [{:6}] ({})",
            mig.version,
            mig.name,
            format_label(mig.format),
            down_tag
        );
    }
    println!("{}", "-".repeat(60));
    println!("Total: {} migration(s)", migrations.len());
    Ok(())
}

fn adopt_sqlx_migrations(
    engine: &MigrationEngine,
    database_url: &str,
    dry_run: bool,
) -> Result<()> {
    let report = engine
        .adopt_sqlx(database_url, dry_run)
        .context("Failed to adopt _sqlx_migrations")?;
    if dry_run {
        utils::print_warning("DRY RUN MODE - No changes were made to the database");
    }
    utils::print_success(&format!(
        "sqlx adoption complete: {} adopted, {} already present, {} unmatched",
        report.adopted.len(),
        report.already_present.len(),
        report.skipped_unmatched.len()
    ));
    Ok(())
}

struct LintTargetReport {
    label: String,
    file_path: String,
    report: LintReport,
}

fn collect_lint_targets(
    engine: &MigrationEngine,
    resolved: LintDialect,
    since: Option<i64>,
    file: Option<&str>,
) -> Result<Vec<LintTargetReport>> {
    if let Some(path_str) = file {
        let path = Path::new(path_str);
        let sql = fs::read_to_string(path)
            .with_context(|| format!("Failed to read SQL file '{path_str}'"))?;
        let mut report = lint_sql(&sql, resolved);
        if path_str.to_ascii_lowercase().ends_with(".down.sql") {
            let mut filtered = LintReport::new();
            for issue in report.issues.drain(..) {
                if issue.rule_id != "DDL001" {
                    filtered.push(issue);
                }
            }
            report = filtered;
        }
        let normalized = normalize_path_str(path);
        return Ok(vec![LintTargetReport {
            label: normalized.clone(),
            file_path: normalized,
            report,
        }]);
    }

    let results = engine
        .lint_since(resolved, since)
        .context("Failed to lint migrations")?;
    Ok(results
        .into_iter()
        .map(|(mig, report)| LintTargetReport {
            label: format!("{} - {}", mig.version, mig.name),
            file_path: normalize_path_str(&mig.up_path),
            report,
        })
        .collect())
}

/// Builds the machine-readable JSON report for `parsql migrate lint --format json`.
pub fn build_lint_json_report(
    engine: &MigrationEngine,
    database_url: &str,
    dialect: Option<&str>,
    since: Option<i64>,
    file: Option<&str>,
    strict: bool,
) -> Result<(JsonReport, usize)> {
    let lint_input_error = |err: anyhow::Error| {
        (
            JsonReport::new(
                "migrate lint",
                false,
                vec![JsonDiagnostic {
                    code: "LINT_INPUT_ERROR".to_string(),
                    severity: "error",
                    file: file.map(str::to_string),
                    line: None,
                    message: err.to_string(),
                }],
            ),
            1,
        )
    };

    let resolved = match resolve_lint_dialect(dialect, database_url) {
        Ok(d) => d,
        Err(err) => return Ok(lint_input_error(err)),
    };
    let targets = match collect_lint_targets(engine, resolved, since, file) {
        Ok(t) => t,
        Err(err) => return Ok(lint_input_error(err)),
    };

    let mut total_errors = 0usize;
    let mut diagnostics = Vec::new();
    for target in targets {
        total_errors += target.report.error_count;
        for issue in target.report.issues {
            diagnostics.push(JsonDiagnostic {
                code: issue.rule_id,
                severity: lint_severity_str(issue.severity),
                file: Some(target.file_path.clone()),
                line: Some(issue.line),
                message: issue.message,
            });
        }
    }

    let ok = !(strict && total_errors > 0);
    Ok((JsonReport::new("migrate lint", ok, diagnostics), total_errors))
}

fn lint_migrations(
    engine: &MigrationEngine,
    database_url: &str,
    dialect: Option<&str>,
    since: Option<i64>,
    file: Option<&str>,
    strict: bool,
    format: OutputFormat,
) -> Result<()> {
    if format == OutputFormat::Json {
        let (json_report, total_errors) =
            build_lint_json_report(engine, database_url, dialect, since, file, strict)?;
        println!("{}", serde_json::to_string(&json_report)?);
        if !json_report.ok {
            anyhow::bail!("Strict DDL lint failed with {total_errors} error(s)");
        }
        return Ok(());
    }

    let resolved = resolve_lint_dialect(dialect, database_url)?;
    let results = collect_lint_targets(engine, resolved, since, file)?;

    let mut total_errors = 0usize;
    let mut total_warnings = 0usize;
    let mut total_infos = 0usize;

    println!("\n{} (dialect: {:?})", "DDL Lint Report:".bold(), resolved);
    println!("{}", "=".repeat(72));

    for target in &results {
        let report = &target.report;
        total_errors += report.error_count;
        total_warnings += report.warning_count;
        total_infos += report.info_count;

        if report.issues.is_empty() {
            println!("{} {} [OK]", "✓".green(), target.label);
            continue;
        }

        println!(
            "{} {} ({}E / {}W / {}I)",
            if report.error_count > 0 {
                "✗".red()
            } else {
                "⚠".yellow()
            },
            target.label,
            report.error_count,
            report.warning_count,
            report.info_count
        );

        for issue in &report.issues {
            let sev = match issue.severity {
                LintSeverity::Error => "ERROR".red().bold(),
                LintSeverity::Warning => "WARN ".yellow().bold(),
                LintSeverity::Info => "INFO ".blue().bold(),
            };
            println!(
                "    [{}] {} (line {}): {}",
                sev, issue.rule_id, issue.line, issue.message
            );
            if let Some(ref suggestion) = issue.suggestion {
                println!("      {} {}", "hint:".dimmed(), suggestion.dimmed());
            }
        }
    }

    println!("{}", "-".repeat(72));
    println!(
        "Summary: {} file(s), {} error(s), {} warning(s), {} info",
        results.len(),
        total_errors,
        total_warnings,
        total_infos
    );

    if strict && total_errors > 0 {
        anyhow::bail!("Strict DDL lint failed with {total_errors} error(s)");
    }

    Ok(())
}
