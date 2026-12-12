#!/usr/bin/env python3
"""仅私有 CI 的一次安装/恢复路径；合成数据与秘密永不进入归档或证据。"""

import argparse
import hashlib
import http.cookiejar
import json
import os
from pathlib import Path
import secrets
import select
import shutil
import signal
import subprocess
import sys
import tarfile
import time
import urllib.error
import urllib.request
import uuid

from install import ERROR_CODES, Refused, verify

BASE = "d5d988acdbe61204d88a4709f2a8a85f7a5de63c"
WORK = Path(__file__).resolve().parent.parent / ".tmp/install-package"
PRIVATE = WORK / "private"
ARTIFACTS = WORK / "artifacts"
STATE = PRIVATE / "state.json"
DATABASES = ("package_old", "package_upgrade", "package_restore", "package_empty", "package_fresh")
FRESH_PORT = 18085


def demand(condition, message):
    if not condition:
        raise RuntimeError(message)


def run(args, *, env=None, data=None, timeout=45, success=True):
    result = subprocess.run(args, env=env, input=data, capture_output=True, timeout=timeout)
    demand((result.returncode == 0) == success, "子命令结果与预期不符；输出已抑制：" + Path(args[0]).name)
    return result.stdout


def run_install(args, *, data=None, timeout=45, expected_error=None):
    command = args[2] if len(args) > 2 else "unknown"
    if command not in {"verify", "version", "check", "migrate", "init-admin", "api", "worker"}:
        raise RuntimeError("INSTALL_SUBCOMMAND_FAILED:unknown:INSTALL_UNKNOWN_ERROR")
    if expected_error is not None and expected_error not in ERROR_CODES:
        raise RuntimeError(f"INSTALL_SUBCOMMAND_FAILED:{command}:INSTALL_UNKNOWN_ERROR")
    try:
        result = subprocess.run(args, input=data, capture_output=True, timeout=timeout)
    except subprocess.TimeoutExpired:
        raise RuntimeError(f"INSTALL_SUBCOMMAND_FAILED:{command}:INSTALL_TIMEOUT") from None
    except OSError:
        raise RuntimeError(f"INSTALL_SUBCOMMAND_FAILED:{command}:INSTALL_UNKNOWN_ERROR") from None
    if result.returncode == 0:
        if expected_error is None:
            return result.stdout
        code = "INSTALL_UNEXPECTED_SUCCESS"
    elif result.returncode < 0:
        code = "INSTALL_EXIT_SIGNAL"
    else:
        # 整条 stderr 必须仅为白名单码及一个 LF；不 strip，不匹配子串或多行。
        codes = {(value + "\n").encode("ascii"): value for value in ERROR_CODES}
        code = codes.get(result.stderr, "INSTALL_UNKNOWN_ERROR") if not result.stdout else "INSTALL_UNKNOWN_ERROR"
        if code == expected_error:
            return b""
    raise RuntimeError(f"INSTALL_SUBCOMMAND_FAILED:{command}:{code}")


def planner_probe_input():
    """固定合成白名单资料；不读取环境、配置、数据库或记录文件。"""
    source = {name: [] for name in (
        "channels", "group_rates", "tokens", "model_prices", "tags", "channel_tags",
        "token_tags", "targets", "rules", "destinations", "sub2_bindings", "gateway_bindings")}
    source.update(instance="package_probe", code_revision="d48bb323d70a0d3a25480d10c682bbeb9b6aeb06")
    source["channels"] = [{"id": 1, "parent_channel_id": None, "account_label": None,
                           "name": "probe", "official_url": "https://probe.invalid", "balance_scale": None}]
    return {"version": 1, "sanitized": True, "sources": [source],
            "review": {name: [] for name in ("tag_mappings", "prices", "rule_tags", "target_mappings", "candidates")}}


def planner_self_check(root, candidate_sha):
    """供已获准的同 SHA 演练显式调用；独立于恢复阶段，不接受配置接口。"""
    try:
        root = Path(root)
        manifest = verify(root)
        root = root.resolve()
        demand(manifest["format"] == 2 and manifest["application_sha"] == candidate_sha
               and manifest["recipe_sha"] == candidate_sha, "PLANNER_PACKAGE_IDENTITY")
    except (Refused, OSError, ValueError, KeyError, TypeError):
        raise RuntimeError("PLANNER_PACKAGE_INVALID") from None
    binary = root / "bin/api-manger-migration-plan"
    # 绝对命令路径；不继承 PATH、HOME、代理、数据库和凭据变量。
    env = {"LANG": "C", "LC_ALL": "C"}
    if os.name == "nt" and "SYSTEMROOT" in os.environ:
        env["SYSTEMROOT"] = os.environ["SYSTEMROOT"]
    deadline = time.monotonic() + 10

    def invoke(payload):
        remaining = deadline - time.monotonic()
        demand(remaining > 0, "PLANNER_TIMEOUT")
        try:
            return subprocess.run([str(binary), "dry-run"], input=json.dumps(payload).encode(),
                                  capture_output=True, env=env, cwd=root, timeout=remaining)
        except subprocess.TimeoutExpired:
            raise RuntimeError("PLANNER_TIMEOUT") from None
        except (OSError, subprocess.SubprocessError):
            raise RuntimeError("PLANNER_PROCESS_FAILED") from None

    payload = planner_probe_input()
    first = invoke(payload)
    demand(first.returncode == 0 and not first.stderr, "PLANNER_RESULT_INVALID")
    try:
        plan = json.loads(first.stdout)
        expected_item = {"kind": "channel", "old_keys": ["package_probe/Channels/1"],
                         "proposed_key": "account_package_probe_1", "status": "confirmable", "reasons": [],
                         "evidence": {"site_key": "site_" + hashlib.sha256(b"https://probe.invalid").hexdigest(),
                                      "official_url": "https://probe.invalid", "name": "probe",
                                      "account_label": "null", "parent_channel_id": "null"}}
        expected_items = [expected_item]
        for kind, key, status, reasons in (
            ("administration", "administration", "review",
             ["administrator_mapping_unknown", "instance_mapping_requires_confirmation"]),
            ("captcha", "excluded/captcha", "skipped", ["old_captcha_state_not_migratable"]),
            ("credentials", "excluded/credentials", "skipped", ["credentials_permission_unknown_reconnect_required"]),
            ("statistics", "excluded/statistics", "skipped", ["old_tests_errors_balances_not_current_quality_or_statistics"])):
            expected_items.append({"kind": kind, "old_keys": ["package_probe/" + key],
                                   "proposed_key": None, "status": status, "reasons": reasons, "evidence": {}})
        expected_items.sort(key=lambda item: item["kind"])
        demand(plan["version"] == 1 and plan["mode"] == "dry_run_only"
               and plan["source_code_revision"] == payload["sources"][0]["code_revision"]
               and plan["summary"] == {"confirmable": 1, "review": 1, "skipped": 3}
               and plan["items"] == expected_items
               and plan["plan_id"] == "migration_v1_" + hashlib.sha256(
                   json.dumps({**payload, "review": {**payload["review"], "group_tags": [], "rules": []}},
                              sort_keys=True, separators=(",", ":")).encode()).hexdigest(),
               "PLANNER_RESULT_INVALID")
    except (ValueError, KeyError, TypeError):
        raise RuntimeError("PLANNER_RESULT_INVALID") from None
    repeat = invoke(payload)
    demand(repeat.returncode == 0 and not repeat.stderr and repeat.stdout == first.stdout,
           "PLANNER_NONDETERMINISTIC")
    payload["sanitized"] = False
    rejected = invoke(payload)
    demand(rejected.returncode == 2 and rejected.stdout == b"" and rejected.stderr == b"MIG_CONTRACT\n",
           "PLANNER_REJECTION_INVALID")
    # 只返回固定阶段、摘要与拒绝证明；不保存记录、计划正文或环境。
    return {"command": "bin/api-manger-migration-plan dry-run", "stage": "candidate_package",
            "status": "passed", "summary": {"confirmable": 1, "review": 1, "skipped": 3},
            "deterministic": True, "rejection": "MIG_CONTRACT"}


