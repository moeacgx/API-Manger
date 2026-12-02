"""本机仅执行无数据库的归档、配置和 schema 决策回归。"""

import copy
import json
import os
from pathlib import Path
import tempfile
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
