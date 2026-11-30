//! Multi-format SQL and Rust migration file loader and generator.
//!
//! Supports:
//! - **Parsql** paired files: `<version>_<name>.up.sql` and `<version>_<name>.down.sql`
//! - **sqlx** single files: `<version>_<name>.sql` (with optional `-- +parsql Up` / `-- +parsql Down` or `-- migrate:up` / `-- migrate:down`)
//! - **Diesel** subdirectories: `<version>_<name>/up.sql` and optional `down.sql`

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Local;
use serde::{Deserialize, Serialize};

use crate::error::{MigrationError, Result};
use crate::traits_simple::{Migration, MigrationConnection};

/// On-disk directory layout format of a migration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MigrationFormat {
    /// Paired `<version>_<name>.up.sql` / `.down.sql` files.
    Parsql,
    /// Single `<version>_<name>.sql` file (`sqlx` compatible).
    Sqlx,
    /// Directory `<version>_<name>/up.sql` / `down.sql` (`diesel` compatible).
    Diesel,
}

impl MigrationFormat {
    /// Human-readable label for the format.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Parsql => "parsql",
            Self::Sqlx => "sqlx",
            Self::Diesel => "diesel",
        }
    }
}

/// A SQL migration loaded from disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SqlFileMigration {
    /// Numeric version timestamp or sequence number.
    pub version: i64,
    /// Human-readable migration name.
    pub name: String,
    /// Detected file format.
    pub format: MigrationFormat,
    /// SQL executed when applying (`up`).
    pub up_sql: String,
    /// Optional SQL executed when rolling back (`down`).
    pub down_sql: Option<String>,
    /// Path to the primary (or up) SQL file.
    pub up_path: PathBuf,
    /// Path to the separate down SQL file, if one exists.
    pub down_path: Option<PathBuf>,
}

impl SqlFileMigration {
    /// Creates an in-memory/embedded SQL migration (no filesystem paths required).
    #[must_use]
    pub fn embedded(
        version: i64,
        name: impl Into<String>,
        up_sql: impl Into<String>,
    ) -> Self {
        Self {
            version,
            name: name.into(),
            format: MigrationFormat::Parsql,
            up_sql: up_sql.into(),
            down_sql: None,
            up_path: PathBuf::new(),
            down_path: None,
        }
    }

    /// Attaches optional rollback (`down`) SQL to this migration.
    #[must_use]
    pub fn with_down_sql(mut self, down_sql: impl Into<String>) -> Self {
        self.down_sql = Some(down_sql.into());
        self
    }

    /// Returns the normalized SHA-256 checksum of `up_sql` (with `\r\n` normalized to `\n`).
    #[must_use]
    pub fn normalized_checksum(&self) -> String {
        compute_sql_checksum(&self.up_sql)
    }
}

impl Migration for SqlFileMigration {
    fn version(&self) -> i64 {
        self.version
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn up(&self, conn: &mut dyn MigrationConnection) -> Result<()> {
        if !self.up_sql.trim().is_empty() {
            conn.execute(&self.up_sql)?;
        }
        Ok(())
    }

    fn down(&self, conn: &mut dyn MigrationConnection) -> Result<()> {
        if let Some(ref sql) = self.down_sql
            && !sql.trim().is_empty()
        {
            conn.execute(sql)?;
        }
        Ok(())
    }

    fn requires_transaction(&self) -> bool {
        !self
            .up_sql
            .to_ascii_lowercase()
            .contains("-- parsql:no-transaction")
    }

    fn checksum(&self) -> String {
        self.normalized_checksum()
    }
}

/// Paths created when generating a new migration on disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreatedMigrationFiles {
    /// Version number assigned to the created migration.
    pub version: i64,
    /// Normalized `snake_case` migration name.
    pub name: String,
    /// Path to the primary file (`.up.sql` or `.rs`).
    pub primary_path: PathBuf,
    /// Path to the secondary file (`.down.sql`), when applicable.
    pub secondary_path: Option<PathBuf>,
}

#[rustfmt::skip]
const SHA256_K: [u32; 64] = [
    0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4, 0xab1c_5ed5,
    0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe, 0x9bdc_06a7, 0xc19b_f174,
    0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f, 0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da,
    0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7, 0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967,
    0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc, 0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85,
    0xa2bf_e8a1, 0xa81a_664b, 0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070,
    0x19a4_c116, 0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
    0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7, 0xc671_78f2,
];