def db(command, database="postgres", data=None):
    return run(["docker", "exec", "-i", os.environ["PG_CONTAINER"], command,
                "-U", "postgres", "-d", database, *({"psql": ["-X", "-qAt", "-v", "ON_ERROR_STOP=1"],
                 "pg_dump": ["-Fc", "--no-owner", "--no-acl"],
                 "pg_restore": ["--exit-on-error", "--no-owner", "--no-acl", "--role=package_owner"]}[command])], data=data)


def sql(statement, database="postgres"):
    return db("psql", database, statement.encode()).decode().strip()


def save(state):
    STATE.write_text(json.dumps(state), encoding="utf-8")
    STATE.chmod(0o600)


def emit(name, details):
    report = ARTIFACTS / "installation-evidence.json"
    evidence = json.loads(report.read_text()) if report.exists() else {}
    evidence[name] = details
    report.write_text(json.dumps(evidence, indent=2, sort_keys=True) + "\n")
    print(name + ": PASS")


def extract(sha, location):
    archives = list(ARTIFACTS.glob(f"api-manger-*-{sha}-linux-x86_64.tar.gz"))
    demand(len(archives) == 1, "缺少确切 SHA 的唯一归档")
    archive = archives[0]
    expected = Path(str(archive) + ".sha256").read_text().split()[0]
    actual = hashlib.sha256(archive.read_bytes()).hexdigest()
    demand(expected == actual, "归档校验失败")
    with tarfile.open(archive) as tar:
        for item in tar.getmembers():
            path = Path(item.name)
            demand(item.isfile() and not path.is_absolute() and ".." not in path.parts, "拒绝归档链接和越界路径")
        tar.extractall(location, filter="data")
    roots = list(location.iterdir())
    demand(len(roots) == 1, "归档根目录不唯一")
    run_install([sys.executable, str(roots[0] / "install.py"), "verify"])
    return str(roots[0])


def config(state, database, port):
    folder = PRIVATE / database
    folder.mkdir(mode=0o700, exist_ok=True)
    file = PRIVATE / (database + ".json")
    file.write_text(json.dumps({
        "DATABASE_URL": f"postgres://package_owner:{state['db_secret']}@127.0.0.1:5432/{database}",
        "dedicated_database": database, "HTTP_ADDR": f"127.0.0.1:{port}",
        "AUTH_ORIGIN": f"http://127.0.0.1:{port}", "state_directory": str(folder),
        "isolated_loopback": True,
        # 仅候选独立空库启用正式只读面；其他库维持原配置字节与旧包合同。
        **({"finance_read_enabled": True, "traffic_history_enabled": True}
           if database == "package_fresh" else {}),
    }))
    file.chmod(0o600)
    return str(file)


def installed(root, command, configuration):
    return [sys.executable, str(Path(root) / "install.py"), command, "--config", configuration]


def initialization_failure(mode, stage, status, *, timed_out=False, secret_echoed=False,
                           expected_output_seen=False):
    """只返回固定分类；绝不包含终端缓冲、账户名、配置或认证资料。"""
    if mode not in {"first", "repeat"}:
        mode = "unknown"
    if stage not in {"login_prompt", "password_prompt", "confirmation_prompt", "credentials_sent", "child_exited"}:
        stage = "unknown"
    if timed_out:
        exit_class = "timeout"
    elif status is None:
        exit_class = "missing_exit"
    elif status < 0:
        exit_class = "signaled"
    elif mode == "first" and status == 0:
        exit_class = "success"
    elif mode == "repeat" and status != 0:
        exit_class = "expected_rejection"
    elif mode == "repeat":
        exit_class = "unexpected_success"
    else:
        exit_class = "unexpected_failure"

    if secret_echoed:
        reason = "secret_echoed"
    elif status is not None and stage != "credentials_sent":
        reason = "prompt_incomplete"
    elif mode == "first" and exit_class == "success" and not expected_output_seen:
        reason = "success_message_missing"
    elif mode == "repeat" and exit_class == "expected_rejection" and not expected_output_seen:
        reason = "rejection_message_missing"
    elif mode == "first" and exit_class != "success":
        reason = "first_init_not_successful"
    elif mode == "repeat" and exit_class != "expected_rejection":
        reason = "repeat_init_not_rejected"
    else:
        return None
    return f"INIT_FAILED:{mode}:{stage}:{exit_class}:{reason}"


def drain_pty(fd, transcript):
    """在 child exit 后取尽 PTY 中已缓冲的尾部输出；调用者只用它做内存判定。"""
    chunks = []
    while select.select([fd], [], [], 0)[0]:
        try:
            chunk = os.read(fd, 4096)
        except OSError:
            break
        if not chunk:
            break
        chunks.append(chunk)
    return transcript + b"".join(chunks)


class InitializationFailure(RuntimeError):
    """只由初始化状态生成专用诊断；不接收异常文本或终端正文。"""

    def __init__(self, mode, stage, status, **outcome):
        code = initialization_failure(mode, stage, status, **outcome)
        self.fields = tuple(code.split(":")) if code else ()
        super().__init__("INIT_DIAGNOSTIC_INVALID")

    def __str__(self):
        return initialization_error_code(self) or "INIT_DIAGNOSTIC_INVALID"


