#!/usr/bin/env python3
"""显式、无服务注册的安装包入口；仅使用 Python 标准库和 PostgreSQL 18 客户端。"""

import argparse
import hashlib
import ipaddress
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
from urllib.parse import unquote, urlsplit


class Refused(Exception):
    """固定错误码避免泄露配置、连接串和驱动错误。"""


def require(condition, code):
    if not condition:
        raise Refused(code)


def digest(path, algorithm="sha256"):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, algorithm).hexdigest()


def allowed(name):
    fixed = {"bin/api-server", "bin/worker", "install.py", "config.example.json",
             "INSTALL.md", "UPGRADE.md", "MIGRATIONS.json"}
    return name in fixed or name in {"web/index.html", "web/favicon.svg"} or bool(
        re.fullmatch(r"web/assets/[A-Za-z0-9_-]+\.(?:js|css|woff2?|svg|png|jpg|webp|ico)", name)
    )


def verify(root):
    require(root.is_dir() and not root.is_symlink(), "PKG_ROOT")
    files = {}
    for path in root.rglob("*"):
        require(not path.is_symlink(), "PKG_LINK")
        if path.is_dir():
            require(path.relative_to(root).as_posix() in {"bin", "web", "web/assets"}, "PKG_DIR")
            continue
        require(path.is_file(), "PKG_SPECIAL")
        name = path.relative_to(root).as_posix()
        require(allowed(name) or name in {"manifest.json", "SHA256SUMS"}, "PKG_ALLOWLIST")
        files[name] = path
    manifest = json.loads((root / "manifest.json").read_text(encoding="utf-8"))
    require(manifest["format"] == 1 and manifest["target"] == "x86_64-unknown-linux-gnu", "PKG_FORMAT")
    require(re.fullmatch(r"[0-9a-f]{40}", manifest["application_sha"]), "PKG_SHA")
    require(re.fullmatch(r"[0-9a-f]{40}", manifest["recipe_sha"]), "PKG_RECIPE")
    require(set(files) == set(manifest["files"]) | {"manifest.json", "SHA256SUMS"}, "PKG_FILES")
    require({"bin/api-server", "bin/worker", "web/index.html", "MIGRATIONS.json",
             "install.py", "config.example.json", "INSTALL.md", "UPGRADE.md"} <= set(files), "PKG_REQUIRED")
    for name, expected in manifest["files"].items():
        require(digest(files[name]) == expected, "PKG_HASH")
    expected_sums = {**manifest["files"], "manifest.json": digest(root / "manifest.json")}
    actual_sums = {}
    for line in (root / "SHA256SUMS").read_text(encoding="ascii").splitlines():
        hashed, name = line.split("  ", 1)
        require(name not in actual_sums, "PKG_DUPLICATE")
        actual_sums[name] = hashed
    require(expected_sums == actual_sums, "PKG_SUMS")
    return manifest


def configuration(path, root):
    require(path.is_absolute() and not path.is_symlink(), "CONFIG_PATH")
    info = path.stat()
    require(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid()
            and not info.st_mode & 0o077, "CONFIG_PERMISSIONS")
    require(not path.resolve().is_relative_to(root.resolve()), "CONFIG_OUTSIDE_PACKAGE")
    config = json.loads(path.read_text(encoding="utf-8"))
    keys = {"DATABASE_URL", "dedicated_database", "HTTP_ADDR", "AUTH_ORIGIN",
            "state_directory", "isolated_loopback"}
    require(set(config) == keys, "CONFIG_KEYS")
    require(all(isinstance(config[k], str) for k in keys - {"isolated_loopback"})
            and type(config["isolated_loopback"]) is bool, "CONFIG_TYPES")
    db = urlsplit(config["DATABASE_URL"])
    require(db.scheme in {"postgres", "postgresql"} and db.hostname in {"127.0.0.1", "::1", "localhost"}
            and db.username and db.password and not db.query and not db.fragment, "CONFIG_DATABASE")
    name = config["dedicated_database"]
    require(re.fullmatch(r"[a-z][a-z0-9_]{0,62}", name) and name not in {"postgres", "template0", "template1"}
            and unquote(db.path) == "/" + name, "CONFIG_DEDICATED_DATABASE")
    host, port = config["HTTP_ADDR"].rsplit(":", 1)
    host = host.strip("[]")
    require(ipaddress.ip_address(host).is_loopback and 0 < int(port) < 65536, "CONFIG_BIND")
    origin = urlsplit(config["AUTH_ORIGIN"])
    require(origin.hostname and not origin.username and not origin.password and not origin.path
            and not origin.query and not origin.fragment, "CONFIG_ORIGIN")
    if config["isolated_loopback"]:
        require(origin.scheme == "http" and origin.hostname in {"127.0.0.1", "::1", "localhost"}
                and (origin.port or 80) == int(port), "CONFIG_LOOPBACK")
    else:
        require(origin.scheme == "https" and not origin.hostname.endswith(".invalid"), "CONFIG_HTTPS")
    state = Path(config["state_directory"])
    require(state.is_absolute() and state.is_dir() and not state.is_symlink()
            and not state.resolve().is_relative_to(root.resolve()), "CONFIG_STATE")
    require(state.stat().st_uid == os.getuid() and not state.stat().st_mode & 0o077, "CONFIG_STATE_PERMISSIONS")
    return config


