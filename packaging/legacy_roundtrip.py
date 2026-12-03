"""仅私库同 SHA 安装演练：实物规划器连接候选隔离 HTTP 测试体。"""
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import subprocess
import sys

import ci_rehearsal as ci

ROOT = Path(__file__).resolve().parent.parent
FIXTURE = ROOT / "packaging/fixtures/legacy-roundtrip.json"
HARNESS = ci.WORK / "legacy-harness"
TEST = "legacy_roundtrip::candidate_package_legacy_roundtrip"
DATABASE = "migration_ledger_fixture"
PHASES = ["identity", "authorization", "preview_zero_write", "atomic_receipt",
          "atomic_audit", "apply_readback", "replay", "conflict_isolated",
          "labels", "disabled_rule", "rollback", "retained_evidence", "cleanup"]


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def candidate():
    sha = os.environ.get("CANDIDATE_SHA", "")
    ci.demand(re.fullmatch(r"[0-9a-f]{40}", sha), "ROUNDTRIP_SHA")
    ci.demand(ci.run(["git", "-C", str(ROOT), "rev-parse", "HEAD"]).decode().strip() == sha,
              "ROUNDTRIP_SOURCE")
    ci.demand(not ci.run(["git", "-C", str(ROOT), "status", "--porcelain", "--untracked-files=no"]),
              "ROUNDTRIP_DIRTY")
    return sha


def prepare():
    """编译在前一条命令完成；只接受 Cargo 报出的唯一真实测试可执行体。"""
    sha = candidate()
    messages = [json.loads(line) for line in (HARNESS / "build.jsonl").read_text().splitlines()]
    executables = [Path(m["executable"]).resolve() for m in messages
                   if m.get("reason") == "compiler-artifact" and m.get("executable")
                   and m.get("target", {}).get("name") == "migration_control"
                   and m.get("profile", {}).get("test")]
    ci.demand(len(executables) == 1 and executables[0].is_file()
              and executables[0].is_relative_to(HARNESS.resolve()), "ROUNDTRIP_BINARY")
    stamp = {"candidate_sha": sha, "executable": str(executables[0]),
             "executable_sha256": digest(executables[0]), "input_sha256": digest(FIXTURE)}
    (HARNESS / "stamp.json").write_text(json.dumps(stamp))


def planner(root, sha):
    manifest = ci.verify(root)
    ci.demand(manifest["format"] == 2 and manifest["application_sha"] == sha
              and manifest["recipe_sha"] == sha, "ROUNDTRIP_PACKAGE")
    payload = FIXTURE.read_bytes()
    executable = str(Path(root).resolve() / "bin/api-manger-migration-plan")
    env = {"LANG": "C", "LC_ALL": "C"}
    if os.name == "nt":
        env["SYSTEMROOT"] = os.environ["SYSTEMROOT"]
    def invoke(data):
        return subprocess.run([executable, "dry-run"], input=data, cwd=root,
                              env=env, capture_output=True, timeout=8)
    result = invoke(payload)
    ci.demand(result.returncode == 0 and not result.stderr, "ROUNDTRIP_PLANNER")
    plan = json.loads(result.stdout)
    ci.demand(plan["mode"] == "dry_run_only" and plan["version"] == 1
              and re.fullmatch(r"migration_v1_[0-9a-f]{64}", plan["plan_id"]), "ROUNDTRIP_PLAN")
    repeat = invoke(payload)
    ci.demand(repeat.returncode == 0 and not repeat.stderr and repeat.stdout == result.stdout,
              "ROUNDTRIP_DETERMINISM")
    invalid = json.loads(payload)
    invalid["sanitized"] = False
    rejected = invoke(json.dumps(invalid).encode())
    ci.demand(rejected.returncode == 2 and rejected.stdout == b""
              and rejected.stderr == b"MIG_CONTRACT\n", "ROUNDTRIP_REJECTION")
    return plan["plan_id"]


def validate_evidence(value, sha, plan_id):
    expected = {"candidate_sha": sha, "input_sha256": digest(FIXTURE), "plan_id": plan_id,
                "phases": PHASES, "applied": 8, "base_retained": 3, "base_removed": 3,
                "bindings_applied": 0, "status": "passed"}
    ci.demand(json.dumps(value, sort_keys=True) == json.dumps(expected, sort_keys=True),
              "ROUNDTRIP_BODY_EVIDENCE")
    return expected