/// Computes a pure-Rust FIPS 180-4 SHA-256 hex digest without external crypto crate deps.
pub(crate) fn sha256_hex(input: &[u8]) -> String {
    use std::fmt::Write as _;

    let mut state: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];

    let bit_len = u64::try_from(input.len())
        .unwrap_or(u64::MAX / 8)
        .wrapping_mul(8);
    let mut padded = Vec::with_capacity(input.len() + 72);
    padded.extend_from_slice(input);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let (blocks, _) = padded.as_chunks::<64>();
    for block in blocks {
        let mut schedule = [0u32; 64];
        let (word_bytes, _) = block.as_chunks::<4>();
        for (idx, chunk) in word_bytes.iter().enumerate() {
            schedule[idx] = u32::from_be_bytes(*chunk);
        }
        for idx in 16..64 {
            let s0 = schedule[idx - 15].rotate_right(7)
                ^ schedule[idx - 15].rotate_right(18)
                ^ (schedule[idx - 15] >> 3);
            let s1 = schedule[idx - 2].rotate_right(17)
                ^ schedule[idx - 2].rotate_right(19)
                ^ (schedule[idx - 2] >> 10);
            schedule[idx] = schedule[idx - 16]
                .wrapping_add(s0)
                .wrapping_add(schedule[idx - 7])
                .wrapping_add(s1);
        }

        let [mut v0, mut v1, mut v2, mut v3, mut v4, mut v5, mut v6, mut v7] = state;
        for idx in 0..64 {
            let s1 = v4.rotate_right(6) ^ v4.rotate_right(11) ^ v4.rotate_right(25);
            let ch = (v4 & v5) ^ ((!v4) & v6);
            let temp1 = v7
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[idx])
                .wrapping_add(schedule[idx]);
            let s0 = v0.rotate_right(2) ^ v0.rotate_right(13) ^ v0.rotate_right(22);
            let maj = (v0 & v1) ^ (v0 & v2) ^ (v1 & v2);
            let temp2 = s0.wrapping_add(maj);

            v7 = v6;
            v6 = v5;
            v5 = v4;
            v4 = v3.wrapping_add(temp1);
            v3 = v2;
            v2 = v1;
            v1 = v0;
            v0 = temp1.wrapping_add(temp2);
        }

        let locals = [v0, v1, v2, v3, v4, v5, v6, v7];
        for (s, delta) in state.iter_mut().zip(locals) {
            *s = s.wrapping_add(delta);
        }
    }

    let mut hex = String::with_capacity(64);
    for word in state {
        for byte in word.to_be_bytes() {
            let _ = write!(hex, "{byte:02x}");
        }
    }
    hex
}

/// Computes a normalized SHA-256 hex digest for SQL content (`\r\n` normalized to `\n`).
#[must_use]
pub fn compute_sql_checksum(sql: &str) -> String {
    let normalized = sql.replace("\r\n", "\n");
    sha256_hex(normalized.as_bytes())
}

fn parse_version_and_name(stem: &str) -> Option<(i64, String)> {
    let (raw_version, raw_name) = stem.split_once('_')?;
    let cleaned_version: String = raw_version.chars().filter(|c| *c != '-').collect();
    if cleaned_version.is_empty() {
        return None;
    }
    let version = cleaned_version.parse::<i64>().ok()?;
    if version <= 0 || raw_name.is_empty() {
        return None;
    }
    Some((version, raw_name.to_string()))
}

/// Splits a single-file `.sql` migration if explicit up/down markers are present.
fn split_single_file_sql(content: &str) -> (String, Option<String>) {
    let mut up_lines = Vec::new();
    let mut down_lines = Vec::new();
    let mut in_down = false;
    let mut saw_marker = false;

    for line in content.lines() {
        let normalized = line.trim().to_ascii_lowercase();
        if normalized == "-- +parsql up" || normalized == "-- migrate:up" {
            in_down = false;
            saw_marker = true;
            continue;
        }
        if normalized == "-- +parsql down" || normalized == "-- migrate:down" {
            in_down = true;
            saw_marker = true;
            continue;
        }
        if in_down {
            down_lines.push(line);
        } else {
            up_lines.push(line);
        }
    }

    if !saw_marker {
        return (content.to_string(), None);
    }

    let up_sql = up_lines.join("\n");
    let down_joined = down_lines.join("\n");
    let down_sql = if down_joined.trim().is_empty() {
        None
    } else {
        Some(down_joined)
    };
    (up_sql, down_sql)
}

