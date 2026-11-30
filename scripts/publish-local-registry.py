#!/usr/bin/env python3
"""Publish parsql workspace crates to the local Cargo registry with strict SemVer no-overwrite enforcement."""

import argparse
import copy
import hashlib
import json
import os
import re
import shutil
import subprocess
import tarfile
import tempfile
import tomllib
from pathlib import Path

PARSQL_ROOT = Path(__file__).resolve().parent.parent
DEFAULT_LOCAL_REG = Path.home() / ".cargo" / "local-registry"
CRATES_IO_INDEX = "https://github.com/rust-lang/crates.io-index"
SEMVER_RE = re.compile(r"^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$")
BARE_KEY_RE = re.compile(r"^[A-Za-z0-9_-]+$")

# Publish in dependency order (11 workspace crates)
CRATES = [
    ("parsql-core", PARSQL_ROOT / "parsql-core", False),
    ("parsql-macros", PARSQL_ROOT / "parsql-macros", False),
    ("parsql-sqlite", PARSQL_ROOT / "parsql-sqlite", False),
    ("parsql-postgres", PARSQL_ROOT / "parsql-postgres", False),
    ("parsql-tokio-postgres", PARSQL_ROOT / "parsql-tokio-postgres", False),
    ("parsql-deadpool-postgres", PARSQL_ROOT / "parsql-deadpool-postgres", False),
    ("parsql-scramdb", PARSQL_ROOT / "parsql-scramdb", False),
    ("parsql-migrations", PARSQL_ROOT / "parsql-migrations", False),
    ("parsql-mcp", PARSQL_ROOT / "parsql-mcp", False),
    ("parsql-cli", PARSQL_ROOT / "parsql-cli", False),
    ("parsql", PARSQL_ROOT, True),
]

INTERNAL_CRATES = {name for name, _, _ in CRATES}
ROOT_INCLUDE_NAMES = [
    "Cargo.toml",
    "src",
    "README.md",
    "CHANGELOG.md",
    "LICENSE",
    "LICENSE-APACHE",
    "LICENSE-MIT",
]
SKIP_DIR_NAMES = {"target", ".git", "node_modules", "__pycache__"}


def ignore_filter(_dir: str, names: list[str]) -> list[str]:
    return [n for n in names if n in SKIP_DIR_NAMES or n.endswith(".orig")]


def index_file_path(index_dir: Path, crate_name: str) -> Path:
    lower = crate_name.lower()
    if len(lower) == 1:
        return index_dir / "1" / lower
    if len(lower) == 2:
        return index_dir / "2" / lower
    if len(lower) == 3:
        return index_dir / "3" / lower[0] / lower
    return index_dir / lower[:2] / lower[2:4] / lower


def build_index_deps(manifest: dict) -> list[dict]:
    deps: list[dict] = []
    sections = [
        ("normal", manifest.get("dependencies", {})),
        ("dev", manifest.get("dev-dependencies", {})),
        ("build", manifest.get("build-dependencies", {})),
    ]
    for kind, table in sections:
        if not isinstance(table, dict):
            continue
        for dep_key, spec in table.items():
            if isinstance(spec, str):
                req = spec
                features = []
                optional = False
                default_features = True
                registry = CRATES_IO_INDEX
                pkg_name = dep_key
            elif isinstance(spec, dict):
                pkg_name = spec.get("package", dep_key)
                req = spec.get("version", "*")
                features = list(spec.get("features", []))
                optional = bool(spec.get("optional", False))
                default_features = bool(spec.get("default-features", True))
                reg_val = spec.get("registry")
                registry = None if reg_val == "local" else CRATES_IO_INDEX
            else:
                continue

            entry = {
                "name": pkg_name,
                "req": req,
                "features": features,
                "optional": optional,
                "default_features": default_features,
                "target": None,
                "kind": kind,
                "registry": registry,
            }
            if pkg_name != dep_key:
                entry["package"] = dep_key
            deps.append(entry)
    return deps


