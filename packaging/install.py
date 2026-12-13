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
from urllib.parse import urlsplit


# 诊断协议只允许完整固定码；原始驱动错误不得进入此集合。
ERROR_CODES = frozenset("""PKG_ROOT PKG_LINK PKG_DIR PKG_SPECIAL PKG_ALLOWLIST PKG_FORMAT
PKG_CONTRACT PKG_SHA PKG_RECIPE PKG_FILES PKG_REQUIRED PKG_HASH PKG_SUMS PKG_DUPLICATE
CONFIG_PATH CONFIG_PERMISSIONS CONFIG_OUTSIDE_PACKAGE CONFIG_KEYS CONFIG_TYPES CONFIG_READ_FEATURES_FORMAT
CONFIG_DATABASE CONFIG_DEDICATED_DATABASE CONFIG_BIND CONFIG_ORIGIN CONFIG_LOOPBACK CONFIG_DISCOVERY
CONFIG_HTTPS CONFIG_STATE CONFIG_STATE_PERMISSIONS CONFIG_REQUIRED CONFIG_UPSTREAM_PAT CONFIG_MODEL_TEST CONFIG_SITE_CONNECTION CONFIG_OPS_KNOWLEDGE_MODE PLATFORM PLATFORM_RELEASE
RUN_AS_DEDICATED_USER INIT_LOCAL_TERMINAL DATABASE_CLIENT_VERSION DATABASE_CHECK
DATABASE_IDENTITY DATABASE_FOREIGN_TABLES SCHEMA_UNTRACKED SCHEMA_NEWER SCHEMA_DIVERGED
SCHEMA_PENDING MIGRATION_FAILED PACKAGE_INPUT_OR_RUNTIME_ERROR""".split())


class Refused(Exception):
    """固定错误码避免泄露配置、连接串和驱动错误。"""


def require(condition, code):
    if not condition:
        raise Refused(code)


def digest(path, algorithm="sha256"):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, algorithm).hexdigest()


def connection_fields(config):
    # 安装合同限定无编码的 ASCII 子集；拒绝 URL 解析器可能静默规范化的输入。
    raw = config["DATABASE_URL"]
    require(isinstance(raw, str), "CONFIG_DATABASE")
    match = re.fullmatch(
        r"postgres(?:ql)?://([A-Za-z_][A-Za-z0-9_.-]{0,62}):"
        r"([A-Za-z0-9._~-]{1,1024})@(127\.0\.0\.1|\[::1\])"
        r"(?::([1-9][0-9]{0,4}))?/([a-z][a-z0-9_]{0,62})", raw, flags=re.ASCII)
    require(match is not None, "CONFIG_DATABASE")
    user, secret, host, port, database = match.groups()
    port = port or "5432"
    require(int(port) <= 65535, "CONFIG_DATABASE")
    require(database == config["dedicated_database"] and database not in {"postgres", "template0", "template1"},
            "CONFIG_DEDICATED_DATABASE")
    # 此子集中没有百分号转义，解码后的用户名/密码与原始字段相同。
    return {"PGHOST": host.strip("[]"), "PGHOSTADDR": host.strip("[]"), "PGPORT": port,
            "PGUSER": user, "PGPASSWORD": secret, "PGDATABASE": database}


def client_environment():
    # 不继承 libpq 配置、用户 HOME 或 PSQLRC；不允许服务名与 passfile 覆盖连接。
    env = {key: os.environ[key] for key in ("PATH", "SYSTEMROOT") if key in os.environ}
    env.update(LANG="C", LC_ALL="C")
    return env


def connection_environment(config):
    return {**client_environment(), **connection_fields(config), "PGCONNECT_TIMEOUT": "3",
            "PGOPTIONS": "-c statement_timeout=5000 -c lock_timeout=2000",
            "PGPASSFILE": os.devnull, "PGSERVICEFILE": os.devnull, "PGSSLMODE": "prefer"}


LEGACY_SHA = "d5d988acdbe61204d88a4709f2a8a85f7a5de63c"
PLANNER_FILES = {"bin/api-manger-migration-plan", "MIGRATION-PLAN.md"}


def package_format(sha):
    # 只有固定旧对照允许旧契约；候选缺少源码时必须构建失败。
    return 1 if sha == LEGACY_SHA else 2