/// Loads all SQL migrations from `dir`, supporting `parsql`, `sqlx`, and `diesel` layouts.
///
/// # Errors
/// Returns an error if the directory cannot be read, a file cannot be read, or duplicate
/// migration versions are found.
pub fn load_migrations_from_dir(dir: &Path) -> Result<Vec<SqlFileMigration>> {
    if !dir.exists() {
        return Ok(Vec::new());
    }

    let mut migrations = Vec::new();
    let mut seen_versions = HashSet::new();

    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };

        if path.is_dir() {
            let up_path = path.join("up.sql");
            if up_path.exists()
                && let Some((version, name)) = parse_version_and_name(file_name)
            {
                if !seen_versions.insert(version) {
                    return Err(MigrationError::Custom(format!(
                        "Duplicate migration version: {version}"
                    )));
                }
                let up_sql = fs::read_to_string(&up_path)?;
                let down_candidate = path.join("down.sql");
                let (down_sql, down_path) = if down_candidate.exists() {
                    (Some(fs::read_to_string(&down_candidate)?), Some(down_candidate))
                } else {
                    (None, None)
                };
                migrations.push(SqlFileMigration {
                    version,
                    name,
                    format: MigrationFormat::Diesel,
                    up_sql,
                    down_sql,
                    up_path,
                    down_path,
                });
            }
            continue;
        }

        if let Some(base_name) = file_name.strip_suffix(".up.sql") {
            if let Some((version, name)) = parse_version_and_name(base_name) {
                if !seen_versions.insert(version) {
                    return Err(MigrationError::Custom(format!(
                        "Duplicate migration version: {version}"
                    )));
                }
                let up_sql = fs::read_to_string(&path)?;
                let down_candidate = path.with_file_name(format!("{base_name}.down.sql"));
                let (down_sql, down_path) = if down_candidate.exists() {
                    (Some(fs::read_to_string(&down_candidate)?), Some(down_candidate))
                } else {
                    (None, None)
                };
                migrations.push(SqlFileMigration {
                    version,
                    name,
                    format: MigrationFormat::Parsql,
                    up_sql,
                    down_sql,
                    up_path: path,
                    down_path,
                });
            }
        } else if std::path::Path::new(file_name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("sql"))
            && !file_name.ends_with(".down.sql")
        {
            let base_name = file_name.trim_end_matches(".sql");
            if let Some((version, name)) = parse_version_and_name(base_name) {
                if !seen_versions.insert(version) {
                    return Err(MigrationError::Custom(format!(
                        "Duplicate migration version: {version}"
                    )));
                }
                let raw = fs::read_to_string(&path)?;
                let (up_sql, down_sql) = split_single_file_sql(&raw);
                migrations.push(SqlFileMigration {
                    version,
                    name,
                    format: MigrationFormat::Sqlx,
                    up_sql,
                    down_sql,
                    up_path: path,
                    down_path: None,
                });
            }
        }
    }

    migrations.sort_by_key(|m| m.version);
    Ok(migrations)
}

fn generate_unique_version(dir: &Path) -> i64 {
    let base = Local::now()
        .format("%Y%m%d%H%M%S")
        .to_string()
        .parse::<i64>()
        .unwrap_or(1);

    let existing: HashSet<i64> = load_migrations_from_dir(dir)
        .unwrap_or_default()
        .into_iter()
        .map(|m| m.version)
        .collect();

    let mut version = base;
    while existing.contains(&version) {
        version += 1;
    }
    version
}

fn sanitize_migration_name(name: &str) -> String {
    name.trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim_matches('_')
        .to_string()
}

/// Creates a paired `.up.sql` and `.down.sql` migration in `dir`.
///
/// # Errors
/// Returns an error if the directory cannot be created or files cannot be written.
pub fn create_sql_migration(dir: &Path, name: &str) -> Result<CreatedMigrationFiles> {
    fs::create_dir_all(dir)?;
    let safe_name = sanitize_migration_name(name);
    if safe_name.is_empty() {
        return Err(MigrationError::Custom(
            "Migration name must contain at least one alphanumeric character".to_string(),
        ));
    }

    let version = generate_unique_version(dir);
    let up_path = dir.join(format!("{version}_{safe_name}.up.sql"));
    let down_path = dir.join(format!("{version}_{safe_name}.down.sql"));
    let created_at = Local::now().format("%Y-%m-%d %H:%M:%S");

    let up_content = format!(
        "-- Migration: {name}\n-- Version: {version}\n-- Created: {created_at}\n\n-- Add your UP migration SQL here\n"
    );
    let down_content = format!(
        "-- Migration: {name} (rollback)\n-- Version: {version}\n-- Created: {created_at}\n\n-- Add your DOWN migration SQL here\n"
    );

    fs::write(&up_path, up_content)?;
    fs::write(&down_path, down_content)?;

    Ok(CreatedMigrationFiles {
        version,
        name: safe_name,
        primary_path: up_path,
        secondary_path: Some(down_path),
    })
}