def resolve_dep_table(
    raw_table: dict,
    ws_deps: dict,
    ws_version: str,
) -> dict:
    resolved: dict = {}
    for dep_key, spec in raw_table.items():
        if isinstance(spec, str):
            if dep_key in INTERNAL_CRATES:
                resolved[dep_key] = {
                    "version": ws_version,
                    "registry": "local",
                }
            else:
                resolved[dep_key] = spec
            continue

        if not isinstance(spec, dict):
            resolved[dep_key] = copy.deepcopy(spec)
            continue

        entry = copy.deepcopy(spec)
        if entry.pop("workspace", False) is True:
            ws_spec = ws_deps.get(dep_key)
            if ws_spec is None:
                raise RuntimeError(f"Dependency '{dep_key}' marked workspace=true not found in [workspace.dependencies]")
            if isinstance(ws_spec, str):
                merged = {"version": ws_spec}
            else:
                merged = copy.deepcopy(ws_spec)
            ws_features = list(merged.get("features", []))
            local_features = list(entry.get("features", []))
            for k, v in entry.items():
                if k == "features":
                    continue
                merged[k] = v
            if ws_features or local_features:
                merged["features"] = list(dict.fromkeys(ws_features + local_features))
            entry = merged

        pkg_name = entry.get("package", dep_key)
        is_internal = pkg_name in INTERNAL_CRATES or "path" in entry
        if is_internal and pkg_name in INTERNAL_CRATES:
            entry.pop("path", None)
            entry["version"] = ws_version
            entry["registry"] = "local"
        elif "path" in entry:
            raise RuntimeError(f"Unexpected non-internal path dependency '{dep_key}': {entry}")

        resolved[dep_key] = entry
    return resolved


def resolve_manifest(raw_manifest: dict, root_manifest: dict) -> dict:
    ws = root_manifest.get("workspace", {})
    ws_pkg = ws.get("package", {})
    ws_deps = ws.get("dependencies", {})
    ws_lints = ws.get("lints", {})
    ws_version = str(ws_pkg["version"])

    out: dict = {}

    pkg = copy.deepcopy(raw_manifest["package"])
    for key, val in list(pkg.items()):
        if isinstance(val, dict) and val.get("workspace") is True:
            if key not in ws_pkg:
                raise RuntimeError(f"Package field '{key}' marked workspace=true missing from [workspace.package]")
            pkg[key] = copy.deepcopy(ws_pkg[key])
    out["package"] = pkg

    for section in ("lib", "bin", "bench", "example", "features"):
        if section in raw_manifest:
            out[section] = copy.deepcopy(raw_manifest[section])

    for dep_section in ("dependencies", "dev-dependencies", "build-dependencies"):
        if dep_section in raw_manifest:
            out[dep_section] = resolve_dep_table(raw_manifest[dep_section], ws_deps, ws_version)

    if "lints" in raw_manifest:
        raw_lints = raw_manifest["lints"]
        if isinstance(raw_lints, dict) and raw_lints.get("workspace") is True:
            out["lints"] = copy.deepcopy(ws_lints)
        else:
            out["lints"] = copy.deepcopy(raw_lints)

    return out


def format_toml_key(key: str) -> str:
    if BARE_KEY_RE.match(key):
        return key
    return json.dumps(key, ensure_ascii=False)


def format_toml_scalar(val) -> str:
    if isinstance(val, bool):
        return "true" if val else "false"
    if isinstance(val, int):
        return str(val)
    if isinstance(val, float):
        return repr(val)
    if isinstance(val, str):
        return json.dumps(val, ensure_ascii=False)
    if isinstance(val, list):
        return "[" + ", ".join(format_toml_scalar(v) for v in val) + "]"
    if isinstance(val, dict):
        preferred = ["package", "path", "version", "registry", "default-features", "features", "optional"]
        ordered_keys = [k for k in preferred if k in val] + [k for k in val if k not in preferred]
        parts = [f"{format_toml_key(k)} = {format_toml_scalar(val[k])}" for k in ordered_keys]
        return "{ " + ", ".join(parts) + " }"
    raise TypeError(f"Unsupported TOML value type: {type(val)} ({val!r})")


def emit_table(lines: list[str], header: str, tbl: dict, nested_inline_keys: set[str] | None = None) -> None:
    scalars: list[tuple[str, object]] = []
    subtables: list[tuple[str, dict]] = []
    for k, v in tbl.items():
        if isinstance(v, dict) and (nested_inline_keys is None or k not in nested_inline_keys):
            subtables.append((k, v))
        else:
            scalars.append((k, v))
    if scalars or not subtables:
        lines.append(f"[{header}]")
        for k, v in scalars:
            lines.append(f"{format_toml_key(k)} = {format_toml_scalar(v)}")
        lines.append("")
    for sub_k, sub_v in subtables:
        emit_table(lines, f"{header}.{format_toml_key(sub_k)}", sub_v, nested_inline_keys=nested_inline_keys)