def environment(config, root):
    # 不继承开发令牌、夹具标志、PGOPTIONS 或其他未经校验的角色配置。
    env = {key: os.environ[key] for key in ("PATH", "HOME", "LANG", "TERM") if key in os.environ}
    env.update({key: config[key] for key in ("DATABASE_URL", "HTTP_ADDR", "AUTH_ORIGIN")})
    env["ADMIN_WEB_ROOT"] = str(root / "web")
    if config["isolated_loopback"]:
        env["AUTH_INSECURE_LOOPBACK"] = "1"
    return env


def sql(config, statement):
    env = {key: os.environ[key] for key in ("PATH", "HOME", "LANG") if key in os.environ}
    env.update(PGDATABASE=config["DATABASE_URL"], PGCONNECT_TIMEOUT="3",
               PGOPTIONS="-c statement_timeout=5000 -c lock_timeout=2000")
    client = subprocess.run(["psql", "--version"], text=True, capture_output=True, env=env, timeout=5)
    require(client.returncode == 0 and re.match(r"psql \(PostgreSQL\) 18(?:\.|\s)", client.stdout), "DATABASE_CLIENT_VERSION")
    result = subprocess.run(["psql", "-X", "-qAt", "-v", "ON_ERROR_STOP=1"],
                            input=statement, text=True, capture_output=True, env=env, timeout=10)
    require(result.returncode == 0, "DATABASE_CHECK")
    return result.stdout.strip()


def schema(config, root, complete):
    metadata = json.loads((root / "MIGRATIONS.json").read_text(encoding="utf-8"))
    facts = json.loads(sql(config, """SELECT json_build_object(
      'version', current_setting('server_version_num')::int,
      'database', current_database(), 'safe_role', NOT (rolsuper OR rolcreatedb OR rolcreaterole),
      'tables', (SELECT coalesce(json_agg(tablename ORDER BY tablename), '[]'::json)
                 FROM pg_tables WHERE schemaname NOT IN ('pg_catalog','information_schema')),
      'schemas', (SELECT coalesce(json_agg(nspname), '[]'::json) FROM pg_namespace
                  WHERE nspname NOT LIKE 'pg_%' AND nspname NOT IN ('public','information_schema')))
      FROM pg_roles WHERE rolname=current_user;"""))
    require(180000 <= facts["version"] < 190000 and facts["safe_role"]
            and facts["database"] == config["dedicated_database"] and not facts["schemas"], "DATABASE_IDENTITY")
    tables = set(facts["tables"])
    expected = set(metadata["tables"]) | {"_sqlx_migrations"}
    require(tables <= expected, "DATABASE_FOREIGN_TABLES")
    if "_sqlx_migrations" in tables:
        applied = json.loads(sql(config, """SELECT coalesce(json_agg(json_build_object(
          'version',version,'success',success,'checksum',encode(checksum,'hex')) ORDER BY version), '[]'::json)
          FROM _sqlx_migrations;"""))
    else:
        require(not tables, "SCHEMA_UNTRACKED")
        applied = []
    migrations = metadata["migrations"]
    require(len(applied) <= len(migrations), "SCHEMA_NEWER")
    for actual, migration in zip(applied, migrations):
        require(actual["success"] and actual["version"] == migration["version"]
                and actual["checksum"] == migration["sha384"], "SCHEMA_DIVERGED")
    if complete:
        require(len(applied) == len(migrations) and tables == expected, "SCHEMA_PENDING")


def main():
    parser = argparse.ArgumentParser(description="显式校验、迁移、初始化与前台运行；不注册系统服务")
    parser.add_argument("command", choices=["verify", "version", "check", "migrate", "init-admin", "api", "worker"])
    parser.add_argument("--config", type=Path)
    args = parser.parse_args()
    root = Path(__file__).resolve().parent
    manifest = verify(root)
    if args.command in {"verify", "version"}:
        print(json.dumps({key: manifest[key] for key in ("version", "application_sha", "recipe_sha", "target")}, sort_keys=True))
        return
    require(sys.platform == "linux" and os.uname().machine == "x86_64", "PLATFORM")
    release = Path("/etc/os-release").read_text(encoding="utf-8")
    require('ID=ubuntu\n' in release and 'VERSION_ID="24.04"' in release, "PLATFORM_RELEASE")
    require(os.geteuid() != 0, "RUN_AS_DEDICATED_USER")
    require(args.config is not None, "CONFIG_REQUIRED")
    config = configuration(args.config, root)
    if args.command == "init-admin":
        require(sys.stdin.isatty() and sys.stderr.isatty(), "INIT_LOCAL_TERMINAL")
    schema(config, root, complete=args.command != "migrate")
    if args.command == "check":
        print("PACKAGE_SCHEMA_CONFIG_OK")
        return
    env = environment(config, root)
    binary = root / "bin" / ("worker" if args.command == "worker" else "api-server")
    command = [str(binary)]
    if args.command in {"migrate", "init-admin"}:
        command.append("--" + args.command)
    if args.command == "migrate":
        result = subprocess.run(command, env=env, timeout=40, capture_output=True)
        require(result.returncode == 0, "MIGRATION_FAILED")
        schema(config, root, complete=True)
        print("MIGRATION_OK")
    else:
        os.chdir(config["state_directory"])
        os.execve(binary, command, env)


if __name__ == "__main__":
    try:
        main()
    except Refused as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError):
        print("PACKAGE_INPUT_OR_RUNTIME_ERROR", file=sys.stderr)
        sys.exit(1)
