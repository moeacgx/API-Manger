"""连接与诊断回归只使用合成输入、受控子进程，绝不连接数据库。"""

import contextlib
import io
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import install
import ci_rehearsal as rehearsal
import ci_bridge


CONFIG = {"DATABASE_URL": "postgres://package_owner:synthetic_only@127.0.0.1:5432/package_old",
          "dedicated_database": "package_old"}


class ConnectionTest(unittest.TestCase):
    def test_real_fake_psql_child_checks_only_expected_fields(self):
        parent = Path(__file__).resolve().parent.parent / ".tmp/preflight-tests"
        parent.mkdir(parents=True, exist_ok=True)
        real_run = subprocess.run
        with tempfile.TemporaryDirectory(dir=parent) as folder:
            child = Path(folder) / "fake_psql.py"
            # 只输出固定结果，失败时不回显 argv/env；认证数据仅为本例合成值。
            child.write_text('''import os,sys
if sys.argv[1:] == ["--version"]:
    assert "PGPASSWORD" not in os.environ
    print("psql (PostgreSQL) 18.1")
else:
    ok = sys.argv[1:] == ["-X", "-w", "-qAt", "-v", "ON_ERROR_STOP=1"]
    ok = ok and os.environ.get("PGDATABASE") == "package_old"
    ok = ok and os.environ.get("PGUSER") == "package_owner"
    ok = ok and os.environ.get("PGPASSWORD") == "synthetic_only"
    ok = ok and os.environ.get("PGHOSTADDR") == "127.0.0.1"
    ok = ok and os.environ.get("PGPORT") == "5432"
    ok = ok and os.environ.get("PGCONNECT_TIMEOUT") == "3"
    ok = ok and sys.stdin.read() == "SELECT 1;"
    sys.stdout.write("OK" if ok else "REJECTED")
    sys.exit(0 if ok else 1)
''', encoding="utf-8")

            def controlled(args, **kwargs):
                self.assertEqual(args[0], "psql")
                return real_run([sys.executable, "-B", str(child), *args[1:]], **kwargs)

            with patch.object(install.subprocess, "run", side_effect=controlled):
                self.assertEqual(install.sql(CONFIG, "SELECT 1;"), "OK")

    def test_explicit_libpq_fields_no_authentication_in_argv_or_parent(self):
        before = dict(os.environ)
        calls = []

        def fake(args, **kwargs):
            calls.append((args, kwargs))
            return subprocess.CompletedProcess(args, 0, "psql (PostgreSQL) 18.1\n" if "--version" in args else "ok\n", "")

        with patch.object(install.subprocess, "run", side_effect=fake):
            self.assertEqual(install.sql(CONFIG, "SELECT 1;"), "ok")
        args, options = calls[-1]
        env = options["env"]
        self.assertEqual(env["PGDATABASE"], "package_old")
        self.assertEqual(env["PGUSER"], "package_owner")
        self.assertEqual(env["PGPASSWORD"], "synthetic_only")
        self.assertEqual(env["PGHOST"], "127.0.0.1")
        self.assertEqual(env["PGHOSTADDR"], "127.0.0.1")
        self.assertEqual(env["PGPORT"], "5432")
        self.assertIn("-X", args)
        self.assertIn("-w", args)
        for value in ("synthetic_only", "package_owner", CONFIG["DATABASE_URL"]):
            self.assertNotIn(value, " ".join(args))
        self.assertNotIn("PGPASSWORD", calls[0][1]["env"])
        self.assertTrue(dict(os.environ) == before, "父进程环境不得改变；不输出环境内容")

    def test_rejects_ambiguous_uri_before_starting_subprocess(self):
        invalid = [
            "postgres://u:p@localhost/package_old", "postgres://u:p@127.1/package_old",
            "postgres://u:p@2130706433/package_old", "postgres://u:p@127.0.0.01/package_old",
            "postgres://u:p@[::ffff:127.0.0.1]/package_old", "postgres://u:p@[::1%25lo]/package_old",
            "postgres://u:p@127.0.0.1:0/package_old", "postgres://u:p@127.0.0.1:65536/package_old",
            "postgres://u:p@127.0.0.1:/package_old", "postgres://u:p@127.0.0.1:05432/package_old",
            "postgres://u:p@127.0.0.1/package_old?", "postgres://u:p@127.0.0.1/package_old#",
            "postgres://u:p@127.0.0.1/package_old?host=elsewhere", "postgres://u:p@127.0.0.1/other",
            "postgres://u:%70@127.0.0.1/package_old", "postgres://%75:p@127.0.0.1/package_old",
            "postgres://u:p@127.0.0.1/%70ackage_old", "postgres://u:p@127.0.0.1/package_old\n",
            "postgres://u:p\x00@127.0.0.1/package_old", "postgres://u:密@127.0.0.1/package_old",
            "postgres://u:p@127.0.0.1,127.0.0.2/package_old", "postgres://u:@127.0.0.1/package_old",
            "postgres://:p@127.0.0.1/package_old", "mysql://u:p@127.0.0.1/package_old",
        ]
        with patch.object(install.subprocess, "run") as process:
            for uri in invalid:
                with self.subTest(index=invalid.index(uri)), self.assertRaises(install.Refused):
                    install.sql({**CONFIG, "DATABASE_URL": uri}, "SELECT 1;")
            self.assertEqual(process.call_count, 0, "无效 URI 不得启动子进程")

    def test_canonical_ipv6_default_port_and_no_environment_overrides(self):
        config = {**CONFIG, "DATABASE_URL": "postgresql://owner:sample_only@[::1]/package_old"}
        with patch.dict(os.environ, {"PGSERVICE": "bad", "PGHOST": "remote", "PGPASSWORD": "bad", "PGOPTIONS": "bad"}):
            env = install.connection_environment(config)
        self.assertEqual(env["PGHOSTADDR"], "::1")
        self.assertEqual(env["PGPORT"], "5432")
        self.assertEqual(env["PGPASSWORD"], "sample_only")
        self.assertNotIn("PGSERVICE", env)
        self.assertEqual(env["PGPASSFILE"], os.devnull)

    def test_client_failure_timeout_and_version_failure_are_fixed(self):
        good = subprocess.CompletedProcess([], 0, "psql (PostgreSQL) 18.1\n", "")
        for failure in (subprocess.TimeoutExpired("secret", 1, output="secret"),
                        subprocess.CompletedProcess([], 2, "secret", "secret")):
            with patch.object(install.subprocess, "run", side_effect=[good, failure]):
                with self.assertRaisesRegex(install.Refused, "^DATABASE_CHECK$"):
                    install.sql(CONFIG, "SELECT 1;")
        with patch.object(install.subprocess, "run", side_effect=OSError("secret")):
            with self.assertRaisesRegex(install.Refused, "^DATABASE_CLIENT_VERSION$"):
                install.sql(CONFIG, "SELECT 1;")


