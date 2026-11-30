use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Default, Clone)]
struct ManifestDeps {
    normal: HashMap<String, String>,
    dev: HashMap<String, String>,
}

static MANIFEST_CACHE: OnceLock<Mutex<HashMap<PathBuf, ManifestDeps>>> = OnceLock::new();

#[derive(Debug, Clone, PartialEq, Eq)]
enum Section {
    Other,
    NormalTable,
    DevTable,
    NormalSubtable { alias: String },
    DevSubtable { alias: String },
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '\'' => in_single = true,
                '"' => in_double = true,
                '#' => return &line[..idx],
                _ => {}
            }
        }
    }
    line
}

fn update_depths(text: &str, bracket_depth: &mut usize, brace_depth: &mut usize) {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for ch in text.chars() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '\'' => in_single = true,
                '"' => in_double = true,
                '[' => *bracket_depth += 1,
                ']' => *bracket_depth = bracket_depth.saturating_sub(1),
                '{' => *brace_depth += 1,
                '}' => *brace_depth = brace_depth.saturating_sub(1),
                _ => {}
            }
        }
    }
}

fn split_dotted_segments(header: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    for ch in header.chars() {
        if in_double {
            if escaped {
                escaped = false;
                cur.push(ch);
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            } else {
                cur.push(ch);
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                cur.push(ch);
            }
        } else {
            match ch {
                '\'' => in_single = true,
                '"' => in_double = true,
                '.' => {
                    let trimmed = cur.trim().to_string();
                    if !trimmed.is_empty() {
                        segments.push(trimmed);
                    }
                    cur.clear();
                }
                _ => cur.push(ch),
            }
        }
    }
    let trimmed = cur.trim().to_string();
    if !trimmed.is_empty() {
        segments.push(trimmed);
    }
    segments
}

fn unquote_toml_str(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut escaped = false;
        for ch in inner.chars() {
            if escaped {
                out.push(match ch {
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    '\\' => '\\',
                    '"' => '"',
                    other => other,
                });
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else {
                out.push(ch);
            }
        }
        return out;
    }
    if trimmed.len() >= 2 && trimmed.starts_with('\'') && trimmed.ends_with('\'') {
        return trimmed[1..trimmed.len() - 1].to_string();
    }
    trimmed.to_string()
}

fn split_top_level_eq(stmt: &str) -> Option<(&str, &str)> {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut bracket_depth = 0usize;
    let mut brace_depth = 0usize;

    for (idx, ch) in stmt.char_indices() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '\'' => in_single = true,
                '"' => in_double = true,
                '[' => bracket_depth += 1,
                ']' => bracket_depth = bracket_depth.saturating_sub(1),
                '{' => brace_depth += 1,
                '}' => brace_depth = brace_depth.saturating_sub(1),
                '=' if bracket_depth == 0 && brace_depth == 0 => {
                    return Some((&stmt[..idx], &stmt[idx + 1..]));
                }
                _ => {}
            }
        }
    }
    None
}

fn split_top_level_commas(body: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut bracket_depth = 0usize;
    let mut brace_depth = 0usize;

    for (idx, ch) in body.char_indices() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '\'' => in_single = true,
                '"' => in_double = true,
                '[' => bracket_depth += 1,
                ']' => bracket_depth = bracket_depth.saturating_sub(1),
                '{' => brace_depth += 1,
                '}' => brace_depth = brace_depth.saturating_sub(1),
                ',' if bracket_depth == 0 && brace_depth == 0 => {
                    parts.push(&body[start..idx]);
                    start = idx + 1;
                }
                _ => {}
            }
        }
    }
    parts.push(&body[start..]);
    parts
}

fn extract_inline_package(rhs: &str) -> Option<String> {
    let trimmed = rhs.trim();
    if !trimmed.starts_with('{') {
        return None;
    }
    let end = trimmed.rfind('}')?;
    let inner = &trimmed[1..end];
    for entry in split_top_level_commas(inner) {
        if let Some((k, v)) = split_top_level_eq(entry)
            && unquote_toml_str(k) == "package"
        {
            let pkg = unquote_toml_str(v);
            if !pkg.is_empty() {
                return Some(pkg);
            }
        }
    }
    None
}

