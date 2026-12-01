//! End-to-end binary tests for the `parsql` <-> `clrinf` JSON bridge contract.

use serde_json::Value;
use std::fs;
use std::process::Command;
use tempfile::TempDir;

fn parsql_bin() -> &'static str {
    env!("CARGO_BIN_EXE_parsql")
}

#[test]
fn cli_version_json_matches_locked_contract() {
    let out = Command::new(parsql_bin())
        .args(["--verbose", "version", "--json"])
        .output()
        .expect("run parsql version --json");

    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8(out.stdout).expect("utf-8 stdout");
    let trimmed = stdout.trim();
    assert_eq!(trimmed.lines().count(), 1, "must be a single JSON line: {stdout}");

    let parsed: Value = serde_json::from_str(trimmed).expect("valid JSON on stdout");
    assert_eq!(parsed["tool"], "parsql");
    assert_eq!(parsed["version"], env!("CARGO_PKG_VERSION"));
}

#[test]
fn cli_migrate_lint_file_json_and_strict_exit_code() {
    let dir = TempDir::new().unwrap();
    let sql_path = dir.path().join("002_idx.up.sql");
    fs::write(
        &sql_path,
        "-- comment line 1\n-- comment line 2\nCREATE INDEX idx_users_email ON users(email);\n",
    )
    .unwrap();

    // Advisory (non-strict) -> exit 0, ok: true, diagnostics has DDL004 at line 3
    let out_ok = Command::new(parsql_bin())
        .args([
            "--verbose",
            "migrate",
            "lint",
            "--file",
            sql_path.to_str().unwrap(),
            "--dialect",
            "postgres",
            "--format",
            "json",
        ])
        .output()
        .expect("run parsql migrate lint --file --format json");

    assert!(
        out_ok.status.success(),
        "non-strict lint should exit 0, stderr: {}",
        String::from_utf8_lossy(&out_ok.stderr)
    );
    let stdout_ok = String::from_utf8(out_ok.stdout).unwrap();
    assert_eq!(stdout_ok.trim().lines().count(), 1, "single JSON object: {stdout_ok}");
    let json_ok: Value = serde_json::from_str(stdout_ok.trim()).unwrap();
    assert_eq!(json_ok["schema_version"], 1);
    assert_eq!(json_ok["tool"], "parsql");
    assert_eq!(json_ok["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(json_ok["command"], "migrate lint");
    assert_eq!(json_ok["ok"], true);
    let diags = json_ok["diagnostics"].as_array().unwrap();
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0]["code"], "DDL004");
    assert_eq!(diags[0]["severity"], "error");
    assert_eq!(diags[0]["line"], 3);
    assert!(diags[0]["file"].as_str().unwrap().ends_with("002_idx.up.sql"));
    assert!(!diags[0]["file"].as_str().unwrap().contains('\\'));

    // Strict -> exit non-zero, ok: false, still pure JSON on stdout
    let out_strict = Command::new(parsql_bin())
        .args([
            "migrate",
            "lint",
            "--strict",
            "--file",
            sql_path.to_str().unwrap(),
            "--dialect",
            "postgres",
            "--format",
            "json",
        ])
        .output()
        .expect("run parsql migrate lint --strict --file --format json");

    assert!(!out_strict.status.success(), "strict lint should exit non-zero");
    let stdout_strict = String::from_utf8(out_strict.stdout).unwrap();
    assert_eq!(stdout_strict.trim().lines().count(), 1, "single JSON object: {stdout_strict}");
    let json_strict: Value = serde_json::from_str(stdout_strict.trim()).unwrap();
    assert_eq!(json_strict["ok"], false);
    assert_eq!(json_strict["diagnostics"][0]["code"], "DDL004");

    // Rollback .down.sql files should not emit DDL001 for intentional DROP TABLE
    let down_path = dir.path().join("002_idx.down.sql");
    fs::write(&down_path, "DROP TABLE users;\n").unwrap();
    let out_down = Command::new(parsql_bin())
        .args([
            "migrate",
            "lint",
            "--strict",
            "--file",
            down_path.to_str().unwrap(),
            "--dialect",
            "postgres",
            "--format",
            "json",
        ])
        .output()
        .expect("run parsql migrate lint --strict on .down.sql");
    assert!(
        out_down.status.success(),
        "down migration DROP TABLE should pass DDL001 filter, stderr: {}",
        String::from_utf8_lossy(&out_down.stderr)
    );
    let json_down: Value = serde_json::from_str(
        String::from_utf8(out_down.stdout).unwrap().trim(),
    )
    .unwrap();
    assert_eq!(json_down["ok"], true);
    assert!(json_down["diagnostics"].as_array().unwrap().is_empty());
}