class BridgeTest(unittest.TestCase):
    def environment(self):
        config = {**CONFIG, "DATABASE_URL": "postgres://package_owner:" + "a" * 64 + "@127.0.0.1:5432/package_old"}
        env = install.connection_environment(config)
        # 桥运行在 Linux；跨平台离线测试显式设置 Linux 的空文件路径。
        env.update(PGPASSFILE="/dev/null", PGSERVICEFILE="/dev/null")
        return env

    def test_forwarding_selects_dedicated_role_database_tcp_and_timeouts(self):
        env = self.environment()
        args = ["-X", "-w", "-qAt", "-v", "ON_ERROR_STOP=1"]
        command = ci_bridge.command("b" * 64, args, env)
        forwarded = {}
        index = 3
        while command[index] == "-e":
            key = command[index + 1]
            forwarded[key] = env[key]
            index += 2
        self.assertEqual(command[index:], ["b" * 64, "psql", *args])
        self.assertEqual(set(forwarded), set(ci_bridge.PARAMETERS))
        self.assertEqual(forwarded["PGDATABASE"], "package_old")
        self.assertEqual(forwarded["PGUSER"], "package_owner")
        self.assertEqual(forwarded["PGHOSTADDR"], "127.0.0.1")
        self.assertEqual(forwarded["PGHOST"], "127.0.0.1")
        self.assertEqual(forwarded["PGPORT"], "5432")
        self.assertEqual(forwarded["PGCONNECT_TIMEOUT"], "3")
        self.assertEqual(forwarded["PGOPTIONS"], "-c statement_timeout=5000 -c lock_timeout=2000")
        self.assertTrue(all(value not in command for value in ("a" * 64, "package_owner", "package_old")))
        self.assertNotIn("-U", command)
        self.assertNotIn("-d", command)

    def test_no_fallback_to_admin_or_socket_and_no_parameter_override(self):
        env = self.environment()
        args = ["-X", "-w", "-qAt", "-v", "ON_ERROR_STOP=1"]
        for key, value in (("PGUSER", "postgres"), ("PGDATABASE", "postgres"), ("PGHOST", ""),
                           ("PGHOSTADDR", "::1"), ("PGPORT", "5433"), ("PGPASSWORD", ""),
                           ("PGCONNECT_TIMEOUT", "0"), ("PGOPTIONS", "")):
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, "^BRIDGE_REJECTED$"):
                ci_bridge.command("b" * 64, args, {**env, key: value})
        with self.assertRaises(ValueError):
            ci_bridge.command("b" * 64, args + ["-U", "postgres"], env)
        self.assertEqual(ci_bridge.command("b" * 64, ["--version"], {}),
                         ["docker", "exec", "-i", "b" * 64, "psql", "--version"])