fn classify_section(header: &str) -> Section {
    if header.starts_with('[') || header.ends_with(']') {
        return Section::Other;
    }
    let segs = split_dotted_segments(header);
    match segs.len() {
        1 => match segs[0].as_str() {
            "dependencies" => Section::NormalTable,
            "dev-dependencies" => Section::DevTable,
            _ => Section::Other,
        },
        2 => match segs[0].as_str() {
            "dependencies" => Section::NormalSubtable {
                alias: segs[1].clone(),
            },
            "dev-dependencies" => Section::DevSubtable {
                alias: segs[1].clone(),
            },
            _ => Section::Other,
        },
        3 if segs[0] == "target" => match segs[2].as_str() {
            "dependencies" => Section::NormalTable,
            "dev-dependencies" => Section::DevTable,
            _ => Section::Other,
        },
        4 if segs[0] == "target" => match segs[2].as_str() {
            "dependencies" => Section::NormalSubtable {
                alias: segs[3].clone(),
            },
            "dev-dependencies" => Section::DevSubtable {
                alias: segs[3].clone(),
            },
            _ => Section::Other,
        },
        _ => Section::Other,
    }
}

fn parse_manifest_deps(toml_src: &str) -> ManifestDeps {
    let mut deps = ManifestDeps::default();
    let mut section = Section::Other;
    let mut subtable_pkg: Option<String> = None;

    let mut pending = String::new();
    let mut bracket_depth = 0usize;
    let mut brace_depth = 0usize;

    let flush_subtable = |sec: &Section, pkg_override: &mut Option<String>, out: &mut ManifestDeps| {
        match sec {
            Section::NormalSubtable { alias } => {
                let real_pkg = pkg_override.take().unwrap_or_else(|| alias.clone());
                out.normal
                    .entry(real_pkg)
                    .or_insert_with(|| alias.replace('-', "_"));
            }
            Section::DevSubtable { alias } => {
                let real_pkg = pkg_override.take().unwrap_or_else(|| alias.clone());
                out.dev
                    .entry(real_pkg)
                    .or_insert_with(|| alias.replace('-', "_"));
            }
            _ => {
                *pkg_override = None;
            }
        }
    };

    for raw_line in toml_src.lines() {
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }

        if bracket_depth == 0 && brace_depth == 0 && line.starts_with('[') && line.ends_with(']') {
            flush_subtable(&section, &mut subtable_pkg, &mut deps);
            pending.clear();
            let header = &line[1..line.len() - 1];
            section = classify_section(header.trim());
            continue;
        }

        if !pending.is_empty() {
            pending.push(' ');
        }
        pending.push_str(line);
        update_depths(line, &mut bracket_depth, &mut brace_depth);
        if bracket_depth > 0 || brace_depth > 0 {
            continue;
        }

        let stmt = std::mem::take(&mut pending);
        let Some((lhs, rhs)) = split_top_level_eq(&stmt) else {
            continue;
        };
        let key = unquote_toml_str(lhs);
        if key.is_empty() {
            continue;
        }

        match &section {
            Section::NormalTable => {
                let real_pkg = extract_inline_package(rhs).unwrap_or_else(|| key.clone());
                deps.normal
                    .entry(real_pkg)
                    .or_insert_with(|| key.replace('-', "_"));
            }
            Section::DevTable => {
                let real_pkg = extract_inline_package(rhs).unwrap_or_else(|| key.clone());
                deps.dev
                    .entry(real_pkg)
                    .or_insert_with(|| key.replace('-', "_"));
            }
            Section::NormalSubtable { .. } | Section::DevSubtable { .. } => {
                if key == "package" {
                    let pkg = unquote_toml_str(rhs);
                    if !pkg.is_empty() {
                        subtable_pkg = Some(pkg);
                    }
                }
            }
            Section::Other => {}
        }
    }

    flush_subtable(&section, &mut subtable_pkg, &mut deps);
    deps
}

