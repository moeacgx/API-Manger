#!/usr/bin/env python3
"""仅固定私有 Actions 作业：单次执行隔离财务原生边界测试，所有子进程输出留在本地。"""
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import sys
import tempfile

TEST = "m2_finance_fixture::tests::isolated_loss_pg_seed_seal_projection_and_native_rejection"
REFS = {
    "refs/heads/feat/integration-m2-candidate",
    "refs/heads/feat/integration-product-operations-candidate",
    "refs/heads/feat/integration-product-acceptance-candidate",
    "refs/heads/feat/integration-product-acceptance-browser-ready-local",
}
PG_KEYS = (
    "PGHOSTADDR PGHOST PGPORT PGUSER PGPASSWORD PGDATABASE PGOPTIONS PGSSLMODE "
    "PGSSLROOTCERT PGSSLCERT PGSSLKEY PGAPPNAME PGPASSFILE PGSERVICE PGSERVICEFILE"
).split()


class Rejected(Exception):
    """只携带固定阶段类别，不携带子进程信息。"""


def gate(env):
    expected = {
        "GITHUB_ACTIONS": "true", "GITHUB_EVENT_NAME": "workflow_dispatch",
        "RUNNER_ENVIRONMENT": "github-hosted", "RUNNER_OS": "Linux",
        "GITHUB_JOB": "finance-native-boundary", "M2_REPOSITORY_PRIVATE": "true",
        "M2_ISOLATED_FIXTURE": "1", "HTTP_ADDR": "127.0.0.1:8080",
        "AUTH_ORIGIN": "http://127.0.0.1:8080", "AUTH_INSECURE_LOOPBACK": "1",
    }
    sha = env.get("GITHUB_SHA", "")
    if (any(env.get(k) != v for k, v in expected.items())
            or not re.fullmatch(r"[0-9a-f]{40}", sha)
            or env.get("CANDIDATE_SHA") != sha or env.get("GITHUB_REF") not in REFS
            or not re.fullmatch(r"[1-9][0-9]*", env.get("GITHUB_RUN_ID", ""))
            or any(k in env for k in PG_KEYS)
            or env.get("DATABASE_URL") != "postgres://m2_fixture:m2_native_boundary_only@127.0.0.1:5432/m2_fixture"):
        raise Rejected("门禁")


def invoke(command, env, stage, seconds=55, output_limit=1024 * 1024):
    # GNU timeout 对本次进程组 TERM，五秒后 KILL；外层仅为 timeout 自身失常兜底。
    bounded = ["timeout", "--signal=TERM", "--kill-after=5s", f"{seconds}s", *map(str, command)]
    with tempfile.TemporaryFile() as output, tempfile.TemporaryFile() as errors:
        try:
            result = subprocess.run(bounded, env=env, stdin=subprocess.DEVNULL,
                                    stdout=output, stderr=errors, timeout=seconds + 10)
        except (OSError, subprocess.TimeoutExpired):
            raise Rejected(stage) from None
        if result.returncode != 0 or output.tell() + errors.tell() > output_limit:
            raise Rejected(stage)
        output.seek(0)
        try:
            return output.read().decode("utf-8")
        except UnicodeError:
            raise Rejected(stage) from None


def checkout(env, root):
    sha = env["GITHUB_SHA"]
    if invoke(["git", "rev-parse", "HEAD"], env, "对象核验").strip() != sha:
        raise Rejected("对象核验")
    if invoke(["git", "cat-file", "-t", sha], env, "对象核验").strip() != "commit":
        raise Rejected("对象核验")
    if invoke(["git", "status", "--porcelain=v1", "--untracked-files=all"], env, "对象核验").strip():
        raise Rejected("对象核验")
    expected = invoke(["git", "rev-parse", f"{sha}^{{tree}}"], env, "对象核验").strip()
    actual = invoke(["git", "write-tree"], env, "对象核验").strip()
    if not re.fullmatch(r"[0-9a-f]{40}", expected) or actual != expected:
        raise Rejected("对象核验")
    if root != Path(env.get("GITHUB_WORKSPACE", "")).resolve():
        raise Rejected("对象核验")