def initialization_error_code(error):
    """按专用类型与完整字段白名单识别，不相信 RuntimeError 的字符串前缀。"""
    if type(error) is not InitializationFailure:
        return None
    allowed = (
        {"INIT_FAILED"}, {"first", "repeat"},
        {"login_prompt", "password_prompt", "confirmation_prompt", "credentials_sent"},
        {"timeout", "missing_exit", "signaled", "success", "expected_rejection",
         "unexpected_success", "unexpected_failure"},
        {"secret_echoed", "prompt_incomplete", "success_message_missing", "rejection_message_missing",
         "first_init_not_successful", "repeat_init_not_rejected"},
    )
    fields = getattr(error, "fields", None)
    if type(fields) is not tuple or len(fields) != len(allowed):
        return None
    if not all(type(value) is str and value in choices for value, choices in zip(fields, allowed)):
        return None
    return ":".join(fields)


def initialize(root, configuration, secret, success, login="package_admin"):
    # PTY 是 CI 内核提供的真实终端。正式程序原有本机、回环、禁止管道边界不变。
    import pty
    import select
    import termios

    pid, fd = pty.fork()
    if pid == 0:
        os.execv(sys.executable, installed(root, "init-admin", configuration))
    transcript = b""
    stage = 0
    status = None
    deadline = time.monotonic() + 15
    mode = "first" if success else "repeat"
    stages = ("login_prompt", "password_prompt", "confirmation_prompt", "credentials_sent")
    timed_out = False
    try:
        while time.monotonic() < deadline:
            if select.select([fd], [], [], 0.1)[0]:
                try:
                    chunk = os.read(fd, 4096)
                    if chunk:
                        transcript += chunk
                except OSError:
                    pass
            if stage == 0 and "管理员登录名".encode() in transcript:
                try:
                    os.write(fd, (login + "\n").encode("ascii"))
                    stage = 1
                except OSError:
                    pass
            elif stage == 1 and "管理员密码".encode() in transcript:
                try:
                    if not termios.tcgetattr(fd)[3] & termios.ECHO:
                        os.write(fd, secret.encode() + b"\n")
                        stage = 2
                except OSError:
                    pass
            elif stage == 2 and "再次输入密码".encode() in transcript:
                try:
                    if not termios.tcgetattr(fd)[3] & termios.ECHO:
                        os.write(fd, secret.encode() + b"\n")
                        stage = 3
                except OSError:
                    pass
            waited, code = os.waitpid(pid, os.WNOHANG)
            if waited:
                status = os.waitstatus_to_exitcode(code)
                break
        else:
            timed_out = True
        if status is not None:
            # 子进程退出后 drain 一次，确保紧邻退出写入的成功/拒绝提示不会漏判。
            transcript = drain_pty(fd, transcript)
        terminal_stage = stages[stage] if stage < len(stages) else "unknown"
        expected = "首个管理员初始化完成" if success else "禁止再次创建首个管理员"
        failure = initialization_failure(
            mode, terminal_stage, status, timed_out=timed_out,
            secret_echoed=secret.encode() in transcript, expected_output_seen=expected.encode() in transcript)
        if failure:
            raise InitializationFailure(
                mode, terminal_stage, status, timed_out=timed_out,
                secret_echoed=secret.encode() in transcript, expected_output_seen=expected.encode() in transcript)
    finally:
        if status is None:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
        os.close(fd)