fn load_current_manifest_deps() -> Option<ManifestDeps> {
    let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR")?;
    let manifest_path = PathBuf::from(manifest_dir).join("Cargo.toml");
    let cache = MANIFEST_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(cached) = guard.get(&manifest_path)
    {
        return Some(cached.clone());
    }

    let content = std::fs::read_to_string(&manifest_path).ok()?;
    let parsed = parse_manifest_deps(&content);
    if let Ok(mut guard) = cache.lock() {
        guard.insert(manifest_path, parsed.clone());
    }
    Some(parsed)
}

fn find_dep<'a>(deps: &'a ManifestDeps, candidates: &[&'static str]) -> Option<(&'static str, &'a str)> {
    for &pkg in candidates {
        if let Some(alias) = deps.normal.get(pkg) {
            return Some((pkg, alias.as_str()));
        }
    }
    for &pkg in candidates {
        if let Some(alias) = deps.dev.get(pkg) {
            return Some((pkg, alias.as_str()));
        }
    }
    None
}

fn parse_path_or(path_str: &str, fallback: &str) -> syn::Path {
    syn::parse_str::<syn::Path>(path_str)
        .unwrap_or_else(|_| syn::parse_str::<syn::Path>(fallback).expect("valid fallback path"))
}

fn self_crate_prefix(pkg: &str, krate: Option<&str>) -> String {
    let norm = pkg.replace('-', "_");
    if krate == Some(norm.as_str()) {
        "crate".to_string()
    } else {
        format!("::{norm}")
    }
}

pub(crate) fn resolve_core_path() -> syn::Path {
    let pkg = std::env::var("CARGO_PKG_NAME").ok();
    let krate = std::env::var("CARGO_CRATE_NAME").ok();

    if let Some(ref pkg_name) = pkg {
        match pkg_name.as_str() {
            "parsql-core" => {
                let prefix = self_crate_prefix("parsql-core", krate.as_deref());
                return parse_path_or(&prefix, "parsql_core");
            }
            "parsql"
            | "parsql-sqlite"
            | "parsql-postgres"
            | "parsql-tokio-postgres"
            | "parsql-deadpool-postgres"
            | "parsql-scramdb" => {
                let prefix = self_crate_prefix(pkg_name, krate.as_deref());
                return parse_path_or(&format!("{prefix}::parsql_core"), "parsql_core");
            }
            _ => {}
        }
    }

    if let Some(deps) = load_current_manifest_deps()
        && let Some((pkg_name, alias)) = find_dep(
            &deps,
            &[
                "parsql-core",
                "parsql",
                "parsql-scramdb",
                "parsql-sqlite",
                "parsql-deadpool-postgres",
                "parsql-tokio-postgres",
                "parsql-postgres",
            ],
        )
    {
        let path = if pkg_name == "parsql-core" {
            format!("::{alias}")
        } else {
            format!("::{alias}::parsql_core")
        };
        return parse_path_or(&path, "parsql_core");
    }

    parse_path_or("parsql_core", "parsql_core")
}

fn resolve_backend_item_path(
    is_sqlite: bool,
    sqlite_item: &str,
    pg_item: &str,
) -> syn::Path {
    let pkg = std::env::var("CARGO_PKG_NAME").ok();
    let krate = std::env::var("CARGO_CRATE_NAME").ok();

    if let Some(ref pkg_name) = pkg {
        match (pkg_name.as_str(), is_sqlite) {
            ("parsql", true) => {
                let prefix = self_crate_prefix("parsql", krate.as_deref());
                return parse_path_or(&format!("{prefix}::__private::{sqlite_item}"), sqlite_item);
            }
            ("parsql", false) => {
                let prefix = self_crate_prefix("parsql", krate.as_deref());
                return parse_path_or(&format!("{prefix}::__private::{pg_item}"), pg_item);
            }
            ("parsql-sqlite", true) => {
                let prefix = self_crate_prefix("parsql-sqlite", krate.as_deref());
                return parse_path_or(&format!("{prefix}::{sqlite_item}"), sqlite_item);
            }
            (
                "parsql-postgres"
                | "parsql-tokio-postgres"
                | "parsql-deadpool-postgres"
                | "parsql-scramdb",
                false,
            ) => {
                let prefix = self_crate_prefix(pkg_name, krate.as_deref());
                return parse_path_or(&format!("{prefix}::{pg_item}"), pg_item);
            }
            _ => {}
        }
    }

    if let Some(deps) = load_current_manifest_deps() {
        if is_sqlite {
            if let Some((pkg_name, alias)) = find_dep(&deps, &["parsql-sqlite", "parsql"]) {
                let path = if pkg_name == "parsql" {
                    format!("::{alias}::__private::{sqlite_item}")
                } else {
                    format!("::{alias}::{sqlite_item}")
                };
                return parse_path_or(&path, sqlite_item);
            }
        } else if let Some((pkg_name, alias)) = find_dep(
            &deps,
            &[
                "parsql-scramdb",
                "parsql-deadpool-postgres",
                "parsql-tokio-postgres",
                "parsql-postgres",
                "parsql",
            ],
        ) {
            let path = if pkg_name == "parsql" {
                format!("::{alias}::__private::{pg_item}")
            } else {
                format!("::{alias}::{pg_item}")
            };
            return parse_path_or(&path, pg_item);
        }
    }

    let fallback = if is_sqlite { sqlite_item } else { pg_item };
    parse_path_or(fallback, fallback)
}

