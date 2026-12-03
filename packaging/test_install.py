"""本机仅执行无数据库的归档、配置和 schema 决策回归。"""

import copy
from contextlib import ExitStack
import json
import os
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import install


class PackageTest(unittest.TestCase):
    def setUp(self):
        parent = Path(__file__).resolve().parent.parent / ".tmp/package-unit"
        parent.mkdir(parents=True, exist_ok=True)
        self.temp = tempfile.TemporaryDirectory(dir=parent)
        self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name)
        self.root = self.base / "package"
        self.root.mkdir()
        files = ["bin/api-server", "bin/worker", "install.py", "config.example.json",
                 "INSTALL.md", "UPGRADE.md", "MIGRATIONS.json", "web/index.html", "web/assets/main-A1.js"]
        for name in files:
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("synthetic package content", encoding="utf-8")
        self.manifest = {"format": 1, "target": "x86_64-unknown-linux-gnu",
                         "version": "0.1.0", "application_sha": "a" * 40, "recipe_sha": "b" * 40,
                         "files": {name: install.digest(self.root / name) for name in files}}
        self.seal()

    def seal(self):
        (self.root / "manifest.json").write_text(json.dumps(self.manifest))
        hashes = {**self.manifest["files"], "manifest.json": install.digest(self.root / "manifest.json")}
        (self.root / "SHA256SUMS").write_text("".join(f"{value}  {name}\n" for name, value in hashes.items()))

    def test_exact_package_and_distinct_source_recipe_identities(self):
        self.assertEqual(install.verify(self.root), self.manifest)

    def test_modified_file_is_rejected(self):
        (self.root / "web/index.html").write_text("modified")
        with self.assertRaisesRegex(install.Refused, "PKG_HASH"):
            install.verify(self.root)

    def test_missing_binary_is_rejected(self):
        (self.root / "bin/worker").unlink()
        with self.assertRaisesRegex(install.Refused, "PKG_FILES"):
            install.verify(self.root)

    def test_development_files_rejected_even_when_listed(self):
        for name in (".env", "m2-seed", "bin/m2-seed", "bin/isolated-fixture", "dump.sql",
                     "Cargo.toml", "src/main.rs", "web/assets/app.js.map", "web/assets/.env", "trace.zip"):
            with self.subTest(name=name):
                self.assertFalse(install.allowed(name))
        extra = self.root / "bin/m2-seed"
        extra.write_text("fixture")
        self.manifest["files"]["bin/m2-seed"] = install.digest(extra)
        self.seal()
        with self.assertRaisesRegex(install.Refused, "PKG_ALLOWLIST"):
            install.verify(self.root)

    def test_unknown_file_and_directory_rejected(self):
        extra = self.root / "database"
        extra.mkdir()
        with self.assertRaisesRegex(install.Refused, "PKG_DIR"):
            install.verify(self.root)

    def test_checksum_manifest_is_checked(self):
        sums = self.root / "SHA256SUMS"
        sums.write_text(sums.read_text() + "0" * 64 + "  manifest.json\n")
        with self.assertRaisesRegex(install.Refused, "PKG_DUPLICATE"):
            install.verify(self.root)

    @unittest.skipUnless(os.name == "posix", "Windows 默认无符号链接权限")
    def test_symlink_rejected(self):
        path = self.root / "bin/worker"
        path.unlink()
        path.symlink_to(self.root / "bin/api-server")
        with self.assertRaisesRegex(install.Refused, "PKG_LINK"):
            install.verify(self.root)

    def test_environment_does_not_inherit_development_access(self):
        config = {"DATABASE_URL": "synthetic", "HTTP_ADDR": "127.0.0.1:8080",
                  "AUTH_ORIGIN": "https://admin.test", "isolated_loopback": False}
        with patch.dict(os.environ, {"API_MANGER_ADMIN_TOKEN": "forbidden", "M2_ISOLATED_FIXTURE": "1",
                                     "PGOPTIONS": "forbidden", "AUTH_INSECURE_LOOPBACK": "1"}):
            env = install.environment(config, self.root)
        for name in ("API_MANGER_ADMIN_TOKEN", "M2_ISOLATED_FIXTURE", "PGOPTIONS", "AUTH_INSECURE_LOOPBACK"):
            self.assertNotIn(name, env)
        self.assertEqual(env["ADMIN_WEB_ROOT"], str(self.root / "web"))

    @unittest.skipUnless(os.name == "posix", "运行配置只支持 Linux 的权限检查")
    def test_configuration_fails_closed(self):
        directory = self.base / "data"
        directory.mkdir(mode=0o700)
        path = self.base / "config.json"
        good = {"DATABASE_URL": "postgres://owner:synthetic@127.0.0.1/package_test",
                "dedicated_database": "package_test", "HTTP_ADDR": "127.0.0.1:8080",
                "AUTH_ORIGIN": "https://admin.test", "isolated_loopback": False,
                "state_directory": str(directory)}
        path.write_text(json.dumps(good))
        path.chmod(0o600)
        self.assertEqual(install.configuration(path, self.root), good)
        failures = [("AUTH_ORIGIN", "http://admin.test"), ("AUTH_ORIGIN", "https://admin.test/"),
                    ("DATABASE_URL", "postgres://owner:synthetic@remote.test/package_test"),
                    ("DATABASE_URL", good["DATABASE_URL"] + "?host=remote.test"),
                    ("dedicated_database", "postgres"), ("HTTP_ADDR", "0.0.0.0:8080"),
                    ("state_directory", str(self.root))]
        for key, value in failures:
            with self.subTest(key=key, value=value):
                bad = {**good, key: value}
                path.write_text(json.dumps(bad))
                with self.assertRaises(install.Refused):
                    install.configuration(path, self.root)
        path.write_text(json.dumps(good))
        path.chmod(0o644)
        with self.assertRaisesRegex(install.Refused, "CONFIG_PERMISSIONS"):
            install.configuration(path, self.root)