def serialize_manifest(manifest: dict) -> str:
    lines: list[str] = []

    emit_table(lines, "package", manifest["package"])

    if "lib" in manifest:
        emit_table(lines, "lib", manifest["lib"])

    for arr_name in ("bin", "bench", "example"):
        if arr_name in manifest:
            for item in manifest[arr_name]:
                lines.append(f"[[{arr_name}]]")
                for k, v in item.items():
                    lines.append(f"{format_toml_key(k)} = {format_toml_scalar(v)}")
                lines.append("")

    if "features" in manifest:
        emit_table(lines, "features", manifest["features"])

    for dep_sec in ("dependencies", "dev-dependencies", "build-dependencies"):
        if dep_sec in manifest:
            dep_keys = set(manifest[dep_sec].keys())
            emit_table(lines, dep_sec, manifest[dep_sec], nested_inline_keys=dep_keys)

    if "lints" in manifest:
        emit_table(lines, "lints", manifest["lints"])

    text = "\n".join(lines).rstrip() + "\n"
    reparsed = tomllib.loads(text)
    assert "workspace" not in reparsed, "Unexpected [workspace] in staged Cargo.toml"
    assert "profile" not in reparsed, "Unexpected [profile] in staged Cargo.toml"
    return text


def assert_no_workspace_markers(obj, ctx: str) -> None:
    if isinstance(obj, dict):
        if "workspace" in obj:
            raise RuntimeError(f"Unresolved 'workspace' marker remained in {ctx}: {obj}")
        for k, v in obj.items():
            assert_no_workspace_markers(v, f"{ctx}.{k}")
    elif isinstance(obj, list):
        for i, v in enumerate(obj):
            assert_no_workspace_markers(v, f"{ctx}[{i}]")


def check_preflight(
    crates_dir: Path,
    index_dir: Path,
    root_manifest: dict,
    allow_overwrite: bool,
) -> dict[str, str]:
    versions: dict[str, str] = {}
    conflicts: list[str] = []
    ws_version = str(root_manifest["workspace"]["package"]["version"])

    for crate_name, src_dir, _ in CRATES:
        raw = tomllib.loads((src_dir / "Cargo.toml").read_text(encoding="utf-8"))
        resolved = resolve_manifest(raw, root_manifest)
        vers = str(resolved["package"]["version"])
        if not SEMVER_RE.match(vers):
            raise RuntimeError(f"Invalid SemVer version '{vers}' in {src_dir / 'Cargo.toml'}")
        if vers != ws_version:
            raise RuntimeError(f"Version mismatch for {crate_name}: {vers} != {ws_version}")
        versions[crate_name] = vers

        if not allow_overwrite:
            crate_archive = crates_dir / f"{crate_name}-{vers}.crate"
            if crate_archive.exists():
                conflicts.append(f"Archive already exists: {crate_archive}")

            idx_path = index_file_path(index_dir, crate_name)
            if idx_path.exists():
                for line in idx_path.read_text(encoding="utf-8").splitlines():
                    if not line.strip():
                        continue
                    obj = json.loads(line)
                    if obj.get("vers") == vers:
                        conflicts.append(f"Index entry already contains {crate_name} v{vers} ({idx_path})")
                        break

    if conflicts:
        details = "\n  - ".join(conflicts)
        raise SystemExit(
            "ERROR: Refusing to overwrite already published crate version(s).\n"
            f"Bump patch/minor version or pass --allow-overwrite explicitly.\n  - {details}"
        )

    return versions


def stage_crate_dir(src_dir: Path, stage_dir: Path, is_root_facade: bool) -> None:
    if not is_root_facade:
        shutil.copytree(src_dir, stage_dir, ignore=ignore_filter)
        return

    stage_dir.mkdir(parents=True, exist_ok=True)
    for item_name in ROOT_INCLUDE_NAMES:
        src_item = src_dir / item_name
        if not src_item.exists():
            raise RuntimeError(f"Expected root parsql item missing: {src_item}")
        dst_item = stage_dir / item_name
        if src_item.is_dir():
            shutil.copytree(src_item, dst_item, ignore=ignore_filter)
        else:
            shutil.copy2(src_item, dst_item)


