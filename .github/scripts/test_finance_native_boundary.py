"""离线测试：只使用内存假子进程，不执行 Cargo、种子、服务或 PostgreSQL。"""
import contextlib
import io
import importlib.util
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("boundary", Path(__file__).with_name("verify-finance-native-boundary.py"))
boundary = importlib.util.module_from_spec(spec)
spec.loader.exec_module(boundary)


def success():
    return f"\nrunning 1 test\ntest {boundary.TEST} ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 12 filtered out; finished in 0.42s\n\n"


class BoundaryTests(unittest.TestCase):
    def test_exact_one_success_receipt(self):
        boundary.receipt(success())

    def test_zero_ignored_failed_wrong_name_duplicate_and_fake_receipts_fail(self):
        for text in ["", "1 passed", "{\"passed\":1}", success().replace("running 1", "running 0"),
                     success().replace("1 passed", "0 passed"), success().replace("0 ignored", "1 ignored"),
                     success().replace(" ... ok", " ... ignored"), success().replace("0 failed", "1 failed"),
                     success().replace(boundary.TEST, "other_test"), success() + success(),
                     success() + "unexpected-sensitive-body\n", success().replace("test result: ok", "test result: FAILED")]:
            with self.subTest(text=text[:20]), self.assertRaises(boundary.Rejected):
                boundary.receipt(text)

    def test_list_must_select_exact_ignored_test(self):
        boundary.listed(f"{boundary.TEST}: test\n\n1 test, 0 benchmarks\n")
        for text in ["0 tests, 0 benchmarks", "other: test\n1 test, 0 benchmarks", f"{boundary.TEST}: test\n2 tests, 0 benchmarks"]:
            with self.assertRaises(boundary.Rejected):
                boundary.listed(text)

    def test_nonzero_timeout_and_secret_output_never_become_success(self):
        for code in [1, 101, 124, 137, -15]:
            def fake(command, **kwargs):
                kwargs["stdout"].write(success().encode())
                kwargs["stderr"].write(b"secret-sentinel")
                return subprocess.CompletedProcess(command, code)
            with patch.object(boundary.subprocess, "run", fake), self.assertRaises(boundary.Rejected) as error:
                boundary.invoke(["never-executed"], {}, "测试执行")
            self.assertEqual(str(error.exception), "测试执行")
        with patch.object(boundary.subprocess, "run", side_effect=subprocess.TimeoutExpired("secret-sentinel", 55)), self.assertRaises(boundary.Rejected) as error:
            boundary.invoke(["never-executed"], {}, "测试执行")
        self.assertEqual(str(error.exception), "测试执行")

    def test_timeout_limits_and_stderr_separation(self):
        calls = []
        def fake(command, **kwargs):
            calls.append(command)
            self.assertEqual(kwargs["timeout"], 65)
            kwargs["stdout"].write(b"safe")
            kwargs["stderr"].write(b"hidden-compiler-diagnostic")
            return subprocess.CompletedProcess(command, 0)
        with patch.object(boundary.subprocess, "run", fake):
            self.assertEqual(boundary.invoke(["never-executed"], {}, "测试执行"), "safe")
        self.assertEqual(calls[0][:4], ["timeout", "--signal=TERM", "--kill-after=5s", "55s"])

    def test_selected_artifact_rejects_unrelated_binary_or_missing_feature(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            target = root / "target"
            executable = target / "debug/deps/m2_seed-abcdef123"
            executable.parent.mkdir(parents=True)
            executable.write_bytes(b"offline-test-only")
            executable.chmod(0o700)
            item = {"reason": "compiler-artifact", "target": {"name": "m2-seed", "kind": ["bin"], "src_path": str(root / "apps/api-server/src/bin/m2-seed.rs")},
                    "profile": {"test": True}, "features": ["isolated-loss-fixture"], "executable": str(executable)}
            finish = json.dumps({"reason": "build-finished", "success": True})
            self.assertEqual(boundary.artifact(json.dumps(item) + "\n" + finish, root, target), executable)
            for key, value in [("features", []), ("executable", str(root / "foreign")), ("profile", {"test": False})]:
                with self.assertRaises(boundary.Rejected):
                    boundary.artifact(json.dumps(item | {key: value}) + "\n" + finish, root, target)
            for text in [finish, json.dumps(item), json.dumps(item) + "\n" + json.dumps(item) + "\n" + finish,
                         json.dumps(item) + "\n" + finish.replace("true", "false"), "Compiling anything\n" + finish]:
                with self.assertRaises(boundary.Rejected):
                    boundary.artifact(text, root, target)

    def test_body_runs_once_and_failed_receipt_is_not_retried(self):
        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory) / "fake-only"
            binary.write_bytes(b"not-executable-test-fixture")
            for reply in [success(), success().replace("1 passed", "0 passed")]:
                calls = []
                def fake(command, env, stage, *args):
                    calls.append(command)
                    return f"{boundary.TEST}: test\n\n1 test, 0 benchmarks\n" if "--list" in command else reply
                with patch.object(boundary, "invoke", fake):
                    if reply == success():
                        boundary.execute_test(binary, {})
                    else:
                        with self.assertRaises(boundary.Rejected):
                            boundary.execute_test(binary, {})
                self.assertEqual(len(calls), 2)
                self.assertEqual(sum("--list" not in c for c in calls), 1)
                self.assertEqual(calls[1], [binary, boundary.TEST, "--ignored", "--exact", "--test-threads=1", "--color", "never"])

    def test_binary_changed_after_list_cannot_run(self):
        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory) / "fake-only"
            binary.write_bytes(b"before")
            def fake(*args):
                binary.write_bytes(b"after")
                return f"{boundary.TEST}: test\n\n1 test, 0 benchmarks\n"
            with patch.object(boundary, "invoke", fake), self.assertRaises(boundary.Rejected):
                boundary.execute_test(binary, {})

    def test_checkout_requires_exact_commit_tree_and_clean_workspace(self):
        root = Path.cwd().resolve()
        sha = "a" * 40
        tree = "b" * 40
        env = {"GITHUB_SHA": sha, "GITHUB_WORKSPACE": str(root)}
        good = [sha + "\n", "commit\n", "", tree + "\n", tree + "\n"]
        with patch.object(boundary, "invoke", side_effect=good):
            boundary.checkout(env, root)
        for index, value in [(0, "c" * 40), (1, "tree\n"), (2, " M tracked\n"), (3, "invalid"), (4, "d" * 40)]:
            replies = good.copy()
            replies[index] = value
            with patch.object(boundary, "invoke", side_effect=replies), self.assertRaises(boundary.Rejected):
                boundary.checkout(env, root)

    def test_job_prepares_once_then_executes_once_and_cleans_private_files(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            calls = []
            def fake_invoke(command, env, stage, *args):
                calls.append((stage, command))
                if stage in ("预编译", "测试预编译", "迁移"):
                    self.assertNotIn("M2_FIXTURE_PASSWORD", env)
                if stage == "默认种子":
                    self.assertEqual(env["M2_FIXTURE_PASSWORD"], "f" * 64)
                return ""
            with patch.object(boundary.Path, "cwd", return_value=root), patch.object(boundary, "gate"), patch.object(boundary, "checkout"), \
                    patch.object(boundary, "invoke", fake_invoke), patch.object(boundary, "artifact", return_value=root / "test-binary"), \
                    patch.object(boundary, "execute_test") as body, patch.object(boundary.secrets, "token_hex", return_value="f" * 64), \
                    patch.object(boundary.sys, "argv", ["script"]), contextlib.redirect_stdout(io.StringIO()) as output:
                boundary.main()
            self.assertEqual([stage for stage, _ in calls], ["预编译", "测试预编译", "迁移", "默认种子"])
            body.assert_called_once()
            self.assertIn("--migrate", calls[2][1])
            self.assertEqual(calls[3][1][-1], "seed")
            self.assertNotIn("finance-loss-seed", str(calls))
            self.assertEqual(list((root / ".tmp").iterdir()), [])
            self.assertEqual(output.getvalue().count("::add-mask::"), 1)

    def test_gate_refuses_pr_private_mismatch_sha_and_pg_override(self):
        env = {"GITHUB_ACTIONS": "true", "GITHUB_EVENT_NAME": "workflow_dispatch", "RUNNER_ENVIRONMENT": "github-hosted", "RUNNER_OS": "Linux",
               "GITHUB_JOB": "finance-native-boundary", "M2_REPOSITORY_PRIVATE": "true", "M2_ISOLATED_FIXTURE": "1", "HTTP_ADDR": "127.0.0.1:8080",
               "AUTH_ORIGIN": "http://127.0.0.1:8080", "AUTH_INSECURE_LOOPBACK": "1", "GITHUB_RUN_ID": "123", "GITHUB_SHA": "a" * 40,
               "CANDIDATE_SHA": "a" * 40, "GITHUB_REF": next(iter(boundary.REFS)),
               "DATABASE_URL": "postgres://m2_fixture:m2_native_boundary_only@127.0.0.1:5432/m2_fixture"}
        boundary.gate(env)
        for key, value in [("GITHUB_EVENT_NAME", "pull_request"), ("M2_REPOSITORY_PRIVATE", "false"), ("CANDIDATE_SHA", "b" * 40),
                           ("GITHUB_REF", "refs/heads/main"), ("RUNNER_ENVIRONMENT", "self-hosted"), ("GITHUB_JOB", "isolated-path"),
                           ("DATABASE_URL", env["DATABASE_URL"] + "?options=override"), *[(key, "") for key in boundary.PG_KEYS]]:
            with self.assertRaises(boundary.Rejected):
                boundary.gate(env | {key: value})


if __name__ == "__main__":
    unittest.main()