class ConsultationInstallationTest(unittest.TestCase):
    def setUp(self):
        self.root = Path(__file__).resolve().parent
        self.config = json.loads((self.root / "config.example.json").read_text(encoding="utf-8"))
        self.config.pop("operations_consultation_enabled", None)
        self.flag = "API_MANGER_OPS_CONSULTATION_ENABLED"

    def test_configuration_accepts_only_optional_boolean(self):
        for extra in ({}, {"operations_consultation_enabled": False},
                      {"operations_consultation_enabled": True}):
            with self.subTest(extra=extra):
                config = {**self.config, **extra}
                self.assertEqual(install._configuration_fields(config), config)
        for value in (0, 1, -1, 0.0, 1.0, "true", "false", "", None, [], {}):
            with self.subTest(value=value), self.assertRaisesRegex(install.Refused, "^CONFIG_TYPES$"):
                install._configuration_fields({**self.config, "operations_consultation_enabled": value})

    def test_configuration_keeps_required_fields_and_rejects_unknown_fields(self):
        for extra in ({"operations_consultation_url": "https://example.invalid"},
                      {"provider": "arbitrary"}, {"knowledge_write_enabled": True}):
            with self.subTest(extra=extra), self.assertRaisesRegex(install.Refused, "^CONFIG_KEYS$"):
                install._configuration_fields({**self.config, **extra})
        for key in self.config:
            config = dict(self.config)
            del config[key]
            with self.subTest(missing=key), self.assertRaisesRegex(install.Refused, "^CONFIG_KEYS$"):
                install._configuration_fields(config)

    def test_example_stays_explicitly_disabled(self):
        example = json.loads((self.root / "config.example.json").read_text(encoding="utf-8"))
        self.assertIs(example.get("operations_consultation_enabled"), False)

    def test_environment_never_inherits_flag_and_only_api_can_receive_true(self):
        for host in ("true", "false", "invalid"):
            with patch.dict(os.environ, {self.flag: host}):
                for enabled in (None, False, True):
                    config = dict(self.config)
                    if enabled is not None:
                        config["operations_consultation_enabled"] = enabled
                    for command in (None, "api", "worker", "check", "migrate", "init-admin", "psql"):
                        with self.subTest(host=host, enabled=enabled, command=command):
                            env = install.environment(config, self.root, command)
                            if enabled is True and command == "api":
                                self.assertEqual(env[self.flag], "true")
                            else:
                                self.assertNotIn(self.flag, env)
                    self.assertEqual(os.environ[self.flag], host)

    def test_main_passes_flag_only_to_api_process(self):
        for command in ("api", "worker", "check", "migrate", "init-admin"):
            with self.subTest(command=command), ExitStack() as stack:
                config = {**self.config, "operations_consultation_enabled": True}
                stack.enter_context(patch.dict(os.environ, {self.flag: "host-value"}))
                stack.enter_context(patch.object(install, "verify", return_value={}))
                stack.enter_context(patch.object(install, "configuration", return_value=config))
                schema = stack.enter_context(patch.object(install, "schema"))
                stack.enter_context(patch.object(install.sys, "argv",
                                               ["install.py", command, "--config", "unused.json"]))
                stack.enter_context(patch.object(install.sys, "platform", "linux"))
                stack.enter_context(patch.object(install.os, "uname",
                                               return_value=SimpleNamespace(machine="x86_64"), create=True))
                stack.enter_context(patch.object(install.os, "geteuid", return_value=1000, create=True))
                stack.enter_context(patch.object(install.Path, "read_text",
                                               return_value='ID=ubuntu\nVERSION_ID="24.04"\n'))
                stack.enter_context(patch.object(install.sys.stdin, "isatty", return_value=True))
                stack.enter_context(patch.object(install.sys.stderr, "isatty", return_value=True))
                change_directory = stack.enter_context(patch.object(install.os, "chdir"))
                execute = stack.enter_context(patch.object(install.os, "execve"))
                run = stack.enter_context(patch.object(install.subprocess, "run",
                                                     return_value=SimpleNamespace(returncode=0)))
                install.main()
                schema.assert_any_call(config, self.root, complete=command != "migrate")
                if command == "check":
                    execute.assert_not_called()
                    run.assert_not_called()
                    change_directory.assert_not_called()
                    continue
                if command == "migrate":
                    execute.assert_not_called()
                    run.assert_called_once()
                    self.assertEqual(run.call_args.args[0][-1], "--migrate")
                    self.assertNotIn(self.flag, run.call_args.kwargs["env"])
                    schema.assert_called_with(config, self.root, complete=True)
                    change_directory.assert_not_called()
                    continue
                run.assert_not_called()
                execute.assert_called_once()
                binary, args, env = execute.call_args.args
                self.assertEqual(binary.name, "worker" if command == "worker" else "api-server")
                self.assertEqual(args[1:], ["--init-admin"] if command == "init-admin" else [])
                change_directory.assert_called_once_with(config["state_directory"])
                if command == "api":
                    self.assertEqual(env[self.flag], "true")
                else:
                    self.assertNotIn(self.flag, env)

    def test_psql_version_and_query_do_not_receive_flag(self):
        # 只观察真实环境白名单；进程边界被拦截，不创建连接或测试口令。
        replies = [SimpleNamespace(returncode=0, stdout="psql (PostgreSQL) 18.1\n"),
                   SimpleNamespace(returncode=0, stdout="1\n")]
        with patch.dict(os.environ, {self.flag: "true"}), \
                patch.object(install, "connection_fields", return_value={}), \
                patch.object(install.subprocess, "run", side_effect=replies) as run:
            self.assertEqual(install.sql({}, "SELECT 1"), "1")
        self.assertEqual(run.call_count, 2)
        for call in run.call_args_list:
            self.assertNotIn(self.flag, call.kwargs["env"])