def main() -> None:
    parser = argparse.ArgumentParser(description="Publish parsql workspace crates to Cargo local registry.")
    parser.add_argument(
        "--registry",
        type=Path,
        default=DEFAULT_LOCAL_REG,
        help="Path to local registry root (default: ~/.cargo/local-registry)",
    )
    parser.add_argument(
        "--allow-overwrite",
        action="store_true",
        help="Allow overwriting an already published version (disabled by default to keep Cargo cache valid).",
    )
    args = parser.parse_args()

    local_reg: Path = args.registry
    crates_dir = local_reg / "crates"
    index_dir = local_reg / "index"

    crates_dir.mkdir(parents=True, exist_ok=True)
    if not (index_dir / ".git").exists():
        raise RuntimeError(f"Expected git index repo at {index_dir}")

    root_manifest = tomllib.loads((PARSQL_ROOT / "Cargo.toml").read_text(encoding="utf-8"))
    check_preflight(crates_dir, index_dir, root_manifest, args.allow_overwrite)

    with tempfile.TemporaryDirectory(prefix="parsql_stage_") as tmp:
        tmp_path = Path(tmp)
        published_summary = []

        for crate_name, src_dir, is_root_facade in CRATES:
            raw_manifest = tomllib.loads((src_dir / "Cargo.toml").read_text(encoding="utf-8"))
            resolved_manifest = resolve_manifest(raw_manifest, root_manifest)
            assert_no_workspace_markers(resolved_manifest, crate_name)

            vers = str(resolved_manifest["package"]["version"])
            pkg_dir_name = f"{crate_name}-{vers}"
            stage_dir = tmp_path / pkg_dir_name

            stage_crate_dir(src_dir, stage_dir, is_root_facade)
            toml_text = serialize_manifest(resolved_manifest)
            (stage_dir / "Cargo.toml").write_text(toml_text, encoding="utf-8", newline="\n")

            staged_manifest = tomllib.loads((stage_dir / "Cargo.toml").read_text(encoding="utf-8"))
            assert_no_workspace_markers(staged_manifest, f"staged:{crate_name}")

            crate_archive = crates_dir / f"{pkg_dir_name}.crate"
            with tarfile.open(crate_archive, "w:gz") as tf:
                for root, dirs, files in os.walk(stage_dir):
                    dirs.sort()
                    files.sort()
                    root_p = Path(root)
                    for fname in files:
                        fpath = root_p / fname
                        rel = fpath.relative_to(tmp_path).as_posix()
                        tf.add(fpath, arcname=rel, recursive=False)

            cksum = hashlib.sha256(crate_archive.read_bytes()).hexdigest()
            features_map = staged_manifest.get("features", {})
            index_entry = {
                "name": crate_name,
                "vers": vers,
                "deps": build_index_deps(staged_manifest),
                "cksum": cksum,
                "features": {},
                "features2": features_map,
                "yanked": False,
                "links": None,
                "v": 2,
            }

            idx_path = index_file_path(index_dir, crate_name)
            idx_path.parent.mkdir(parents=True, exist_ok=True)
            existing_lines = []
            if idx_path.exists():
                for line in idx_path.read_text(encoding="utf-8").splitlines():
                    if not line.strip():
                        continue
                    obj = json.loads(line)
                    if obj.get("vers") != vers:
                        existing_lines.append(line.strip())
            existing_lines.append(json.dumps(index_entry, separators=(",", ":")))
            with open(idx_path, "w", encoding="utf-8", newline="\n") as f:
                for line in existing_lines:
                    f.write(line + "\n")

            published_summary.append((crate_name, vers, crate_archive.name, cksum[:12], str(idx_path)))

    subprocess.run(["git", "-C", str(index_dir), "add", "-A"], check=True)
    status = subprocess.run(
        ["git", "-C", str(index_dir), "status", "--porcelain"],
        check=True,
        capture_output=True,
        text=True,
    )
    if status.stdout.strip():
        pub_ver = published_summary[0][1] if published_summary else "unknown"
        subprocess.run(
            ["git", "-C", str(index_dir), "commit", "-m", f"Publish parsql v{pub_ver} workspace crates"],
            check=True,
        )
    else:
        print("Index already up to date (no changes to commit).")

    for name, vers, arc, sha, idx in published_summary:
        print(f"PUBLISHED {name} v{vers} -> {arc} (sha256:{sha}...) | index: {idx}")


if __name__ == "__main__":
    main()