#[test]
fn cli_migrate_validate_json() {
    let dir = TempDir::new().unwrap();
    let mig_dir = dir.path().join("migrations");
    fs::create_dir_all(&mig_dir).unwrap();
    fs::write(
        mig_dir.join("001_init.up.sql"),
        "CREATE TABLE users (id INTEGER PRIMARY KEY);\n",
    )
    .unwrap();
    fs::write(mig_dir.join("001_init.down.sql"), "DROP TABLE users;\n").unwrap();

    let out = Command::new(parsql_bin())
        .args([
            "migrate",
            "validate",
            "--dir",
            mig_dir.to_str().unwrap(),
            "--format",
            "json",
        ])
        .output()
        .expect("run parsql migrate validate --format json");

    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(stdout.trim().lines().count(), 1, "single JSON object: {stdout}");
    let parsed: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(parsed["schema_version"], 1);
    assert_eq!(parsed["tool"], "parsql");
    assert_eq!(parsed["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(parsed["command"], "migrate validate");
    assert_eq!(parsed["ok"], true);
    assert!(parsed["diagnostics"].as_array().unwrap().is_empty());

    // Duplicate version causes validation failure with ok: false and non-zero exit
    fs::write(
        mig_dir.join("001_duplicate.up.sql"),
        "CREATE TABLE dup (id INTEGER PRIMARY KEY);\n",
    )
    .unwrap();
    let out_bad = Command::new(parsql_bin())
        .args([
            "migrate",
            "validate",
            "--dir",
            mig_dir.to_str().unwrap(),
            "--format",
            "json",
        ])
        .output()
        .expect("run parsql migrate validate on duplicate versions");
    assert!(!out_bad.status.success());
    let stdout_bad = String::from_utf8(out_bad.stdout).unwrap();
    let parsed_bad: Value = serde_json::from_str(stdout_bad.trim()).unwrap();
    assert_eq!(parsed_bad["command"], "migrate validate");
    assert_eq!(parsed_bad["ok"], false);
    assert_eq!(parsed_bad["diagnostics"][0]["severity"], "error");
}

#[test]
fn cli_schema_check_json_matches_and_detects_drift() {
    let dir = TempDir::new().unwrap();
    let mig_dir = dir.path().join("migrations");
    fs::create_dir_all(&mig_dir).unwrap();
    fs::write(
        mig_dir.join("001_accounts.up.sql"),
        "CREATE TABLE accounts (id INTEGER PRIMARY KEY, email TEXT NOT NULL UNIQUE);",
    )
    .unwrap();
    let snap_path = dir.path().join("parsql-schema.json");

    let dump_out = Command::new(parsql_bin())
        .args([
            "schema",
            "dump",
            "-o",
            snap_path.to_str().unwrap(),
            "--from-migrations",
            mig_dir.to_str().unwrap(),
            "--dialect",
            "sqlite",
        ])
        .output()
        .expect("run schema dump");
    assert!(dump_out.status.success());

    // Matching snapshot -> exit 0, ok: true, empty diagnostics
    let check_ok = Command::new(parsql_bin())
        .args([
            "schema",
            "check",
            "-f",
            snap_path.to_str().unwrap(),
            "--from-migrations",
            mig_dir.to_str().unwrap(),
            "--dialect",
            "sqlite",
            "--format",
            "json",
        ])
        .output()
        .expect("run schema check --format json");

    assert!(
        check_ok.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&check_ok.stderr)
    );
    let stdout_ok = String::from_utf8(check_ok.stdout).unwrap();
    assert_eq!(stdout_ok.trim().lines().count(), 1, "single JSON object: {stdout_ok}");
    let json_ok: Value = serde_json::from_str(stdout_ok.trim()).unwrap();
    assert_eq!(json_ok["schema_version"], 1);
    assert_eq!(json_ok["tool"], "parsql");
    assert_eq!(json_ok["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(json_ok["command"], "schema check");
    assert_eq!(json_ok["ok"], true);
    assert!(json_ok["diagnostics"].as_array().unwrap().is_empty());

    // Introduce drift -> exit non-zero, ok: false, diagnostics populated
    fs::write(
        mig_dir.join("002_add_role.up.sql"),
        "ALTER TABLE accounts ADD COLUMN role TEXT;",
    )
    .unwrap();

    let check_drift = Command::new(parsql_bin())
        .args([
            "schema",
            "check",
            "-f",
            snap_path.to_str().unwrap(),
            "--from-migrations",
            mig_dir.to_str().unwrap(),
            "--dialect",
            "sqlite",
            "--format",
            "json",
        ])
        .output()
        .expect("run schema check --format json on drift");

    assert!(!check_drift.status.success());
    let stdout_drift = String::from_utf8(check_drift.stdout).unwrap();
    assert_eq!(
        stdout_drift.trim().lines().count(),
        1,
        "single JSON object: {stdout_drift}"
    );
    let json_drift: Value = serde_json::from_str(stdout_drift.trim()).unwrap();
    assert_eq!(json_drift["command"], "schema check");
    assert_eq!(json_drift["ok"], false);
    let diags = json_drift["diagnostics"].as_array().unwrap();
    assert!(!diags.is_empty());
    assert_eq!(diags[0]["severity"], "error");
    assert_eq!(diags[0]["code"], "SCHEMA_COLUMN_DIFF");
}

#[test]
fn cli_version_json_ignores_malformed_parsql_toml() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("parsql.toml"), "not = [valid toml").unwrap();

    let out = Command::new(parsql_bin())
        .current_dir(dir.path())
        .args(["version", "--json"])
        .output()
        .expect("run parsql version --json with malformed parsql.toml");

    assert!(
        out.status.success(),
        "version --json should succeed despite malformed parsql.toml, stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(stdout.trim().lines().count(), 1, "single JSON line: {stdout}");
    let parsed: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(parsed["tool"], "parsql");
    assert_eq!(parsed["version"], env!("CARGO_PKG_VERSION"));
}

#[test]
fn cli_migrate_lint_missing_file_json_emits_lint_input_error() {
    let dir = TempDir::new().unwrap();

    let out = Command::new(parsql_bin())
        .current_dir(dir.path())
        .args([
            "migrate",
            "lint",
            "--file",
            "nonexistent.sql",
            "--format",
            "json",
        ])
        .output()
        .expect("run parsql migrate lint --file nonexistent.sql --format json");

    assert!(!out.status.success(), "missing lint file should exit non-zero");
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(stdout.trim().lines().count(), 1, "single JSON line: {stdout}");
    let parsed: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(parsed["schema_version"], 1);
    assert_eq!(parsed["tool"], "parsql");
    assert_eq!(parsed["command"], "migrate lint");
    assert_eq!(parsed["ok"], false);
    let diags = parsed["diagnostics"].as_array().unwrap();
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0]["code"], "LINT_INPUT_ERROR");
    assert_eq!(diags[0]["severity"], "error");
    assert_eq!(diags[0]["file"], "nonexistent.sql");
}

#[test]
fn cli_schema_check_json_missing_database_url_emits_json_error() {
    let dir = TempDir::new().unwrap();
    let snap_path = dir.path().join("snap.json");
    fs::write(&snap_path, "{}").unwrap();

    let out = Command::new(parsql_bin())
        .current_dir(dir.path())
        .env_remove("DATABASE_URL")
        .env_remove("PARSQL_PROFILE")
        .args(["schema", "check", "-f", "snap.json", "--format", "json"])
        .output()
        .expect("run parsql schema check --format json without DATABASE_URL");

    assert!(!out.status.success(), "missing DATABASE_URL should exit non-zero");
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(stdout.trim().lines().count(), 1, "single JSON line: {stdout}");
    let parsed: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(parsed["schema_version"], 1);
    assert_eq!(parsed["tool"], "parsql");
    assert_eq!(parsed["command"], "schema check");
    assert_eq!(parsed["ok"], false);
    let diags = parsed["diagnostics"].as_array().unwrap();
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0]["severity"], "error");
}