def allowed(name):
    fixed = {"bin/api-server", "bin/worker", "install.py", "config.example.json",
             "INSTALL.md", "UPGRADE.md", "MIGRATIONS.json"}
    return name in fixed | PLANNER_FILES or name in {"web/index.html", "web/favicon.svg"} or bool(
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
    require(manifest["format"] in {1, 2} and manifest["target"] == "x86_64-unknown-linux-gnu", "PKG_FORMAT")
    require(re.fullmatch(r"[0-9a-f]{40}", manifest["application_sha"]), "PKG_SHA")
    require(re.fullmatch(r"[0-9a-f]{40}", manifest["recipe_sha"]), "PKG_RECIPE")
    require(manifest["format"] == package_format(manifest["application_sha"]), "PKG_CONTRACT")
    if manifest["format"] == 2:
        require(PLANNER_FILES <= set(files), "PKG_REQUIRED")
    else:
        require(not PLANNER_FILES & set(files), "PKG_CONTRACT")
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


# 仅将受保护配置中的字面 true 传给 API；其他角色与宿主环境均无授权作用。
READ_FEATURES = {
    "finance_read_enabled": "API_MANGER_FINANCE_READ_ENABLED",
    "traffic_history_enabled": "API_MANGER_TRAFFIC_HISTORY_ENABLED",
}


DISCOVERY_FIELDS = {
    'discovery_sources': 'API_MANGER_DISCOVERY_SOURCES_JSON',
    'discovery_fetch_grants': 'API_MANGER_DISCOVERY_FETCH_GRANTS_JSON',
}


def _discovery_environment(config):
    # 校验安装边界；许可有效期、固定目标和采集能力仍由 API 的来源合同裁决。
    env, ids = {}, set()
    for key, variable in DISCOVERY_FIELDS.items():
        entries = config.get(key, [])
        require(isinstance(entries, list) and len(ids) + len(entries) <= 32, 'CONFIG_DISCOVERY')
        if not entries:
            continue
        fetching = key == 'discovery_fetch_grants'
        for entry in entries:
            require(isinstance(entry, dict), 'CONFIG_DISCOVERY')
            if fetching:
                required = {'stable_id', 'name', 'origin', 'documentation_reference'}
                require(set(entry) <= required | {'source', 'icon_path', 'icon_permission_reference'}
                        and all(isinstance(entry.get(k), str) and entry[k].strip() for k in required),
                        'CONFIG_DISCOVERY')
            source = entry.get('source') if fetching else entry
            require(isinstance(source, dict) and set(source) <= {
                'id', 'kind', 'enabled', 'acquisition', 'permission', 'permission_reference', 'permission_expires_at'
            }, 'CONFIG_DISCOVERY')
            identifier = source.get('id')
            require(isinstance(identifier, str) and re.fullmatch('[a-z][a-z0-9_]{0,63}', identifier)
                    and identifier not in ids and type(source.get('enabled', False)) is bool
                    and source.get('acquisition') == ('server_fetch' if fetching else 'administrator_import')
                    and source.get('kind') in (('price_ai', 'original_new_api') if fetching else
                                               ('price_ai', 'veridrop', 'original_new_api', 'administrator'))
                    and source.get('permission') in ('missing', 'approved_export', 'administrator_owned')
                    and (source['permission'] != 'administrator_owned' or source['kind'] == 'administrator')
                    and isinstance(source.get('permission_reference'), str), 'CONFIG_DISCOVERY')
            ids.add(identifier)
        try:
            text = json.dumps(entries, ensure_ascii=False, separators=(',', ':'), allow_nan=False)
            require(len(text.encode('utf-8')) <= 32768, 'CONFIG_DISCOVERY')
        except ValueError:
            raise Refused('CONFIG_DISCOVERY') from None
        env[variable] = text
    return env


def _configuration_fields(config):
    keys = {"DATABASE_URL", "dedicated_database", "HTTP_ADDR", "AUTH_ORIGIN",
            "state_directory", "isolated_loopback"}
    require(isinstance(config, dict) and keys <= set(config)
            and set(config) <= keys | {"operations_consultation_enabled", "upstream_pat_keys_file", "operations_knowledge_mode",
                                      "setup_sha256", "setup_expires_at",
                                      "model_test_registrations_file", "model_test_keys_file",
                                      "site_connection_keys_file", "site_connection_grants_file",
                                      "agent_model_allowed_bases", "agent_model_keys_file"} | READ_FEATURES.keys()
            | DISCOVERY_FIELDS.keys(), "CONFIG_KEYS")
    _discovery_environment(config)
    if 'agent_model_allowed_bases' in config or 'agent_model_keys_file' in config:
        bases = config.get('agent_model_allowed_bases')
        require(isinstance(bases, list) and 1 <= len(bases) <= 16
                and all(isinstance(base, str) and 0 < len(base) <= 512 for base in bases)
                and isinstance(config.get('agent_model_keys_file'), str), 'CONFIG_TYPES')
        _upstream_pat_path(config['agent_model_keys_file'])
    require(all(isinstance(config[k], str) for k in keys - {"isolated_loopback"})
            and type(config["isolated_loopback"]) is bool
            and type(config.get("operations_consultation_enabled", False)) is bool
            and all(type(config.get(key, False)) is bool for key in READ_FEATURES), "CONFIG_TYPES")
    if "setup_sha256" in config or "setup_expires_at" in config:
        require(not config["isolated_loopback"] and isinstance(config.get("setup_sha256"), str)
                and re.fullmatch(r"[0-9a-f]{64}", config["setup_sha256"])
                and type(config.get("setup_expires_at")) is int
                and 0 < config["setup_expires_at"] < 2**63, "CONFIG_TYPES")
    _knowledge_mode(config)
    if "upstream_pat_keys_file" in config:
        _upstream_pat_path(config["upstream_pat_keys_file"])
    _model_test_paths(config)
    _site_connection_paths(config)
    return config


def _site_connection_paths(config):
    names = ("site_connection_keys_file", "site_connection_grants_file")
    if "site_connection_grants_file" in config:
        require("site_connection_keys_file" in config, "CONFIG_SITE_CONNECTION")
    paths = {}
    try:
        for name in names:
            if name in config:
                path = _upstream_pat_path(config[name])
                require(str(path) == config[name] and path != Path(path.anchor), "CONFIG_SITE_CONNECTION")
                paths[name] = path
    except Refused:
        raise Refused("CONFIG_SITE_CONNECTION") from None
    require(len(set(paths.values())) == len(paths), "CONFIG_SITE_CONNECTION")
    return paths


def _model_test_paths(config):
    names = ("model_test_registrations_file", "model_test_keys_file")
    present = [name in config for name in names]
    require(all(present) or not any(present), "CONFIG_MODEL_TEST")
    if not any(present):
        return None
    paths = []
    for name in names:
        try:
            path = _upstream_pat_path(config[name])
            require(str(path) == config[name] and str(path.anchor) != str(path), "CONFIG_MODEL_TEST")
        except Refused:
            raise Refused("CONFIG_MODEL_TEST") from None
        paths.append(path)
    require(paths[0] != paths[1], "CONFIG_MODEL_TEST")
    return paths


def _model_test_file(path, root, maximum):
    # 安装器只核对实际打开对象的元数据；正文由对应服务从自己的受保护句柄读取。
    require(sys.platform == "linux", "CONFIG_MODEL_TEST")
    directory = None
    opened = None
    try:
        require(not path.is_relative_to(root.resolve(strict=True)), "CONFIG_MODEL_TEST")
        uid = os.geteuid()
        directory = os.open("/", os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        for index, name in enumerate(path.parts[1:]):
            info = os.fstat(directory)
            require(stat.S_ISDIR(info.st_mode) and info.st_uid in {0, uid}
                    and not info.st_mode & 0o022, "CONFIG_MODEL_TEST")
            last = index == len(path.parts) - 2
            flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
            opened = os.open(name, flags | (0 if last else os.O_DIRECTORY), dir_fd=directory)
            if last:
                info = os.fstat(opened)
                require(stat.S_ISREG(info.st_mode) and info.st_uid == uid
                        and not info.st_mode & 0o077 and info.st_mode & 0o400
                        and 0 < info.st_size <= maximum and info.st_nlink == 1, "CONFIG_MODEL_TEST")
            else:
                os.close(directory)
                directory, opened = opened, None
    except (OSError, ValueError, UnicodeError, RuntimeError, AttributeError):
        raise Refused("CONFIG_MODEL_TEST") from None
    finally:
        if opened is not None:
            os.close(opened)
        if directory is not None:
            os.close(directory)


def _knowledge_mode(config):
    value = config.get("operations_knowledge_mode", "off")
    require(isinstance(value, str) and value in {"off", "read_only"}, "CONFIG_OPS_KNOWLEDGE_MODE")
    return value


def _upstream_pat_path(value):
    require(isinstance(value, str), "CONFIG_UPSTREAM_PAT")
    try:
        length = len(value.encode("utf-8"))
    except UnicodeError:
        raise Refused("CONFIG_UPSTREAM_PAT") from None
    require(0 < length <= 4096
            and not any(ord(char) < 32 or 127 <= ord(char) <= 159 for char in value), "CONFIG_UPSTREAM_PAT")
    path = Path(value)
    require(path.is_absolute() and ".." not in path.parts, "CONFIG_UPSTREAM_PAT")
    return path


def _upstream_pat_file(value, root):
    # 仅检查元数据与可读性，不打开或读取密钥正文。Linux 是唯一安装包目标。
    try:
        path = _upstream_pat_path(value)
        require(sys.platform == "linux", "CONFIG_UPSTREAM_PAT")
        uid = os.geteuid()
        info = path.lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_uid == uid
                and not info.st_mode & 0o077 and info.st_mode & 0o400
                and info.st_size <= 4096 and os.access(path, os.R_OK), "CONFIG_UPSTREAM_PAT")
        for parent in path.parents:
            info = parent.lstat()
            require(stat.S_ISDIR(info.st_mode) and info.st_uid in {0, uid}
                    and not info.st_mode & 0o022, "CONFIG_UPSTREAM_PAT")
        resolved = path.resolve(strict=True)
        require(not resolved.is_relative_to(root.resolve(strict=True)), "CONFIG_UPSTREAM_PAT")
    except (OSError, ValueError, UnicodeError, RuntimeError):
        raise Refused("CONFIG_UPSTREAM_PAT") from None


def configuration(path, root):
    require(path.is_absolute() and not path.is_symlink(), "CONFIG_PATH")
    info = path.stat()
    require(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid()
            and not info.st_mode & 0o077, "CONFIG_PERMISSIONS")
    require(not path.resolve().is_relative_to(root.resolve()), "CONFIG_OUTSIDE_PACKAGE")
    config = _configuration_fields(json.loads(path.read_text(encoding="utf-8")))
    if "upstream_pat_keys_file" in config:
        _upstream_pat_file(config["upstream_pat_keys_file"], root)
    if 'agent_model_keys_file' in config:
        _model_test_file(_upstream_pat_path(config['agent_model_keys_file']), root, 4096)
    model_test_paths = _model_test_paths(config)
    if model_test_paths:
        for path, maximum in zip(model_test_paths, (65536, 4096)):
            _model_test_file(path, root, maximum)
    for name, path in _site_connection_paths(config).items():
        try:
            _model_test_file(path, root, 4096 if name == "site_connection_keys_file" else 65536)
        except Refused:
            raise Refused("CONFIG_SITE_CONNECTION") from None
    connection_fields(config)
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


def environment(config, root, command=None):
    # 不继承开发令牌、夹具标志、PGOPTIONS 或其他未经校验的角色配置。
    env = {key: os.environ[key] for key in ("PATH", "HOME", "LANG", "TERM") if key in os.environ}
    env.update({key: config[key] for key in ("DATABASE_URL", "HTTP_ADDR", "AUTH_ORIGIN")})
    env["ADMIN_WEB_ROOT"] = str(root / "web")
    if config["isolated_loopback"]:
        env["AUTH_INSECURE_LOOPBACK"] = "1"
    knowledge_mode = _knowledge_mode(config)
    if command == "api" and knowledge_mode == "read_only":
        env["API_MANGER_OPS_KNOWLEDGE_MODE"] = "read_only"
    if command == "api" and config.get("operations_consultation_enabled", False) is True:
        env["API_MANGER_OPS_CONSULTATION_ENABLED"] = "true"
    if command == "api" and "upstream_pat_keys_file" in config:
        env["API_MANGER_UPSTREAM_PAT_KEYS_FILE"] = str(_upstream_pat_path(config["upstream_pat_keys_file"]))
    if command == 'api' and 'agent_model_keys_file' in config:
        env['API_MANGER_AGENT_MODEL_KEYS_FILE'] = str(_upstream_pat_path(config['agent_model_keys_file']))
        env['API_MANGER_AGENT_MODEL_ALLOWED_BASES'] = json.dumps(config['agent_model_allowed_bases'])
    site_paths = _site_connection_paths(config)
    if command == "api" and "site_connection_keys_file" in site_paths:
        env["API_MANGER_SITE_CONNECTION_KEYS_FILE"] = str(site_paths["site_connection_keys_file"])
    if command == "install-site-connections":
        require("site_connection_grants_file" in site_paths, "CONFIG_SITE_CONNECTION")
        env["API_MANGER_SITE_CONNECTION_GRANTS_FILE"] = str(site_paths["site_connection_grants_file"])
    if command == "api":
        env.update(_discovery_environment(config))
        if "setup_sha256" in config:
            env["API_MANGER_SETUP_SHA256"] = config["setup_sha256"]
            env["API_MANGER_SETUP_EXPIRES_AT"] = str(config["setup_expires_at"])
        for key, variable in READ_FEATURES.items():
            if config.get(key, False) is True:
                env[variable] = "true"
    model_test_paths = _model_test_paths(config)
    if command == "worker" and model_test_paths:
        env["API_MANGER_MODEL_TEST_REGISTRATIONS_FILE"] = str(model_test_paths[0])
        env["API_MANGER_MODEL_TEST_KEYS_FILE"] = str(model_test_paths[1])
    return env


def sql(config, statement):
    env = connection_environment(config)
    try:
        client = subprocess.run(["psql", "--version"], text=True, capture_output=True, env=client_environment(), timeout=5)
    except (OSError, subprocess.SubprocessError):
        raise Refused("DATABASE_CLIENT_VERSION") from None
    require(client.returncode == 0 and re.match(r"psql \(PostgreSQL\) 18(?:\.|\s)", client.stdout), "DATABASE_CLIENT_VERSION")
    try:
        result = subprocess.run(["psql", "-X", "-w", "-qAt", "-v", "ON_ERROR_STOP=1"],
                                input=statement, text=True, capture_output=True, env=env, timeout=10)
    except (OSError, subprocess.SubprocessError):
        raise Refused("DATABASE_CHECK") from None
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
    parser.add_argument("command", choices=["verify", "version", "check", "migrate", "init-admin", "install-site-connections", "api", "worker"])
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
    # 清单已完整校验；固定旧包不接受显式启用，拒绝必须早于任何数据库或进程调用。
    require(not any(config.get(key, False) is True for key in READ_FEATURES)
            or manifest["format"] == 2, "CONFIG_READ_FEATURES_FORMAT")
    if args.command == "init-admin":
        require(sys.stdin.isatty() and sys.stderr.isatty(), "INIT_LOCAL_TERMINAL")
    schema(config, root, complete=args.command != "migrate")
    if args.command == "check":
        print("PACKAGE_SCHEMA_CONFIG_OK")
        return
    env = environment(config, root, args.command)
    binary = root / "bin" / ("worker" if args.command == "worker" else "api-server")
    command = [str(binary)]
    if args.command in {"migrate", "init-admin", "install-site-connections"}:
        command.append("--" + args.command)
    if args.command == "migrate":
        try:
            result = subprocess.run(command, env=env, timeout=40, capture_output=True)
        except (OSError, subprocess.SubprocessError):
            raise Refused("MIGRATION_FAILED") from None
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
        print(str(error) if str(error) in ERROR_CODES else "PACKAGE_INPUT_OR_RUNTIME_ERROR", file=sys.stderr)
        sys.exit(1)
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError):
        print("PACKAGE_INPUT_OR_RUNTIME_ERROR", file=sys.stderr)
        sys.exit(1)