def cleanup_database():
    marker = HARNESS / "owner.json"
    if not marker.exists():
        return
    identity = json.loads(marker.read_text())
    owner, token = identity["role"], identity["token"]
    ci.demand(re.fullmatch(r"legacy_roundtrip_[0-9a-f]{24}", owner), "ROUNDTRIP_OWNER")
    ci.demand(re.fullmatch(r"[0-9a-f]{32}", token), "ROUNDTRIP_OWNER")
    attested = ci.sql(f"SELECT coalesce(shobj_description(oid,'pg_authid'),'unowned') FROM pg_roles WHERE rolname='{owner}'")
    if not attested:
        marker.unlink()
        return
    ci.demand(attested == "legacy-roundtrip:" + token, "ROUNDTRIP_OWNER")
    actual = ci.sql("SELECT pg_get_userbyid(datdba) FROM pg_database "
                    "WHERE datname='migration_ledger_fixture'")
    # 数据库预存在或别的阶段所有时绝不删除。
    if actual == owner:
        ci.sql(f"DROP DATABASE {DATABASE} WITH (FORCE)")
    ci.sql(f"DROP ROLE IF EXISTS {owner}")
    marker.unlink()


def cleanup():
    cleanup_database()
    if HARNESS.exists():
        ci.demand(HARNESS.resolve().parent == ci.WORK.resolve(), "ROUNDTRIP_CLEANUP_PATH")
        shutil.rmtree(HARNESS)


def run_stage(state):
    sha = candidate()
    stamp = json.loads((HARNESS / "stamp.json").read_text())
    binary = Path(stamp["executable"])
    ci.demand(binary.resolve().is_relative_to(HARNESS.resolve())
              and stamp["candidate_sha"] == sha and stamp["input_sha256"] == digest(FIXTURE)
              and stamp["executable_sha256"] == digest(binary), "ROUNDTRIP_STAMP")
    plan_id = planner(state["new_root"], sha)
    evidence = HARNESS / "body.json"
    ci.demand(not evidence.exists() and not (HARNESS / "owner.json").exists(), "ROUNDTRIP_STALE")
    ci.demand(ci.sql("SELECT count(*) FROM pg_database WHERE datname='migration_ledger_fixture'") == "0",
              "ROUNDTRIP_DATABASE_EXISTS")
    role = "legacy_roundtrip_" + secrets.token_hex(12)
    secret = secrets.token_hex(32)
    token = secrets.token_hex(16)
    (HARNESS / "owner.json").write_text(json.dumps({"role": role, "token": token}))
    try:
        # 所有权标记与角色创建同事务，失败或名称冲突不能授权清理现有角色。
        ci.sql(f"BEGIN; CREATE ROLE {role} LOGIN PASSWORD '{secret}'; "
               f"COMMENT ON ROLE {role} IS 'legacy-roundtrip:{token}'; COMMIT;")
        ci.sql(f"CREATE DATABASE {DATABASE} OWNER {role}")
        # 仅最小环境；无代理、下游、真实配置或候选安装口令。
        env = {"LANG": "C", "LC_ALL": "C", "CANDIDATE_SHA": sha,
               "LEGACY_ROUNDTRIP_ISOLATED": "1", "LEGACY_ROUNDTRIP_PLAN_ID": plan_id,
               "LEGACY_ROUNDTRIP_EVIDENCE": str(evidence.resolve()),
               "DATABASE_URL": f"postgres://{role}:{secret}@127.0.0.1:5432/{DATABASE}"}
        result = subprocess.run([str(binary), "--exact", TEST, "--ignored", "--test-threads=1"],
                                env=env, capture_output=True, timeout=38)
        # 不能以退出零、列表、未匹配或忽略的测试替代测试正文。
        ci.demand(result.returncode == 0 and evidence.is_file(), "ROUNDTRIP_EXECUTION")
        proof = validate_evidence(json.loads(evidence.read_text()), sha, plan_id)
    finally:
        cleanup_database()
    ci.emit("legacy-roundtrip", proof)


if __name__ == "__main__":
    try:
        ci.demand(os.environ.get("GITHUB_ACTIONS") == "true"
                  and os.environ.get("PACKAGE_PRIVATE_CI") == "1", "ROUNDTRIP_PRIVATE")
        ci.demand(len(sys.argv) == 2 and sys.argv[1] in {"prepare", "cleanup"}, "ROUNDTRIP_COMMAND")
        globals()[sys.argv[1]]()
    except Exception:
        print("LEGACY_ROUNDTRIP_FAILED", file=sys.stderr)
        sys.exit(1)