class Server:
    def __init__(self, root, configuration, port):
        self.root, self.configuration = root, configuration
        self.origin = f"http://127.0.0.1:{port}"
        self.client = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
        self.processes = []

    def __enter__(self):
        try:
            for role in ("api", "worker"):
                self.processes.append(subprocess.Popen(installed(self.root, role, self.configuration),
                                                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
            for _ in range(35):
                try:
                    if self.request("GET", "/api/v1/health/ready", expected=None)[0] == 200:
                        return self
                except (OSError, urllib.error.URLError):
                    pass
                time.sleep(0.1)
            raise RuntimeError("包内服务未就绪")
        except Exception:
            self.__exit__(None, None, None)
            raise

    def __exit__(self, *unused):
        for process in self.processes:
            if process.poll() is None:
                process.terminate()
        results = []
        for process in self.processes:
            try:
                results.append(process.wait(timeout=7))
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=2)
                results.append(-1)
        if unused[0] is None:
            demand(all(result == 0 for result in results), "服务未正常停止")

    def request(self, method, path, body=None, expected=200, origin=None):
        headers = {"Origin": origin or self.origin, "Sec-Fetch-Site": "same-origin"}
        if body is not None:
            headers["Content-Type"] = "application/json"
        request = urllib.request.Request(self.origin + path, headers=headers, method=method,
                                         data=None if body is None else json.dumps(body).encode())
        try:
            response = self.client.open(request, timeout=3)
        except urllib.error.HTTPError as error:
            response = error
        with response:
            status, data = response.status, response.read()
            if expected is not None:
                demand(status == expected, f"请求 {method} {path} 状态 {status}，预期 {expected}")
            if response.headers.get("Content-Type", "").startswith("application/json"):
                data = json.loads(data)
            return status, data

    def login(self, secret, login="package_admin"):
        self.request("POST", "/api/v1/auth/login", {"login": login, "password": secret})
        self.request("GET", "/api/v1/auth/session")


def snapshot(database, *, cross_version=False):
    # 仅对白名单业务字段、授权和固定审计摘要求摘要；不输出用户散列或会话正文。
    values = {}
    queries = {
        "catalog": "SELECT id,name,entry_url,version,collected,review_required,authorization_state FROM catalog_sites ORDER BY id",
        "catalog_groups": "SELECT id,site_id,upstream_key,name,description,listed,category_key,version FROM catalog_groups ORDER BY id",
        "catalog_lines": "SELECT id,group_id,model_key,model_name,listed,version FROM catalog_lines ORDER BY id",
        "catalog_group_tags": "SELECT group_id,tag_key FROM catalog_group_tags ORDER BY group_id,tag_key",
        # 分类与标签仅比较旧包共同字段；候选新增字段不混入跨版本摘要。
        "catalog_categories": "SELECT key,name,active FROM catalog_categories ORDER BY key",
        "catalog_tags": "SELECT key,name,category_key,active,description,match_prompt,exclude_prompt FROM catalog_tags ORDER BY key",
        "users": "SELECT id,login,role,enabled,session_version FROM access_users ORDER BY id",
        # 同 schema 恢复保留全列；仅跨版本比对使用基线已存在的公共字段。
        "instances": ("SELECT id,display_name,enabled FROM access_instances ORDER BY id"
                      if cross_version else "SELECT * FROM access_instances ORDER BY id"),
        "targets": "SELECT * FROM access_instance_targets ORDER BY stable_key",
        "grants": "SELECT * FROM access_grants ORDER BY actor_id,instance_id,permission",
        "rules": "SELECT * FROM intake_rule_versions ORDER BY rule_id,version",
        "scopes": "SELECT * FROM intake_rule_scopes ORDER BY rule_id,rule_version",
        "auth_audit": "SELECT event,scope,schema_version,count(*) FROM access_audit GROUP BY 1,2,3 ORDER BY 1,2,3",
        "business_audit": "SELECT operation,instance_id,schema_version,resource_ref,resource_version,result_code,count(*) FROM access_business_audit GROUP BY 1,2,3,4,5,6 ORDER BY 1,2,3,4,5,6",
    }
    for key, query in queries.items():
        values[key] = hashlib.sha256(sql(f"SELECT coalesce(json_agg(t),'[]'::json) FROM ({query}) t;", database).encode()).hexdigest()
    return values


SETUP_MIGRATION = {
    "name": "202612070112_installation_setup.sql",
    "version": 202612070112,
    "sha384": "c222705b1078c8d997ac005bb4fa4dcc01d7ebcb97d1fc4e8db1546eb57896d21dacea121d29ea81bb66abf4174ab684",
}


def seeded_identities(database):
    """记录合成旧行的完整身份集合，不按候选中的现有行反推期望集合。"""
    try:
        users = json.loads(sql("SELECT coalesce(json_agg(t),'[]'::json) FROM "
                               "(SELECT id,login FROM access_users ORDER BY id) t;", database))
        instances = json.loads(sql("SELECT coalesce(json_agg(id ORDER BY id),'[]'::json) "
                                   "FROM access_instances;", database))
        demand(len(users) == 2 and {row['login'] for row in users} == {'package_admin', 'package_reader'},
               "UPGRADE_SEED_IDENTITY")
        user_ids = [row['id'] for row in users]
        for ids in (user_ids, instances):
            demand(len(ids) == 2 and all(type(value) is int and value > 0 for value in ids)
                   and ids == sorted(set(ids)), "UPGRADE_SEED_IDENTITY")
        return {"users": user_ids, "instances": instances}
    except Exception:
        raise RuntimeError("UPGRADE_SEED_IDENTITY") from None


def verify_setup_versions(database, root, identities):
    """候选契约和数据库账本必须共同确认迁移，再检查每一条旧行的新版本。"""
    try:
        metadata = json.loads((Path(root) / "MIGRATIONS.json").read_text(encoding="utf-8"))
        entries = [row for row in metadata['migrations']
                   if row.get('version') == SETUP_MIGRATION['version'] or row.get('name') == SETUP_MIGRATION['name']]
        demand(len(entries) == 1 and all(entries[0].get(key) == value for key, value in SETUP_MIGRATION.items()),
               "UPGRADE_SETUP_CONTRACT")
        applied = json.loads(sql("SELECT coalesce(json_agg(t),'[]'::json) FROM "
                                 "(SELECT version,success,encode(checksum,'hex') AS checksum "
                                 "FROM _sqlx_migrations WHERE version=202612070112) t;", database))
        demand(applied == [{"version": SETUP_MIGRATION['version'], "success": True,
                            "checksum": SETUP_MIGRATION['sha384']}], "UPGRADE_SETUP_CONTRACT")
    except Exception:
        raise RuntimeError("UPGRADE_SETUP_CONTRACT") from None
    try:
        for key, table, column in (("instances", "access_instances", "version"),
                                   ("users", "access_users", "management_version")):
            ids = identities[key]
            demand(len(ids) == 2 and all(type(value) is int and value > 0 for value in ids)
                   and ids == sorted(set(ids)), "UPGRADE_SETUP_VERSION_ROWS")
            # 不用 WHERE 过滤，以免额外行、缺行、重复行或空集合被漏过。
            rows = json.loads(sql(f"SELECT coalesce(json_agg(t),'[]'::json) FROM "
                                  f"(SELECT id,{column} AS initial_version FROM {table} ORDER BY id) t;", database))
            demand(len(rows) == len(ids) and all(
                set(row) == {'id', 'initial_version'} and type(row['id']) is int and row['id'] == identity
                and type(row['initial_version']) is int and row['initial_version'] == 1
                for row, identity in zip(rows, ids)), "UPGRADE_SETUP_VERSION_ROWS")
    except Exception:
        # 包括账本已登记但列缺失；绝不把 SQL 错误/空结果当成旧 schema 合法。
        raise RuntimeError("UPGRADE_SETUP_VERSION_ROWS") from None


CATALOG_SITES = (
    {"name": "安装恢复合成站", "entry_url": "https://package.invalid"},
    {"name": "安装恢复合成对照站", "entry_url": "https://package-control.invalid"},
)
CATALOG_TAG = {"key": "package_tag", "name": "安装合成标签", "category_key": "codex",
               "active": True, "description": "", "match_prompt": "", "exclude_prompt": ""}


def catalog_fixture(site_ids):
    """期望来自固定写入规格及创建身份，不从恢复响应反推。"""
    demand(len(site_ids) == 2 and len(set(site_ids)) == 2, "CATALOG_SEED_FAILED")
    for identity in site_ids:
        demand(type(identity) is str and str(uuid.UUID(identity)) == identity, "CATALOG_SEED_FAILED")
    # 两版 create_site 都显式 INSERT collected=true，不使用 DDL 的 false 默认值。
    sites = [dict(spec, id=identity, version=1, group_count=count, collection_state="collected",
                  authorization_state="unconfigured", review_required=False)
             for spec, identity, count in zip(CATALOG_SITES, site_ids, (2, 1))]
    groups, lines = [], []
    for index, (site_index, listed, line_listed) in enumerate(((0, True, True), (0, False, True), (1, True, False))):
        site = sites[site_index]
        confirmed = index == 0
        group = {"id": f"package_group_{index}", "site_id": site["id"], "upstream_key": f"package_upstream_{index}",
                 "name": f"安装合成分组{index}", "description": f"隔离恢复分组{index}", "listed": listed,
                 "category_key": "codex" if confirmed else None, "version": 2 if confirmed else 1,
                 "confirmed_tag_keys": ["package_tag"] if confirmed else []}
        groups.append(group)
        lines.append({"id": f"package_line_{index}", "model_key": f"package_model_{index}",
                      "model_name": f"安装合成模型{index}", "listed": line_listed, "version": 1,
                      "site_id": site["id"], "site_name": site["name"], "group_id": group["id"],
                      "group_name": group["name"], "group_listed": group["listed"],
                      "collection_state": "collected", "authorization_state": "unconfigured",
                      "category_key": group["category_key"], "confirmed_tag_keys": group["confirmed_tag_keys"]})
    return {"sites": sites, "groups": groups, "lines": lines, "tags": [dict(CATALOG_TAG)]}


def seed_catalog(server):
    """仅演练 SQL 创建分组和模型；正式包没有这些测试写入路由。"""
    try:
        identities = [server.request("POST", "/api/v1/catalog/sites", dict(spec), expected=201)[1]["id"]
                      for spec in CATALOG_SITES]
        fixture = catalog_fixture(identities)
        server.request("POST", "/api/v1/catalog/tags",
                       {key: CATALOG_TAG[key] for key in ("key", "name", "category_key")}, expected=201)
        groups = [{key: group[key] for key in ("id", "site_id", "upstream_key", "name", "description", "listed")}
                  for group in fixture["groups"]]
        lines = [{key: line[key] for key in ("id", "group_id", "model_key", "model_name", "listed")}
                 for line in fixture["lines"]]
        # 固定合成规格中的唯一外部值已通过规范 UUID 验证。
        sql("BEGIN; INSERT INTO catalog_groups(id,site_id,upstream_key,name,description,listed) "
            "SELECT id,site_id,upstream_key,name,description,listed FROM jsonb_to_recordset($fixture$" +
            json.dumps(groups) + "$fixture$::jsonb) AS g(id text,site_id text,upstream_key text,name text,description text,listed boolean); "
            "INSERT INTO catalog_lines(id,group_id,model_key,model_name,listed) "
            "SELECT id,group_id,model_key,model_name,listed FROM jsonb_to_recordset($fixture$" +
            json.dumps(lines) + "$fixture$::jsonb) AS l(id text,group_id text,model_key text,model_name text,listed boolean); COMMIT;",
            "package_old")
        # 通过真实 Cookie 分类操作确认标签，其余分组必须保持无确认标签。
        server.request("PUT", "/api/v1/catalog/groups/package_group_0/classification",
                       {"category_key": "codex", "tag_keys": ["package_tag"], "expected_version": 1})
        return fixture
    except Exception:
        raise RuntimeError("CATALOG_SEED_FAILED") from None


def catalog_rows(actual, expected, code, *, key="id"):
    """检查完整身份集合与共同字段，拒绝缺项、重复项和类型变化。"""
    try:
        fields = tuple(expected[0]) if expected else ()
        projected = [{field: row[field] for field in fields} for row in actual]
        demand(len(projected) == len(expected), code)
        demand(json.dumps(sorted(projected, key=lambda row: row[key]), sort_keys=True) ==
               json.dumps(sorted(expected, key=lambda row: row[key]), sort_keys=True), code)
    except Exception:
        raise RuntimeError(code) from None


def catalog_get(server, path):
    try:
        return server.request("GET", path)[1]
    except Exception:
        # 通用请求异常可能包含 URL 或身份；禁止转发到证据。
        raise RuntimeError("CATALOG_READ_FAILED") from None


def verify_catalog(server, fixture):
    sites = catalog_get(server, "/api/v1/catalog/sites")
    try:
        demand(type(sites["total"]) is int and sites["total"] == len(fixture["sites"]), "CATALOG_SITES_MISMATCH")
        catalog_rows(sites["items"], fixture["sites"], "CATALOG_SITES_MISMATCH")
    except Exception:
        raise RuntimeError("CATALOG_SITES_MISMATCH") from None
    for site in fixture["sites"]:
        detail = catalog_get(server, "/api/v1/catalog/sites/" + site["id"])
        try:
            catalog_rows([detail["site"]], [site], "CATALOG_SITE_MISMATCH")
        except Exception:
            raise RuntimeError("CATALOG_SITE_MISMATCH") from None
        expected_groups = [{key: value for key, value in group.items() if key not in {"site_id", "upstream_key"}}
                           for group in fixture["groups"] if group["site_id"] == site["id"]]
        try:
            catalog_rows(detail["groups"], expected_groups, "CATALOG_GROUPS_MISMATCH")
        except Exception:
            raise RuntimeError("CATALOG_GROUPS_MISMATCH") from None
        for group in detail["groups"]:
            # 两版 Line DTO 均无 version；SQL 摘要另行覆盖持久版本。
            expected_lines = [{key: value for key, value in line.items() if key != "version"}
                              for line in fixture["lines"] if line["group_id"] == group["id"]]
            try:
                catalog_rows(group["lines"], expected_lines, "CATALOG_LINES_MISMATCH")
            except Exception:
                raise RuntimeError("CATALOG_LINES_MISMATCH") from None
    tags = catalog_get(server, "/api/v1/catalog/tags")
    try:
        catalog_rows(tags["items"], fixture["tags"], "CATALOG_TAGS_MISMATCH", key="key")
    except Exception:
        raise RuntimeError("CATALOG_TAGS_MISMATCH") from None


def verify_business(server, state):
    server.request("GET", "/api/v1/catalog/sites", expected=401)
    server.login(state["admin_secret"])
    verify_catalog(server, state["catalog_fixture"])
    _, rules = server.request("GET", "/api/v1/intake/rules")
    demand(len(rules["items"]) == 2, "管理员规则不完整")
    server.request("POST", "/api/v1/auth/logout", {}, expected=204)
    server.login(state["admin_secret"], "package_reader")
    _, rules = server.request("GET", "/api/v1/intake/rules")
    demand(len(rules["items"]) == 1 and rules["items"][0]["id"] == state["allowed_rule"], "读取作用域不一致")
    server.request("GET", "/api/v1/intake/rules/" + state["denied_rule"], expected=403)
    server.request("POST", "/api/v1/catalog/sites", {"name": "forbidden", "entry_url": "https://forbidden.invalid"}, expected=403)
    server.request("POST", "/api/v1/auth/logout", {}, expected=204)


def setup():
    PRIVATE.mkdir(parents=True, mode=0o700, exist_ok=False)
    ARTIFACTS.mkdir(parents=True, exist_ok=True)
    state = {"db_secret": secrets.token_hex(32), "admin_secret": secrets.token_hex(24),
             "fresh_admin_secret": secrets.token_hex(24)}
    # CI 独占容器；口令只经 stdin 传递给 psql，不出现在参数、日志和归档。
    sql(f"CREATE ROLE package_owner LOGIN PASSWORD '{state['db_secret']}';")
    for name in DATABASES:
        sql(f"CREATE DATABASE {name} OWNER package_owner;")
    tools = PRIVATE / "tools"
    tools.mkdir()
    wrapper = tools / "psql"
    container = os.environ["PG_CONTAINER"]
    import re
    demand(re.fullmatch(r"[0-9a-f]{64}", container), "BRIDGE_REJECTED")
    wrapper.write_text(Path(__file__).with_name("ci_bridge.py").read_text().replace("__CI_CONTAINER__", container))
    wrapper.chmod(0o755)
    with open(os.environ["GITHUB_PATH"], "a") as file:
        file.write(str(tools) + "\n")
    state["old_root"] = extract(BASE, PRIVATE / "old")
    state["new_root"] = extract(os.environ["CANDIDATE_SHA"], PRIVATE / "new")
    state["restore_root"] = extract(BASE, PRIVATE / "rollback")
    for name, port in zip(DATABASES, (18081, 18082, 18083, 18084, FRESH_PORT)):
        state[name] = config(state, name, port)
    save(state)
    emit("identity", {"baseline_sha": BASE, "candidate_sha": os.environ["CANDIDATE_SHA"],
                      "recipe_sha": os.environ["CANDIDATE_SHA"], "platform": "ubuntu-24.04/x86_64", "postgres": "18"})


def baseline(state):
    root, cfg = state["old_root"], state["package_old"]
    run_install(installed(root, "migrate", cfg))
    run_install(installed(root, "migrate", cfg))
    initialize(root, cfg, state["admin_secret"], True)
    initialize(root, cfg, state["admin_secret"], False)
    with Server(root, cfg, 18081) as server:
        server.login(state["admin_secret"])
        state["catalog_fixture"] = seed_catalog(server)
        sql("""INSERT INTO access_users(login,password_hash,role)
          SELECT 'package_reader',password_hash,'reader' FROM access_users WHERE login='package_admin';
          INSERT INTO access_instances(display_name) VALUES ('合成同名实例'),('合成同名实例');
          INSERT INTO access_instance_targets(stable_key,instance_id) SELECT 'package_'||id,id FROM access_instances;
          INSERT INTO access_grants(actor_id,instance_id,permission)
          SELECT u.id,i.id,p FROM access_users u CROSS JOIN access_instances i
          CROSS JOIN unnest(ARRAY['read','configure']) p WHERE u.login='package_admin';
          INSERT INTO access_grants(actor_id,instance_id,permission)
          SELECT u.id,min(i.id),'read' FROM access_users u CROSS JOIN access_instances i
          WHERE u.login='package_reader' GROUP BY u.id;""", "package_old")
        for index in (1, 2):
            rule = {"name": "停用合成规则", "tag_keys": ["package_tag"], "match_mode": "any", "max_multiplier": "1",
                    "plan": {"key": "package_ci", "version": 1, "executor": "deterministic_simulation", "rounds": 1, "checks": ["availability"]},
                    "target": {"instance_id": f"package_{index}", "group_id": "no_downstream"}}
            _, result = server.request("POST", "/api/v1/intake/rules", rule, expected=201)
            state["allowed_rule" if index == 1 else "denied_rule"] = result["id"]
        server.request("POST", "/api/v1/auth/logout", {}, expected=204)
        verify_business(server, state)
    state["backup_snapshot"] = snapshot("package_old")
    state["backup_public_snapshot"] = snapshot("package_old", cross_version=True)
    state["seeded_identities"] = seeded_identities("package_old")
    backup = PRIVATE / "old.dump"
    backup.write_bytes(db("pg_dump", "package_old"))
    backup.chmod(0o600)
    save(state)
    emit("baseline", {"empty_migration": True, "repeat_migration": True, "interactive_init": True,
                      "repeat_init_rejected": True, "real_login": 200, "catalog_read": 200, "catalog_relationships_confirmed": True,
                      "scope_denial": 403, "clean_stop": True, "backup": "pg_dump -Fc; private ephemeral only"})


def upgrade(state):
    db("pg_restore", "package_upgrade", (PRIVATE / "old.dump").read_bytes())
    demand(snapshot("package_upgrade") == state["backup_snapshot"], "升级前恢复摘要不一致")
    root, cfg = state["new_root"], state["package_upgrade"]
    run_install(installed(root, "migrate", cfg))
    run_install(installed(root, "migrate", cfg))
    demand(snapshot("package_upgrade", cross_version=True) == state["backup_public_snapshot"],
           "升级改变业务/权限/审计事实")
    verify_setup_versions("package_upgrade", root, state["seeded_identities"])
    with Server(root, cfg, 18082) as server:
        verify_business(server, state)
        _, html = server.request("GET", "/")
        demand(b'id="app"' in html and b"/assets/" in html, "安装包缺少静态入口")
        for path in ("/.env", "/Cargo.toml", "/src/main.rs", "/api/v1/not-found"):
            server.request("GET", path, expected=404)
        server.request("POST", "/api/v1/catalog/snapshots", {}, expected=404)
        server.request("POST", "/api/v1/auth/login", {"login": "package_admin", "password": state["admin_secret"]},
                       expected=403, origin="https://wrong.invalid")
    emit("upgrade", {"restore_to_new_database": True, "migration_repeat": True, "data_scope_rules_audit_equal": True,
                     "real_login": 200, "catalog_read": 200, "catalog_relationships_confirmed": True, "wrong_origin": 403, "source_routes": 404, "clean_stop": True})


def fresh(state):
    """独立候选空库路径；固定失败步骤，不转发异常值、URL 或响应正文。"""
    phase = "IDENTITY"
    try:
        root, cfg = state["new_root"], state["package_fresh"]
        identity = json.loads(run_install(installed(root, "version", cfg)))
        candidate = os.environ["CANDIDATE_SHA"]
        import re
        demand(re.fullmatch(r"[0-9a-f]{40}", candidate) and candidate != BASE
               and identity["application_sha"] == candidate and identity["recipe_sha"] == candidate,
               "FRESH_IDENTITY")
        def safe_id(value):
            return type(value) is str and re.fullmatch(
                r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}", value) is not None

        def parent_metadata(value, kind, identity, name):
            demand(value["id"] == identity and value["kind"] == kind
                   and value["display_name"] == name and type(value["version"]) is int
                   and 1 <= value["version"] <= 9_007_199_254_740_991, "FRESH_PARENT_METADATA")
            return value["version"]

        def manual_receipt(value, kind, parent_id, parent_version, entry, ancestors):
            demand(safe_id(value.get("id")) and value["id"] not in ancestors, "FRESH_MANUAL_RECEIPT")
            expected = {"kind": kind, "id": value["id"], "parent_id": parent_id,
                        "parent_version": parent_version, "stable_key": entry["stable_key"],
                        "display_name": entry["display_name"], "version": 1, "listed": False}
            # 原八字段回执逐项且严格类型比较，不能把布尔当版本或数字当未上架。
            demand(json.dumps(value, sort_keys=True) == json.dumps(expected, sort_keys=True),
                   "FRESH_MANUAL_RECEIPT")
            return value["id"]

        phase = "BLANK"
        demand(sql("SELECT count(*) FROM pg_tables WHERE schemaname NOT IN "
                   "('pg_catalog','information_schema');", "package_fresh") == "0", "FRESH_BLANK")
        phase = "MIGRATE"
        run_install(installed(root, "migrate", cfg))
        phase = "REPEAT_MIGRATE"
        run_install(installed(root, "migrate", cfg))
        phase = "CHECK"
        run_install(installed(root, "check", cfg))
        phase = "INIT"
        initialize(root, cfg, state["fresh_admin_secret"], True, login="package_fresh_admin")
        phase = "REPEAT_INIT"
        initialize(root, cfg, state["fresh_admin_secret"], False, login="package_fresh_admin")
        phase = "START"
        with Server(root, cfg, FRESH_PORT) as server:
            phase = "UNAUTHENTICATED"
            server.request("GET", "/api/v1/catalog/sites", expected=401)
            phase = "FINANCE_UNAUTHENTICATED"
            status, _ = server.request("GET", "/api/v1/finance/targets", expected=401)
            demand(status == 401, "FRESH_FINANCE_UNAUTHENTICATED")
            phase = "TRAFFIC_UNAUTHENTICATED"
            status, _ = server.request("GET", "/api/v1/traffic/targets", expected=401)
            demand(status == 401, "FRESH_TRAFFIC_UNAUTHENTICATED")
            phase = "LOGIN"
            server.login(state["fresh_admin_secret"], login="package_fresh_admin")
            # 同一包内 API、同一正式 Cookie；空清单不能替代来源许可或真实业务登记。
            phase = "FINANCE_TARGETS"
            status, targets = server.request("GET", "/api/v1/finance/targets")
            demand(status == 200 and type(targets) is dict
                   and targets == {"items": [], "next_cursor": None}, "FRESH_FINANCE_TARGETS")
            phase = "TRAFFIC_TARGETS"
            status, targets = server.request("GET", "/api/v1/traffic/targets")
            demand(status == 200 and type(targets) is dict
                   and targets == {"items": [], "next": None}, "FRESH_TRAFFIC_TARGETS")
            phase = "WRITE"
            entry = {"name": "候选空库合成目录", "entry_url": "https://package-fresh.invalid"}
            status, created = server.request("POST", "/api/v1/catalog/sites", entry, expected=201)
            demand(status == 201 and safe_id(created.get("id")), "FRESH_WRITE")
            phase = "READBACK"
            _, page = server.request("GET", "/api/v1/catalog/sites")
            demand(page["total"] == 1 and len(page["items"]) == 1
                   and page["items"][0]["id"] == created["id"]
                   and all(page["items"][0][key] == value for key, value in entry.items()), "FRESH_READBACK")
            # 候选专有正式 Cookie 入口；父版本必须来自对应 metadata GET，不能猜测或用创建回执代替。
            phase = "SITE_METADATA"
            status, metadata = server.request("GET", "/api/v1/catalog/sites/" + created["id"] + "/metadata")
            demand(status == 200, "FRESH_SITE_METADATA")
            site_version = parent_metadata(metadata, "site", created["id"], entry["name"])
            phase = "GROUP_WRITE"
            group_entry = {"stable_key": "package-fresh-group", "display_name": "候选空库合成分组"}
            status, group = server.request("POST", "/api/v1/catalog/sites/" + created["id"] + "/groups/manual",
                                           dict(group_entry, expected_parent_version=site_version), expected=201)
            demand(status == 201, "FRESH_GROUP_WRITE")
            group_id = manual_receipt(group, "group", created["id"], site_version, group_entry, {created["id"]})
            phase = "GROUP_METADATA"
            status, metadata = server.request("GET", "/api/v1/catalog/groups/" + group_id + "/metadata")
            demand(status == 200, "FRESH_GROUP_METADATA")
            group_version = parent_metadata(metadata, "group", group_id, group_entry["display_name"])
            demand(group_version == group["version"], "FRESH_GROUP_METADATA")
            phase = "LINE_WRITE"
            line_entry = {"stable_key": "package-fresh/model", "display_name": "候选空库合成模型"}
            status, line = server.request("POST", "/api/v1/catalog/groups/" + group_id + "/lines/manual",
                                          dict(line_entry, expected_parent_version=group_version), expected=201)
            demand(status == 201, "FRESH_LINE_WRITE")
            line_id = manual_receipt(line, "line", group_id, group_version, line_entry, {created["id"], group_id})
            phase = "DETAIL_READBACK"
            status, detail = server.request("GET", "/api/v1/catalog/sites/" + created["id"])
            demand(status == 200, "FRESH_DETAIL_READBACK")
            # 当前详情查询包含未上架记录；独立 GET 验证完整唯一关系，不读 SQL 或回退到测试入口。
            catalog_rows([detail["site"]], [dict(entry, id=created["id"], group_count=1, version=site_version)],
                         "FRESH_DETAIL_READBACK")
            catalog_rows(detail["groups"], [{"id": group_id, "name": group_entry["display_name"],
                         "version": 1, "listed": False, "description": "", "category_key": None,
                         "confirmed_tag_keys": []}], "FRESH_DETAIL_READBACK")
            catalog_rows(detail["groups"][0]["lines"], [{"id": line_id, "model_key": line_entry["stable_key"],
                         "model_name": line_entry["display_name"], "listed": False, "site_id": created["id"],
                         "group_id": group_id, "site_name": entry["name"], "group_name": group_entry["display_name"],
                         "group_listed": False}], "FRESH_DETAIL_READBACK")
            phase = "LOGOUT"
            server.request("POST", "/api/v1/auth/logout", {}, expected=204)
            phase = "LOGOUT_DENIAL"
            server.request("GET", "/api/v1/catalog/sites", expected=401)
            phase = "STOP"
        phase = "EVIDENCE"
        emit("fresh", {"candidate_sha": candidate, "blank_database": True, "explicit_migrate": True,
                       "repeat_migrate": True, "package_check": True, "interactive_init": True,
                       "repeat_init_rejected": True, "unauthenticated": 401, "real_login": 200,
                       "catalog_write": 201, "catalog_readback": 200, "group_write": 201, "line_write": 201,
                       "catalog_detail_readback": 200, "site_readback": True, "group_readback": True,
                       "line_readback": True, "manual_children_unlisted": True, "logout": 204,
                       "logout_denial": 401, "api_worker_clean_stop": True,
                       "finance_targets": {"unauthenticated": 401, "authenticated": 200, "empty": True},
                       "traffic_targets": {"unauthenticated": 401, "authenticated": 200, "empty": True}})
    except Exception as error:
        # 只允许初始化阶段产生且模式匹配的专用诊断穿透，拒绝仿造文本和其他阶段异常。
        code = initialization_error_code(error)
        expected_mode = {"INIT": "first", "REPEAT_INIT": "repeat"}.get(phase)
        if code is not None and expected_mode is not None and error.fields[1] == expected_mode:
            raise error from None
        # phase 只取本函数中的固定字面量，不使用异常消息或网络返回值。
        raise RuntimeError("FRESH_" + phase + "_FAILED") from None


def recovery(state):
    db("pg_restore", "package_restore", (PRIVATE / "old.dump").read_bytes())
    demand(snapshot("package_restore") == state["backup_snapshot"], "旧包回退恢复摘要不一致")
    root, cfg = state["restore_root"], state["package_restore"]
    run_install(installed(root, "check", cfg))
    with Server(root, cfg, 18083) as server:
        verify_business(server, state)
    demand(snapshot("package_old") == state["backup_snapshot"], "旧库被新版本流程修改")
    emit("recovery", {"different_location": True, "old_package_sha": BASE, "original_database_unchanged": True,
                      "data_scope_rules_audit_equal_before_login": True, "real_login": 200,
                      "catalog_read": 200, "catalog_relationships_confirmed": True, "scope_denial": 403, "clean_stop": True})


def negative(state):
    root, cfg = state["new_root"], state["package_empty"]
    run_install(installed(root, "check", cfg), expected_error="SCHEMA_PENDING")
    run_install(installed(root, "api", cfg), expected_error="SCHEMA_PENDING")
    demand(sql("SELECT count(*) FROM pg_tables WHERE schemaname='public'", "package_empty") == "0", "服务角色自动迁移")
    run_install(installed(root, "migrate", cfg))
    run_install(installed(root, "migrate", cfg))
    run_install(installed(root, "init-admin", cfg), data=b"must-not-be-used\n", expected_error="INIT_LOCAL_TERMINAL")
    bad = PRIVATE / "bad.json"
    value = json.loads(Path(cfg).read_text())
    value["AUTH_ORIGIN"] = "http://public.invalid"
    value["isolated_loopback"] = False
    bad.write_text(json.dumps(value))
    bad.chmod(0o600)
    run_install(installed(root, "api", str(bad)), expected_error="CONFIG_HTTPS")
    sql("UPDATE _sqlx_migrations SET checksum=decode('00','hex') WHERE version=(SELECT max(version) FROM _sqlx_migrations)", "package_empty")
    run_install(installed(root, "check", cfg), expected_error="SCHEMA_DIVERGED")
    web = Path(root) / "web/index.html"
    original = web.read_bytes()
    try:
        web.write_bytes(original + b"corrupt")
        run_install(installed(root, "verify", cfg), expected_error="PKG_HASH")
        run_install(installed(root, "api", cfg), expected_error="PKG_HASH")
    finally:
        web.write_bytes(original)
    unexpected = Path(root) / "m2-seed"
    try:
        unexpected.write_text("not shipped")
        run_install(installed(root, "verify", cfg), expected_error="PKG_ALLOWLIST")
    finally:
        unexpected.unlink()
    emit("negative", {"pending_schema_rejected": True, "no_automatic_migration": True,
                      "pipe_init_rejected": True, "wrong_origin_rejected": True, "checksum_rejected": True,
                      "schema_checksum_rejected": True, "development_file_rejected": True})


def planner(state):
    """仅传递既有候选位置和完整 SHA，不传递数据库或凭据。"""
    candidate = os.environ.get("CANDIDATE_SHA", "")
    demand(len(candidate) == 40 and all(char in "0123456789abcdef" for char in candidate),
           "PLANNER_CANDIDATE_SHA")
    emit("planner", planner_self_check(state["new_root"], candidate))


def legacy_roundtrip(state):
    from legacy_roundtrip import run_stage
    run_stage(state)


def cleanup():
    ARTIFACTS.mkdir(parents=True, exist_ok=True)
    if PRIVATE.exists():
        for name in DATABASES:
            sql(f"DROP DATABASE IF EXISTS {name} WITH (FORCE);")
        sql("DROP ROLE IF EXISTS package_owner;")
        demand(PRIVATE.resolve().is_relative_to(WORK.resolve()), "清理路径越界")
        shutil.rmtree(PRIVATE)
    emit("cleanup", {"private_configs_dumps_terminals_databases_removed": True,
                     "retained": "two archives, archive checksums, redacted installation-evidence.json"})


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("stage", choices=["setup", "baseline", "fresh", "upgrade", "recovery", "negative", "planner", "legacy-roundtrip", "cleanup"])
    args = parser.parse_args()
    demand(os.environ.get("GITHUB_ACTIONS") == "true" and os.environ.get("PACKAGE_PRIVATE_CI") == "1", "仅限私有 CI 隔离夹具")
    def interrupted(_signum, _frame):
        raise RuntimeError("隔离阶段超过时间限制")
    signal.signal(signal.SIGTERM, interrupted)
    try:
        if args.stage in {"setup", "cleanup"}:
            globals()[args.stage]()
        else:
            globals()[args.stage.replace("-", "_")](json.loads(STATE.read_text()))
    except Exception as error:
        # 不打印异常值：库错误可能含连接信息或生成的合成秘密。
        detail = initialization_error_code(error)
        if args.stage == "planner":
            detail = "PLANNER_STAGE_FAILED"
        elif args.stage == "legacy-roundtrip":
            detail = "LEGACY_ROUNDTRIP_STAGE_FAILED"
        elif detail is None:
            detail = str(error) if type(error) is RuntimeError else type(error).__name__
        print(f"INSTALLATION_STAGE_FAILED:{args.stage}:{detail}", file=sys.stderr)
        sys.exit(1)