/// Creates a Rust programmatic migration file in `dir`.
///
/// # Errors
/// Returns an error if the directory cannot be created or the file cannot be written.
pub fn create_rust_migration(dir: &Path, name: &str) -> Result<CreatedMigrationFiles> {
    fs::create_dir_all(dir)?;
    let safe_name = sanitize_migration_name(name);
    if safe_name.is_empty() {
        return Err(MigrationError::Custom(
            "Migration name must contain at least one alphanumeric character".to_string(),
        ));
    }

    let version = generate_unique_version(dir);
    let rust_path = dir.join(format!("{version}_{safe_name}.rs"));
    let created_at = Local::now().format("%Y-%m-%d %H:%M:%S");

    let content = format!(
        "//! Migration: {name}\n\
         //! Version: {version}\n\
         //! Created: {created_at}\n\n\
         use parsql_migrations::prelude::*;\n\n\
         pub struct Migration{version};\n\n\
         impl Migration for Migration{version} {{\n\
             fn version(&self) -> i64 {{\n\
                 {version}\n\
             }}\n\n\
             fn name(&self) -> &str {{\n\
                 \"{safe_name}\"\n\
             }}\n\n\
             fn up(&self, conn: &mut dyn MigrationConnection) -> Result<(), MigrationError> {{\n\
                 conn.execute(\"SELECT 1\")\n\
             }}\n\n\
             fn down(&self, conn: &mut dyn MigrationConnection) -> Result<(), MigrationError> {{\n\
                 conn.execute(\"SELECT 1\")\n\
             }}\n\
         }}\n"
    );

    fs::write(&rust_path, content)?;

    Ok(CreatedMigrationFiles {
        version,
        name: safe_name,
        primary_path: rust_path,
        secondary_path: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_load_all_three_formats_sorted() {
        let dir = TempDir::new().unwrap();

        // 1. Parsql format
        fs::write(
            dir.path().join("20260101000001_create_users.up.sql"),
            "CREATE TABLE users (id INT);",
        )
        .unwrap();
        fs::write(
            dir.path().join("20260101000001_create_users.down.sql"),
            "DROP TABLE users;",
        )
        .unwrap();

        // 2. sqlx format with markers
        fs::write(
            dir.path().join("20260101000002_add_posts.sql"),
            "-- +parsql Up\nCREATE TABLE posts (id INT);\n-- +parsql Down\nDROP TABLE posts;",
        )
        .unwrap();

        // 3. Diesel format with hyphenated timestamp
        let diesel_dir = dir.path().join("2026-01-01-000003_add_index");
        fs::create_dir_all(&diesel_dir).unwrap();
        fs::write(
            diesel_dir.join("up.sql"),
            "-- parsql:no-transaction\nCREATE INDEX CONCURRENTLY idx_u ON users(id);",
        )
        .unwrap();

        let loaded = load_migrations_from_dir(dir.path()).unwrap();
        assert_eq!(loaded.len(), 3);

        assert_eq!(loaded[0].version, 20_260_101_000_001);
        assert_eq!(loaded[0].format, MigrationFormat::Parsql);
        assert!(loaded[0].down_sql.is_some());
        assert!(loaded[0].requires_transaction());

        assert_eq!(loaded[1].version, 20_260_101_000_002);
        assert_eq!(loaded[1].format, MigrationFormat::Sqlx);
        assert!(loaded[1].up_sql.contains("CREATE TABLE posts"));
        assert!(loaded[1].down_sql.as_deref().unwrap().contains("DROP TABLE posts"));

        assert_eq!(loaded[2].version, 20_260_101_000_003);
        assert_eq!(loaded[2].format, MigrationFormat::Diesel);
        assert!(loaded[2].down_sql.is_none());
        assert!(!loaded[2].requires_transaction());
    }

    #[test]
    fn test_checksum_normalizes_crlf() {
        let a = compute_sql_checksum("CREATE TABLE t (id INT);\r\n");
        let b = compute_sql_checksum("CREATE TABLE t (id INT);\n");
        assert_eq!(a, b);
    }

    #[test]
    fn test_pure_rust_sha256_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn test_duplicate_version_rejected() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("1_a.up.sql"), "SELECT 1;").unwrap();
        fs::write(dir.path().join("1_b.sql"), "SELECT 2;").unwrap();

        let err = load_migrations_from_dir(dir.path()).unwrap_err();
        assert!(err.to_string().contains("Duplicate migration version: 1"));
    }

    #[test]
    fn test_create_sql_migration_unique_versions() {
        let dir = TempDir::new().unwrap();
        let first = create_sql_migration(dir.path(), "create users").unwrap();
        let second = create_sql_migration(dir.path(), "create posts").unwrap();
        assert_ne!(first.version, second.version);
        assert!(first.primary_path.exists());
        assert!(first.secondary_path.as_ref().unwrap().exists());
    }
}