pub(crate) fn resolve_row_path(is_sqlite: bool) -> syn::Path {
    resolve_backend_item_path(is_sqlite, "SqliteRow", "PgRow")
}

pub(crate) fn resolve_to_sql_path(is_sqlite: bool) -> syn::Path {
    resolve_backend_item_path(is_sqlite, "SqliteToSql", "PgToSql")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_standard_and_workspace_deps() {
        let src = r#"
[package]
name = "downstream-app"
version = "0.1.0"

[dependencies]
parsql = { version = "0.6.0", features = ["scramdb-pool", "uuid"] }
parsql-core = { workspace = true }
serde = "1.0" # inline comment
        "#;
        let deps = parse_manifest_deps(src);
        assert_eq!(deps.normal.get("parsql").map(String::as_str), Some("parsql"));
        assert_eq!(
            deps.normal.get("parsql-core").map(String::as_str),
            Some("parsql_core")
        );
        assert_eq!(
            find_dep(&deps, &["parsql-core", "parsql"]),
            Some(("parsql-core", "parsql_core"))
        );
    }

    #[test]
    fn test_parse_renamed_inline_and_subtable_and_target_deps() {
        let src = r#"
[dependencies]
db = { package = "parsql-scramdb", version = "0.6.0", features = [
    "pool",
    "uuid", # comment inside array
] }

[dependencies.my_parsql]
package = "parsql"
version = "0.6.0"

[target.'cfg(unix)'.dependencies]
sql_lite = { package = "parsql-sqlite", version = "0.6.0" }

[workspace.dependencies]
parsql-postgres = "0.6.0"
        "#;
        let deps = parse_manifest_deps(src);
        assert_eq!(
            deps.normal.get("parsql-scramdb").map(String::as_str),
            Some("db")
        );
        assert_eq!(
            deps.normal.get("parsql").map(String::as_str),
            Some("my_parsql")
        );
        assert_eq!(
            deps.normal.get("parsql-sqlite").map(String::as_str),
            Some("sql_lite")
        );
        // `[workspace.dependencies]` must NOT leak into crate deps
        assert!(!deps.normal.contains_key("parsql-postgres"));
    }

    #[test]
    fn test_normal_dependencies_take_priority_over_dev_dependencies() {
        let src = r#"
[dev-dependencies]
parsql = "0.6.0"
parsql-sqlite = "0.6.0"

[dependencies]
app_db = { package = "parsql-scramdb", version = "0.6.0" }
        "#;
        let deps = parse_manifest_deps(src);
        assert_eq!(
            find_dep(&deps, &["parsql-scramdb", "parsql-sqlite", "parsql"]),
            Some(("parsql-scramdb", "app_db"))
        );
        assert_eq!(
            find_dep(&deps, &["parsql"]),
            Some(("parsql", "parsql"))
        );
        assert_eq!(find_dep(&deps, &["parsql-postgres"]), None);
    }
}