class DiagnosisTest(unittest.TestCase):
    def execute(self, stderr=b"DATABASE_CHECK\n", stdout=b"", returncode=1, expected=None):
        result = subprocess.CompletedProcess([], returncode, stdout, stderr)
        with patch.object(rehearsal.subprocess, "run", return_value=result):
            return rehearsal.run_install([sys.executable, "install.py", "migrate"], expected_error=expected)

    def test_known_code_is_preserved(self):
        for code in ("DATABASE_CHECK", "DATABASE_CLIENT_VERSION", "SCHEMA_DIVERGED", "MIGRATION_FAILED"):
            with self.subTest(code=code), self.assertRaisesRegex(RuntimeError, "^INSTALL_SUBCOMMAND_FAILED:migrate:" + code + "$"):
                self.execute(stderr=(code + "\n").encode())

    def test_untrusted_text_never_leaks(self):
        for payload in (b"DATABASE_CHECK\nsynthetic_secret", b"prefix DATABASE_CHECK\n",
                        b"DATABASE_CHECK suffix\n", b"/private/user/path", b"DATABASE_CHECK\n\n", b"\xff"):
            with self.assertRaisesRegex(RuntimeError, "^INSTALL_SUBCOMMAND_FAILED:migrate:INSTALL_UNKNOWN_ERROR$"):
                self.execute(stderr=payload)
        with self.assertRaisesRegex(RuntimeError, "INSTALL_UNKNOWN_ERROR$"):
            self.execute(stdout=b"synthetic_secret")

    def test_negative_requires_exact_expected_code_and_failure(self):
        self.execute(expected="DATABASE_CHECK")
        with self.assertRaisesRegex(RuntimeError, "DATABASE_CHECK$"):
            self.execute(expected="SCHEMA_DIVERGED")
        with self.assertRaisesRegex(RuntimeError, "INSTALL_UNEXPECTED_SUCCESS$"):
            self.execute(returncode=0, expected="DATABASE_CHECK")

    def test_timeout_signal_and_unknown_command_are_fixed_codes(self):
        with patch.object(rehearsal.subprocess, "run", side_effect=subprocess.TimeoutExpired("secret command", 1, output=b"secret", stderr=b"secret")):
            with self.assertRaisesRegex(RuntimeError, "^INSTALL_SUBCOMMAND_FAILED:migrate:INSTALL_TIMEOUT$"):
                rehearsal.run_install([sys.executable, "install.py", "migrate"])
        with self.assertRaisesRegex(RuntimeError, "INSTALL_EXIT_SIGNAL$"):
            self.execute(returncode=-15)
        with self.assertRaisesRegex(RuntimeError, "^INSTALL_SUBCOMMAND_FAILED:unknown:INSTALL_UNKNOWN_ERROR$"):
            rehearsal.run_install([sys.executable, "secret-path", "secret-command"])

    def test_real_controlled_child_output(self):
        parent = Path(__file__).resolve().parent.parent / ".tmp/preflight-tests"
        parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as folder:
            child = Path(folder) / "install.py"
            for payload in ("DATABASE_CHECK\n", "DATABASE_CHECK\nsynthetic_secret"):
                child.write_text("import os,sys\nos.write(2," + repr(payload.encode()) + ")\nsys.exit(1)\n")
                captured = io.StringIO()
                with contextlib.redirect_stdout(captured), contextlib.redirect_stderr(captured):
                    with self.assertRaises(RuntimeError) as result:
                        rehearsal.run_install([sys.executable, str(child), "check"])
                self.assertNotIn("synthetic_secret", str(result.exception))
                self.assertEqual(captured.getvalue(), "")
                code = "DATABASE_CHECK" if payload == "DATABASE_CHECK\n" else "INSTALL_UNKNOWN_ERROR"
                self.assertEqual(str(result.exception), "INSTALL_SUBCOMMAND_FAILED:check:" + code)


