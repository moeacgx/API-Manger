#!/usr/bin/env python3
"""只构建明确发布文件；源码 SHA 与打包工具 SHA 分开记录。"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tomllib

from install import allowed, digest, require, verify, package_format

RECIPE = Path(__file__).resolve().parent.parent


def output(*args, cwd):
    return subprocess.check_output(args, cwd=cwd, text=True).strip()


def build_binaries(source, sha):
    names = ["api-server", "worker"]
    if package_format(sha) == 2:
        # 检查候选自身受版本控制的源，不能用配方目录或现成目标补齐。
        required = {"crates/migration-plan/Cargo.toml", "crates/migration-plan/src/main.rs"}
        tracked = set(output("git", "ls-tree", "-r", "--name-only", "HEAD", cwd=source).splitlines())
        require(required <= tracked, "BUILD_PLANNER_SOURCE")
        cargo = tomllib.loads((source / "Cargo.toml").read_text())
        planner = tomllib.loads((source / "crates/migration-plan/Cargo.toml").read_text())
        require("crates/migration-plan" in cargo["workspace"]["members"]
                and planner["package"]["name"] == "api-manger-migration-plan", "BUILD_PLANNER_SOURCE")
        names.append("api-manger-migration-plan")
    return names


def cargo_command(names, target):
    command = ["cargo", "build", "--release", "--locked", "--no-default-features", "--target", target]
    for name in names:
        command.extend(["-p", name, "--bin", name])
    return command


def build(source, destination, expected_sha):
    source, destination = source.resolve(), destination.resolve()
    pins = json.loads((RECIPE / "packaging/toolchain.json").read_text())
    require(sys.platform == "linux" and os.uname().machine == "x86_64", "BUILD_PLATFORM")
    release = Path("/etc/os-release").read_text()
    require('ID=ubuntu\n' in release and 'VERSION_ID="24.04"' in release, "BUILD_OS")
    sha = output("git", "rev-parse", "HEAD", cwd=source)
    recipe_sha = output("git", "rev-parse", "HEAD", cwd=RECIPE)
    require(sha == expected_sha and re.fullmatch(r"[0-9a-f]{40}", sha), "BUILD_CHECKOUT_SHA")
    require(not output("git", "status", "--porcelain", "--untracked-files=no", cwd=source), "BUILD_DIRTY")
    require(not output("git", "status", "--porcelain", "--untracked-files=no", cwd=RECIPE), "RECIPE_DIRTY")
    cargo = tomllib.loads((source / "Cargo.toml").read_text())
    version = cargo["workspace"]["package"]["version"]
    frontend = json.loads((source / "apps/admin-web/package.json").read_text())
    require(version == frontend["version"], "VERSION_MISMATCH")
    require(tomllib.loads((source / "rust-toolchain.toml").read_text())["toolchain"]["channel"] == pins["rust"], "RUST_PIN")
    require(frontend["packageManager"] == "pnpm@" + pins["pnpm"], "PNPM_PIN")
    tools = {tool: output(tool, "--version", cwd=source) for tool in ("rustc", "cargo", "node", "pnpm")}
    require(tools["rustc"].split()[1] == pins["rust"] and tools["cargo"].split()[1] == pins["rust"]
            and tools["node"] == "v" + pins["node"] and tools["pnpm"] == pins["pnpm"], "BUILD_TOOLCHAIN")
    lockfiles = {name: digest(source / name) for name in ("Cargo.lock", "apps/admin-web/pnpm-lock.yaml")}
    # 每个 SHA 独占目标目录，不复用其他特性构建出的可执行文件。
    names = build_binaries(source, sha)
    target = destination / ("target-" + sha)
    target.mkdir(parents=True, exist_ok=False)
    env = dict(os.environ, CARGO_TARGET_DIR=str(target))
    subprocess.run(cargo_command(names, pins["target"]), cwd=source, env=env, check=True)
    subprocess.run(["pnpm", "install", "--frozen-lockfile"], cwd=source / "apps/admin-web", check=True)
    subprocess.run(["pnpm", "build"], cwd=source / "apps/admin-web", check=True)
    require(lockfiles == {name: digest(source / name) for name in lockfiles}, "LOCK_CHANGED")
    label = f"api-manger-{version}-{sha}-linux-x86_64"
    root = destination / label
    root.mkdir(parents=True, exist_ok=False)
    (root / "bin").mkdir()
    for name in names:
        shutil.copyfile(target / pins["target"] / "release" / name, root / "bin" / name)
        (root / "bin" / name).chmod(0o755)
    for name in ("install.py", "config.example.json"):
        shutil.copyfile(RECIPE / "packaging" / name, root / name)
    for name, source_name in (("INSTALL.md", "installation.md"), ("UPGRADE.md", "upgrade-recovery.md")):
        shutil.copyfile(RECIPE / "docs" / source_name, root / name)
    if package_format(sha) == 2:
        shutil.copyfile(RECIPE / "packaging/migration-plan.md", root / "MIGRATION-PLAN.md")
    dist = source / "apps/admin-web/dist"
    for path in sorted(dist.rglob("*")):
        require(not path.is_symlink(), "WEB_SYMLINK")
        if path.is_file():
            relative = "web/" + path.relative_to(dist).as_posix()
            require(allowed(relative), "WEB_ALLOWLIST")
            copied = root / relative
            copied.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(path, copied)
    migrations, tables = [], set()
    for path in sorted((source / "migrations").glob("*.sql")):
        data = path.read_bytes()
        migrations.append({"name": path.name, "version": int(path.name.split("_", 1)[0]),
                           "sha256": hashlib.sha256(data).hexdigest(), "sha384": hashlib.sha384(data).hexdigest()})
        tables.update(re.findall(r"CREATE TABLE\s+(\w+)", data.decode(), flags=re.I))
    (root / "MIGRATIONS.json").write_text(json.dumps({"migrations": migrations, "tables": sorted(tables)}, indent=2) + "\n")
    files = {p.relative_to(root).as_posix(): digest(p) for p in sorted(root.rglob("*")) if p.is_file()}
    manifest = {"format": package_format(sha), "version": version, "application_sha": sha, "recipe_sha": recipe_sha,
                "target": pins["target"], "supported_platforms": ["Ubuntu 24.04 Linux x86-64; PostgreSQL 18"],
                "tools": tools, "lockfiles": lockfiles, "migrations": migrations, "files": files,
                "integrity": "SHA-256 checksums, not a digital signature",
                "capability": "installation rehearsal only; no real external business execution evidence"}
    (root / "manifest.json").write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
    sums = {**files, "manifest.json": digest(root / "manifest.json")}
    (root / "SHA256SUMS").write_text("".join(f"{hashed}  {name}\n" for name, hashed in sorted(sums.items())))
    verify(root)
    archive = destination / (label + ".tar.gz")
    timestamp = int(output("git", "show", "-s", "--format=%ct", "HEAD", cwd=source))
    with tarfile.open(archive, "w:gz") as tar:
        for path in sorted(root.rglob("*")):
            if path.is_file():
                info = tar.gettarinfo(str(path), arcname=label + "/" + path.relative_to(root).as_posix())
                info.uid = info.gid = 0
                info.uname = info.gname = ""
                info.mtime = timestamp
                with path.open("rb") as stream:
                    tar.addfile(info, stream)
    (destination / (archive.name + ".sha256")).write_text(f"{digest(archive)}  {archive.name}\n")
    print(json.dumps({"archive": archive.name, "sha256": digest(archive), "application_sha": sha, "recipe_sha": recipe_sha}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--expected-sha", required=True)
    options = parser.parse_args()
    build(options.source, options.output, options.expected_sha)