def artifact(text, root, target):
    candidates = []
    finished = 0
    for line in text.splitlines():
        try:
            item = json.loads(line)
        except (ValueError, TypeError):
            raise Rejected("测试产物") from None
        if not isinstance(item, dict):
            raise Rejected("测试产物")
        if item.get("reason") == "build-finished":
            if item.get("success") is not True:
                raise Rejected("测试产物")
            finished += 1
        spec = item.get("target", {})
        if (item.get("reason") == "compiler-artifact" and spec.get("name") == "m2-seed"
                and item.get("profile", {}).get("test") is True):
            if (spec.get("kind") != ["bin"]
                    or Path(spec.get("src_path", "")).resolve() != root / "apps/api-server/src/bin/m2-seed.rs"
                    or "isolated-loss-fixture" not in item.get("features", [])
                    or not isinstance(item.get("executable"), str)):
                raise Rejected("测试产物")
            executable = Path(item["executable"]).resolve()
            if (executable.parent != target / "debug/deps"
                    or not re.fullmatch(r"m2_seed-[0-9a-f]+", executable.name)
                    or not executable.is_file() or not os.access(executable, os.X_OK)):
                raise Rejected("测试产物")
            candidates.append(executable)
    if finished != 1 or len(candidates) != 1:
        raise Rejected("测试产物")
    return candidates[0]


def listed(text):
    if [line for line in text.splitlines() if line] != [f"{TEST}: test", "1 test, 0 benchmarks"]:
        raise Rejected("精确列名")


def receipt(text):
    lines = [line for line in text.splitlines() if line]
    if (len(lines) != 3 or lines[0] != "running 1 test" or lines[1] != f"test {TEST} ... ok"
            or not re.fullmatch(r"test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured; [0-9]+ filtered out; finished in [0-9]+\.[0-9]+s", lines[2])):
        raise Rejected("执行计数")


def execute_test(executable, env):
    # 验证新编译产物的精确 ignored 列名和内容哈希，执行体只有这一处，失败不重试。
    digest = hashlib.sha256(executable.read_bytes()).digest()
    listed(invoke([executable, TEST, "--ignored", "--exact", "--list", "--color", "never"], env, "精确列名"))
    if hashlib.sha256(executable.read_bytes()).digest() != digest:
        raise Rejected("测试产物")
    result = invoke([executable, TEST, "--ignored", "--exact", "--test-threads=1", "--color", "never"], env, "测试执行")
    receipt(result)


def main():
    if len(sys.argv) != 1:
        raise Rejected("参数")
    env = os.environ.copy()
    gate(env)
    root = Path.cwd().resolve()
    checkout(env, root)
    print("原生财务边界：门禁与对象核验通过", flush=True)
    # 管理员密码仅属于本作业，生成后先发掩码指令，不写 GITHUB_ENV/输出/工件。
    secret = secrets.token_hex(32)
    print(f"::add-mask::{secret}", flush=True)
    # 不继承可能影响测试体或编译产物的可选开关。
    for key in ("M2_FIXTURE_PASSWORD", "M2_FINANCE_LOSS_SEED_BUDGET_MS", "M2_FINANCE_LOSS_ISOLATED", "RUST_TEST_NOCAPTURE"):
        env.pop(key, None)
    scratch_root = root / ".tmp"
    scratch_root.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="finance-native-boundary-", dir=scratch_root) as scratch:
        target = (Path(scratch) / "target").resolve()
        env["CARGO_TARGET_DIR"] = str(target)
        flags = ["-p", "api-server", "--features", "isolated-loss-fixture", "--locked", "-j2"]
        invoke(["cargo", "build", *flags, "--bin", "api-server", "--bin", "m2-seed"], env, "预编译", 300, 16 * 1024 * 1024)
        build = invoke(["cargo", "test", *flags, "--bin", "m2-seed", "--no-run", "--message-format=json"], env, "测试预编译", 300, 16 * 1024 * 1024)
        executable = artifact(build, root, target)
        print("原生财务边界：预编译通过", flush=True)
        invoke([target / "debug/api-server", "--migrate"], env, "迁移")
        env["M2_FIXTURE_PASSWORD"] = secret
        try:
            invoke([target / "debug/m2-seed", "seed"], env, "默认种子")
            print("原生财务边界：准备通过", flush=True)
            execute_test(executable, env)
            print("原生财务边界：执行 1 项，通过 1 项", flush=True)
        finally:
            env.pop("M2_FIXTURE_PASSWORD", None)
    print("原生财务边界：临时文件清理完成", flush=True)


if __name__ == "__main__":
    try:
        main()
    except Rejected as error:
        print(f"原生财务边界：{error}失败", file=sys.stderr)
        sys.exit(1)
    except BaseException:
        print("原生财务边界：操作失败", file=sys.stderr)
        sys.exit(1)