class BaselineEvidenceTest(unittest.TestCase):
    def test_original_sha_passes_uri_as_database_and_discards_exact_error(self):
        base = "46f866c30bf0755d94956867029ecff5a0bc7bd6"
        cwd = Path(__file__).resolve().parent.parent
        try:
            original = subprocess.check_output(["git", "show", base + ":packaging/install.py"], cwd=cwd,
                                               stderr=subprocess.DEVNULL).decode()
        except subprocess.CalledProcessError:
            self.skipTest("offline checkout does not contain the historical baseline object")
        namespace = {"__name__": "baseline_install"}
        exec(compile(original, "baseline_install", "exec"), namespace)
        results = [subprocess.CompletedProcess([], 0, "psql (PostgreSQL) 18.1\n", ""),
                   subprocess.CompletedProcess([], 1, "", "synthetic backend rejection")]
        with patch.object(subprocess, "run", side_effect=results) as process:
            with self.assertRaisesRegex(namespace["Refused"], "^DATABASE_CHECK$"):
                namespace["sql"](CONFIG, "SELECT 1;")
        self.assertEqual(process.call_args.kwargs["env"]["PGDATABASE"], CONFIG["DATABASE_URL"])
        try:
            original = subprocess.check_output(["git", "show", base + ":packaging/ci_rehearsal.py"], cwd=cwd,
                                               stderr=subprocess.DEVNULL).decode()
        except subprocess.CalledProcessError:
            self.skipTest("offline checkout does not contain the historical baseline object")
        namespace = {"__name__": "baseline_rehearsal", "__file__": str(cwd / "packaging/ci_rehearsal.py")}
        exec(compile(original, "baseline_rehearsal", "exec"), namespace)
        with patch.object(subprocess, "run", return_value=subprocess.CompletedProcess([], 1, b"", b"DATABASE_CHECK\n")):
            with self.assertRaises(RuntimeError) as result:
                namespace["run"](["python3", "install.py", "migrate"])
        self.assertNotIn("DATABASE_CHECK", str(result.exception))