class SchemaTest(unittest.TestCase):
    def setUp(self):
        parent = Path(__file__).resolve().parent.parent / ".tmp/package-unit"
        parent.mkdir(parents=True, exist_ok=True)
        self.temp = tempfile.TemporaryDirectory(dir=parent)
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.metadata = {"tables": ["access_users"], "migrations": [
            {"version": 1, "sha384": "a" * 96}, {"version": 2, "sha384": "b" * 96}]}
        (self.root / "MIGRATIONS.json").write_text(json.dumps(self.metadata))
        self.facts = {"version": 180001, "database": "package_test", "safe_role": True,
                      "tables": ["_sqlx_migrations", "access_users"], "schemas": []}
        self.applied = [{"version": row["version"], "checksum": row["sha384"], "success": True}
                        for row in self.metadata["migrations"]]

    def check(self, complete=True):
        with patch.object(install, "sql", side_effect=[json.dumps(self.facts), json.dumps(self.applied)]):
            install.schema({"dedicated_database": "package_test"}, self.root, complete)

    def test_existing_complete_and_repeated_schema(self):
        self.check()
        self.check()

    def test_empty_database_only_allowed_for_explicit_migration(self):
        self.facts["tables"] = []
        self.check(False)
        with self.assertRaisesRegex(install.Refused, "SCHEMA_PENDING"):
            self.check()

    def test_prefix_migration_allowed_but_service_cannot_start(self):
        self.applied.pop()
        self.check(False)
        with self.assertRaisesRegex(install.Refused, "SCHEMA_PENDING"):
            self.check()

    def test_changed_failed_or_out_of_order_migration_rejected(self):
        original = copy.deepcopy(self.applied)
        for key, value in (("checksum", "c" * 96), ("success", False), ("version", 9)):
            self.applied = copy.deepcopy(original)
            self.applied[0][key] = value
            with self.subTest(key=key), self.assertRaisesRegex(install.Refused, "SCHEMA_DIVERGED"):
                self.check(False)

    def test_newer_database_rejected_for_old_package(self):
        self.applied.append({"version": 3, "checksum": "c" * 96, "success": True})
        with self.assertRaisesRegex(install.Refused, "SCHEMA_NEWER"):
            self.check(False)

    def test_foreign_tables_untracked_schema_and_wrong_identity_rejected(self):
        original = copy.deepcopy(self.facts)
        for key, value, code in (("tables", ["customer_data"], "DATABASE_FOREIGN_TABLES"),
                                 ("tables", ["access_users"], "SCHEMA_UNTRACKED"),
                                 ("safe_role", False, "DATABASE_IDENTITY"),
                                 ("version", 170000, "DATABASE_IDENTITY"),
                                 ("schemas", ["production"], "DATABASE_IDENTITY"),
                                 ("database", "production", "DATABASE_IDENTITY")):
            self.facts = {**original, key: value}
            with self.subTest(key=key, value=value), self.assertRaisesRegex(install.Refused, code):
                self.check(False)


if __name__ == "__main__":
    unittest.main()
