"""本机仅执行无数据库的归档、配置和 schema 决策回归。"""

import copy
from contextlib import ExitStack, redirect_stdout, redirect_stderr
import json
import hashlib
import io
import os
from pathlib import Path
import tempfile
import stat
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
                         "version": "0.1.0", "application_sha": install.LEGACY_SHA, "recipe_sha": "b" * 40,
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


class KnowledgeInstallationTest(unittest.TestCase):
    def setUp(self):
        self.root = Path(__file__).resolve().parent
        self.config = json.loads((self.root / "config.example.json").read_text(encoding="utf-8"))
        self.config.pop("operations_knowledge_mode", None)
        self.flag = "API_MANGER_OPS_KNOWLEDGE_MODE"

    def test_exact_modes_and_fixed_refusal(self):
        for extra in ({}, {"operations_knowledge_mode": "off"}, {"operations_knowledge_mode": "read_only"}):
            config = {**self.config, **extra}
            self.assertEqual(install._configuration_fields(config), config)
        for value in (None, True, False, 0, 1, [], {}, "", "OFF", "read_only ", " read_only", "human_commands", "true", "read_only\n"):
            with self.subTest(value=value), self.assertRaisesRegex(install.Refused, "^CONFIG_OPS_KNOWLEDGE_MODE$"):
                install._configuration_fields({**self.config, "operations_knowledge_mode": value})
        self.assertIn("CONFIG_OPS_KNOWLEDGE_MODE", install.ERROR_CODES)

    def test_host_is_never_inherited_and_options_are_independent(self):
        for host in ("off", "read_only", "human_commands", "invalid"):
            with patch.dict(os.environ, {self.flag: host}):
                for mode in (None, "off", "read_only"):
                    for consultation in (False, True):
                        for pat in (False, True):
                            config = {**self.config, "operations_consultation_enabled": consultation}
                            if mode is not None:
                                config["operations_knowledge_mode"] = mode
                            if pat:
                                config["upstream_pat_keys_file"] = str(self.root / "only-a-test-path")
                            for role in (None, "api", "worker", "check", "migrate", "init-admin", "psql", "verify", "version"):
                                env = install.environment(config, self.root, role)
                                self.assertEqual(env.get(self.flag), "read_only" if role == "api" and mode == "read_only" else None)
                                self.assertEqual(env.get("API_MANGER_OPS_CONSULTATION_ENABLED"), "true" if role == "api" and consultation else None)
                                self.assertEqual("API_MANGER_UPSTREAM_PAT_KEYS_FILE" in env, role == "api" and pat)
                self.assertNotIn(self.flag, install.client_environment())
                self.assertEqual(os.environ[self.flag], host)

    def test_human_commands_cannot_silently_downgrade_for_any_role(self):
        for role in (None, "api", "worker", "check", "migrate", "init-admin", "psql"):
            with self.subTest(role=role), self.assertRaisesRegex(install.Refused, "^CONFIG_OPS_KNOWLEDGE_MODE$"):
                install.environment({**self.config, "operations_knowledge_mode": "human_commands"}, self.root, role)

    def test_example_is_explicitly_off(self):
        example = json.loads((self.root / "config.example.json").read_text(encoding="utf-8"))
        self.assertEqual(example["operations_knowledge_mode"], "off")


class ConsultationInstallationTest(unittest.TestCase):
    def setUp(self):
        self.root = Path(__file__).resolve().parent
        self.config = json.loads((self.root / "config.example.json").read_text(encoding="utf-8"))
        self.config.pop("operations_consultation_enabled", None)
        self.config.pop("operations_knowledge_mode", None)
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
                config = {**self.config, "operations_consultation_enabled": True,
                          "operations_knowledge_mode": "read_only",
                          "upstream_pat_keys_file": str(self.root / "only-a-synthetic-path")}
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
                    self.assertNotIn("API_MANGER_OPS_KNOWLEDGE_MODE", run.call_args.kwargs["env"])
                    self.assertNotIn("API_MANGER_UPSTREAM_PAT_KEYS_FILE", run.call_args.kwargs["env"])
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
                    self.assertEqual(env["API_MANGER_OPS_KNOWLEDGE_MODE"], "read_only")
                    self.assertEqual(env["API_MANGER_UPSTREAM_PAT_KEYS_FILE"], config["upstream_pat_keys_file"])
                else:
                    self.assertNotIn(self.flag, env)
                    self.assertNotIn("API_MANGER_OPS_KNOWLEDGE_MODE", env)
                    self.assertNotIn("API_MANGER_UPSTREAM_PAT_KEYS_FILE", env)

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


class ReadFeaturesInstallationTest(unittest.TestCase):
    flags = {'finance_read_enabled': 'API_MANGER_FINANCE_READ_ENABLED',
             'traffic_history_enabled': 'API_MANGER_TRAFFIC_HISTORY_ENABLED'}

    def setUp(self):
        self.root = Path(__file__).resolve().parent
        self.config = json.loads((self.root / 'config.example.json').read_text(encoding='utf-8'))

    def variants(self):
        yield dict(self.config)
        for finance in (False, True):
            for traffic in (False, True):
                yield {**self.config, 'finance_read_enabled': finance, 'traffic_history_enabled': traffic}
        for key in self.flags:
            yield {**self.config, key: False}
            yield {**self.config, key: True}

    def test_optional_independent_booleans_and_all_four_combinations(self):
        for config in self.variants():
            with self.subTest(enabled=[key for key in self.flags if config.get(key)]):
                self.assertEqual(install._configuration_fields(config), config)
                env = install.environment(config, self.root, 'api')
                for key, flag in self.flags.items():
                    self.assertEqual(env.get(flag), 'true' if config.get(key) is True else None)
        for key in self.flags:
            for value in (0, 1, -1, 0.0, 1.0, 'true', 'false', '', None, [], {}):
                with self.subTest(key=key, value=value), self.assertRaisesRegex(install.Refused, '^CONFIG_TYPES$'):
                    install._configuration_fields({**self.config, key: value})

    def test_unknown_fields_and_required_fields_stay_rejected(self):
        for key in (*self.flags.values(), 'finance_write_enabled', 'traffic_collector_enabled'):
            with self.subTest(key=key), self.assertRaisesRegex(install.Refused, '^CONFIG_KEYS$'):
                install._configuration_fields({**self.config, key: True})
        for key in ('DATABASE_URL','dedicated_database','HTTP_ADDR','AUTH_ORIGIN','state_directory','isolated_loopback'):
            config = {**self.config, 'finance_read_enabled': True, 'traffic_history_enabled': True}
            del config[key]
            with self.subTest(key=key), self.assertRaisesRegex(install.Refused, '^CONFIG_KEYS$'):
                install._configuration_fields(config)

    def test_host_pollution_and_every_other_role_stay_isolated(self):
        for host in ('true', 'false', 'invalid'):
            with patch.dict(os.environ, {flag: host for flag in self.flags.values()}):
                for config in self.variants():
                    for role in (None,'api','worker','check','migrate','init-admin','psql','verify','version'):
                        env = install.environment(config, self.root, role)
                        for key, flag in self.flags.items():
                            self.assertEqual(env.get(flag), 'true' if role == 'api' and config.get(key) is True else None)
                    for flag in self.flags.values():
                        self.assertNotIn(flag, install.client_environment())
                        self.assertEqual(os.environ[flag], host)

    def main_call(self, command, config, package_format, *, package=None, bad_integrity=False):
        events = []
        root = package.root if package is not None else self.root
        verified = install.verify
        def verify(path):
            events.append('verify')
            if bad_integrity:
                raise install.Refused('PKG_HASH')
            return verified(path) if package is not None else {'format': package_format}
        def configuration(path, checked_root):
            self.assertEqual(checked_root, root)
            events.append('configuration')
            return install._configuration_fields(config)
        with ExitStack() as stack:
            stack.enter_context(patch.object(install, '__file__', str(root / 'install.py')))
            stack.enter_context(patch.object(install, 'verify', side_effect=verify))
            stack.enter_context(patch.object(install, 'configuration', side_effect=configuration))
            schema = stack.enter_context(patch.object(install, 'schema', side_effect=lambda *a, **k: events.append('schema')))
            sql = stack.enter_context(patch.object(install, 'sql'))
            stack.enter_context(patch.object(install.sys, 'argv', ['install.py',command,'--config','unused.json']))
            stack.enter_context(patch.object(install.sys, 'platform', 'linux'))
            stack.enter_context(patch.object(install.os, 'uname', return_value=SimpleNamespace(machine='x86_64'), create=True))
            stack.enter_context(patch.object(install.os, 'geteuid', return_value=1000, create=True))
            read_text = Path.read_text
            def read(path, *args, **kwargs):
                if str(path) == str(Path('/etc/os-release')):
                    return 'ID=ubuntu\nVERSION_ID="24.04"\n'
                return read_text(path, *args, **kwargs)
            stack.enter_context(patch.object(install.Path, 'read_text', new=read))
            stack.enter_context(patch.object(install.sys.stdin, 'isatty', return_value=True))
            stack.enter_context(patch.object(install.sys.stderr, 'isatty', return_value=True))
            chdir = stack.enter_context(patch.object(install.os, 'chdir'))
            execute = stack.enter_context(patch.object(install.os, 'execve', side_effect=lambda *a: events.append('exec')))
            run = stack.enter_context(patch.object(install.subprocess, 'run', return_value=SimpleNamespace(returncode=0)))
            output = io.StringIO()
            stack.enter_context(redirect_stdout(output))
            stack.enter_context(redirect_stderr(output))
            stack.enter_context(patch.object(output, 'isatty', return_value=True))
            error = None
            try:
                install.main()
            except install.Refused as caught:
                error = str(caught)
            if error:
                schema.assert_not_called()
                sql.assert_not_called()
                execute.assert_not_called()
                run.assert_not_called()
                chdir.assert_not_called()
                self.assertEqual(output.getvalue(), '')
            else:
                schema.assert_any_call(config, root, complete=command != 'migrate')
                sql.assert_not_called()
                if command == 'check':
                    execute.assert_not_called()
                    run.assert_not_called()
                    chdir.assert_not_called()
                elif command == 'migrate':
                    execute.assert_not_called()
                    run.assert_called_once()
                    self.assertEqual(run.call_args.args[0][-1], '--migrate')
                    self.assertFalse(set(self.flags.values()) & run.call_args.kwargs['env'].keys())
                    schema.assert_called_with(config, root, complete=True)
                    chdir.assert_not_called()
                else:
                    run.assert_not_called()
                    execute.assert_called_once()
                    binary, args, env = execute.call_args.args
                    self.assertEqual(binary.name, 'worker' if command == 'worker' else 'api-server')
                    self.assertEqual(args[1:], ['--init-admin'] if command == 'init-admin' else [])
                    chdir.assert_called_once_with(config['state_directory'])
                    for key, flag in self.flags.items():
                        self.assertEqual(env.get(flag), 'true' if command == 'api' and config.get(key) is True else None)
            return events, error

    def test_main_candidate_all_combinations_only_api_injects(self):
        with patch.dict(os.environ, {flag: 'true' for flag in self.flags.values()}):
            for config in self.variants():
                for command in ('api','worker','check','migrate','init-admin'):
                    with self.subTest(command=command, config_fields=sorted(config)):
                        events, error = self.main_call(command, config, 2)
                        self.assertIsNone(error)
                        self.assertEqual(events[:3], ['verify','configuration','schema'])

    def test_legacy_true_refuses_after_manifest_with_zero_database_and_execution(self):
        code = 'CONFIG_READ_FEATURES_FORMAT'
        for config in self.variants():
            enabled = any(config.get(key) is True for key in self.flags)
            for command in ('api','worker','check','migrate','init-admin'):
                with self.subTest(command=command, enabled=enabled):
                    events, error = self.main_call(command, config, 1)
                    if enabled:
                        self.assertEqual(error, code)
                        self.assertEqual(events, ['verify','configuration'])
                    else:
                        self.assertIsNone(error)
        self.assertIn(code, install.ERROR_CODES)

    def test_real_legacy_manifest_is_verified_before_format_refusal(self):
        # 普通临时文件封装的散列清单；不构建或运行二进制，不使用数据库。
        package = PackageTest()
        package.setUp()
        self.addCleanup(package.doCleanups)
        config = {**self.config, 'finance_read_enabled': True}
        events, error = self.main_call('api', config, 1, package=package)
        self.assertEqual((events, error), (['verify','configuration'], 'CONFIG_READ_FEATURES_FORMAT'))
        (package.root / 'web/index.html').write_text('changed')
        events, error = self.main_call('api', config, 1, package=package)
        self.assertEqual((events, error), (['verify'], 'PKG_HASH'))

    def test_invalid_config_types_and_bad_integrity_stop_before_database(self):
        for key in self.flags:
            events, error = self.main_call('api', {**self.config,key:1}, 2)
            self.assertEqual((events,error), (['verify','configuration'],'CONFIG_TYPES'))
        events, error = self.main_call('api', {**self.config,'finance_read_enabled':True}, 2, bad_integrity=True)
        self.assertEqual((events,error), (['verify'],'PKG_HASH'))

    def test_verify_and_version_keep_manifest_only_path_even_if_config_option_present(self):
        manifest = {'format':1,'version':'0.1.0','application_sha':install.LEGACY_SHA,
                    'recipe_sha':'b'*40,'target':'x86_64-unknown-linux-gnu'}
        for command in ('verify','version'):
            with ExitStack() as stack:
                stack.enter_context(patch.object(install, 'verify', return_value=manifest))
                stack.enter_context(patch.object(install.sys, 'argv', ['install.py',command,'--config','unused.json']))
                config = stack.enter_context(patch.object(install, 'configuration'))
                schema = stack.enter_context(patch.object(install, 'schema'))
                execute = stack.enter_context(patch.object(install.os, 'execve'))
                run = stack.enter_context(patch.object(install.subprocess, 'run'))
                output = io.StringIO()
                stack.enter_context(redirect_stdout(output))
                install.main()
                self.assertEqual(json.loads(output.getvalue()), {key:manifest[key] for key in
                                 ('version','application_sha','recipe_sha','target')})
                for unused in (config,schema,execute,run):
                    unused.assert_not_called()

    def test_psql_client_and_query_never_receive_either_flag(self):
        replies = [SimpleNamespace(returncode=0, stdout='psql (PostgreSQL) 18.1\n'),
                   SimpleNamespace(returncode=0, stdout='1\n')]
        config = {**self.config, 'finance_read_enabled':True, 'traffic_history_enabled':True}
        with patch.dict(os.environ, {flag:'true' for flag in self.flags.values()}), \
             patch.object(install, 'connection_fields', return_value={}), \
             patch.object(install.subprocess, 'run', side_effect=replies) as run:
            self.assertEqual(install.sql(config, 'SELECT 1'), '1')
        self.assertEqual(run.call_count, 2)
        for call in run.call_args_list:
            self.assertFalse(set(self.flags.values()) & call.kwargs['env'].keys())

    def test_existing_options_keep_role_boundaries_with_read_features(self):
        for finance in (False,True):
            for traffic in (False,True):
                for knowledge in ('off','read_only'):
                    for consultation in (False,True):
                        for pat in (False,True):
                            for model_test in (False,True):
                                config = {**self.config,'finance_read_enabled':finance,'traffic_history_enabled':traffic,
                                          'operations_knowledge_mode':knowledge,'operations_consultation_enabled':consultation}
                                if pat:
                                    config['upstream_pat_keys_file'] = str(self.root.parent / 'test-pat-path')
                                if model_test:
                                    config['model_test_registrations_file'] = str(self.root.parent / 'test-registration-path')
                                    config['model_test_keys_file'] = str(self.root.parent / 'test-model-key-path')
                                self.assertEqual(install._configuration_fields(config),config)
                                for role in ('api','worker','migrate','init-admin','check'):
                                    env = install.environment(config,self.root,role)
                                    for key, flag in self.flags.items():
                                        self.assertEqual(env.get(flag),'true' if role=='api' and config[key] else None)
                                    self.assertEqual(env.get('API_MANGER_OPS_KNOWLEDGE_MODE'), 'read_only' if role=='api' and knowledge=='read_only' else None)
                                    self.assertEqual(env.get('API_MANGER_OPS_CONSULTATION_ENABLED'),'true' if role=='api' and consultation else None)
                                    self.assertEqual('API_MANGER_UPSTREAM_PAT_KEYS_FILE' in env, role=='api' and pat)
                                    self.assertEqual('API_MANGER_MODEL_TEST_REGISTRATIONS_FILE' in env, role=='worker' and model_test)
                                    self.assertEqual('API_MANGER_MODEL_TEST_KEYS_FILE' in env, role=='worker' and model_test)

    def test_example_bytes_unchanged_and_no_new_default_keys(self):
        content = (self.root / 'config.example.json').read_bytes()
        # 固定父树中的原始示例字节；本片不编辑示例或添加默认开启值。
        self.assertEqual(hashlib.sha256(content.replace(b'\r\n',b'\n')).hexdigest(), 'b4feb6db472062b6c9fe03484f0cda9e7f2675e49d433c3d214022d0d734b2ab')
        self.assertFalse(set(self.flags) & json.loads(content).keys())


class UpstreamPatInstallationTest(unittest.TestCase):
    def setUp(self):
        parent = Path(__file__).resolve().parent.parent / ".tmp/pat-package-unit"
        parent.mkdir(parents=True, exist_ok=True)
        self.temp = tempfile.TemporaryDirectory(dir=parent)
        self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name)
        self.root = self.base / "package"
        self.root.mkdir()
        (self.root / "inside.keys").write_text("test-only", encoding="utf-8")
        self.path = self.base / "synthetic.keys"
        self.path.write_text("synthetic-never-read-by-installer", encoding="utf-8")
        self.config = json.loads((Path(__file__).parent / "config.example.json").read_text(encoding="utf-8"))
        self.config.update(DATABASE_URL="postgres://owner:offline@127.0.0.1/api_manger",
                           AUTH_ORIGIN="https://admin.test")
        self.flag = "API_MANGER_UPSTREAM_PAT_KEYS_FILE"

    def test_exact_optional_path_and_default(self):
        with patch.object(install, "_upstream_pat_file") as probe:
            self.assertEqual(install._configuration_fields(self.config), self.config)
            probe.assert_not_called()
        for value in (None, "", False, 1, [], {}, "relative", "a" * 4097,
                      str(self.path) + "\n", str(self.path) + "\0", "\ud800",
                      str(self.base / ".." / "keys")):
            with self.subTest(value_type=type(value).__name__), self.assertRaisesRegex(
                    install.Refused, "^CONFIG_UPSTREAM_PAT$"):
                install._configuration_fields({**self.config, "upstream_pat_keys_file": value})
        prefix = str(self.base.anchor)
        boundary = prefix + "a" * (4096 - len(prefix.encode("utf-8")))
        self.assertTrue(install._upstream_pat_path(boundary).is_absolute())
        with self.assertRaisesRegex(install.Refused, "^CONFIG_UPSTREAM_PAT$"):
            install._upstream_pat_path(boundary + "a")
        good = {**self.config, "upstream_pat_keys_file": str(self.path)}
        self.assertEqual(install._configuration_fields(good), good)
        for field in ("CREDENTIAL_STORE_KEYS", "CREDENTIAL_STORE_KEYS_FILE", self.flag):
            with self.assertRaisesRegex(install.Refused, "^CONFIG_KEYS$"):
                install._configuration_fields({**self.config, field: "forbidden"})
        self.assertNotIn("upstream_pat_keys_file", self.config)

    def test_host_pollution_and_api_only_whitelist(self):
        forbidden = {self.flag: "host-path", "CREDENTIAL_STORE_KEYS": "host-secret",
                     "CREDENTIAL_STORE_KEYS_FILE": "host-file"}
        with patch.dict(os.environ, forbidden):
            for enabled in (False, True):
                config = dict(self.config)
                if enabled:
                    config["upstream_pat_keys_file"] = str(self.path)
                for command in (None, "api", "worker", "check", "migrate", "init-admin", "psql", "verify", "version"):
                    env = install.environment(config, self.root, command)
                    self.assertNotIn("CREDENTIAL_STORE_KEYS", env)
                    self.assertNotIn("CREDENTIAL_STORE_KEYS_FILE", env)
                    if enabled and command == "api":
                        self.assertEqual(env[self.flag], str(self.path))
                    else:
                        self.assertNotIn(self.flag, env)
            for env in (install.client_environment(), install.connection_environment(self.config)):
                for name in forbidden:
                    self.assertNotIn(name, env)
            for name, value in forbidden.items():
                self.assertEqual(os.environ[name], value)

    def metadata_check(self, *, target=None, mode=stat.S_IFREG | 0o600,
                       owner=1000, size=72, parent_mode=stat.S_IFDIR | 0o755,
                       parent_owner=0, readable=True, failure=None):
        # 执行正式 Linux 判断分支；此处仅合成元数据，不声称 Windows ACL 已验证。
        target = target or self.path
        def info(path):
            if failure:
                raise failure
            if path == target:
                return SimpleNamespace(st_mode=mode, st_uid=owner, st_size=size)
            return SimpleNamespace(st_mode=parent_mode, st_uid=parent_owner)
        with patch.object(install.sys, "platform", "linux"), \
                patch.object(install.os, "geteuid", return_value=1000, create=True), \
                patch.object(install.Path, "lstat", new=info), \
                patch.object(install.os, "access", return_value=readable), \
                patch.object(install.Path, "open", side_effect=AssertionError("不得读取密钥正文")):
            install._upstream_pat_file(str(target), self.root)

    def test_formal_linux_metadata_policy_and_no_content_reads(self):
        self.metadata_check()
        self.metadata_check(mode=stat.S_IFREG | 0o400)
        self.metadata_check(parent_owner=1000, parent_mode=stat.S_IFDIR | 0o700)
        for options in ({"mode": stat.S_IFREG | 0o644}, {"mode": stat.S_IFREG | 0o200},
                        {"mode": stat.S_IFDIR | 0o700}, {"mode": stat.S_IFLNK | 0o600},
                        {"mode": stat.S_IFIFO | 0o600}, {"owner": 0}, {"owner": 2000},
                        {"size": 4097}, {"parent_owner": 2000},
                        {"parent_mode": stat.S_IFDIR | 0o777},
                        {"parent_mode": stat.S_IFDIR | 0o1777},
                        {"parent_mode": stat.S_IFLNK | 0o755}, {"readable": False},
                        {"failure": OSError("sensitive-path")}, {"target": self.root / "inside.keys"}):
            with self.subTest(options=list(options)), self.assertRaisesRegex(
                    install.Refused, "^CONFIG_UPSTREAM_PAT$"):
                self.metadata_check(**options)

    @unittest.skipUnless(os.name == "posix", "本机 Windows 未执行 Linux chmod/符号链接证明")
    def test_real_links_and_relaxed_modes_are_refused(self):
        link = self.base / "link"
        link.symlink_to(self.path)
        with self.assertRaisesRegex(install.Refused, "^CONFIG_UPSTREAM_PAT$"):
            install._upstream_pat_file(str(link), self.root)
        self.path.chmod(0o644)
        with self.assertRaisesRegex(install.Refused, "^CONFIG_UPSTREAM_PAT$"):
            install._upstream_pat_file(str(self.path), self.root)

    def test_configuration_runs_pat_check_after_existing_file_gate(self):
        # 只替换既有配置文件的读取门禁，观察新增校验与配置字段精确传递。
        config_path = self.base / "installation.json"
        state = self.base / "state"
        state.mkdir()
        config = {**self.config, "state_directory": str(state),
                  "upstream_pat_keys_file": str(self.path)}
        config_path.write_text(json.dumps(config), encoding="utf-8")
        actual_stat = Path.stat
        def info(path, *args, **kwargs):
            original = actual_stat(path, *args, **kwargs)
            if path in (config_path, state):
                return SimpleNamespace(st_mode=(stat.S_IFREG if path == config_path else stat.S_IFDIR) | 0o700,
                                       st_uid=1000)
            return original
        with patch.object(install.os, "getuid", return_value=1000, create=True), \
                patch.object(install.Path, "stat", new=info), \
                patch.object(install, "_upstream_pat_file") as check:
            self.assertEqual(install.configuration(config_path, self.root), config)
            check.assert_called_once_with(str(self.path), self.root)


class ModelTestInstallationTest(unittest.TestCase):
    def setUp(self):
        self.root = Path(__file__).resolve().parent
        self.config = json.loads((self.root / "config.example.json").read_text(encoding="utf-8"))
        self.registration = str(self.root.parent / "synthetic-registration.json")
        self.keys = str(self.root.parent / "synthetic-keyring")
        self.enabled = {**self.config, "model_test_registrations_file": self.registration,
                        "model_test_keys_file": self.keys}
        self.flags = ("API_MANGER_MODEL_TEST_REGISTRATIONS_FILE", "API_MANGER_MODEL_TEST_KEYS_FILE")

    def test_paths_are_explicit_paired_normalized_and_not_in_example(self):
        self.assertIsNone(install._model_test_paths(self.config))
        self.assertEqual(install._configuration_fields(self.enabled), self.enabled)
        for name in ("model_test_registrations_file", "model_test_keys_file"):
            for value in (None, "", False, 1, [], {}, "relative", "a" * 4097,
                          str(self.root / ".." / "secret"), self.keys + "\n", "\ud800"):
                with self.subTest(name=name, value_type=type(value).__name__), self.assertRaisesRegex(
                        install.Refused, "^CONFIG_MODEL_TEST$"):
                    install._configuration_fields({**self.enabled, name: value})
            partial = dict(self.enabled)
            del partial[name]
            with self.assertRaisesRegex(install.Refused, "^CONFIG_MODEL_TEST$"):
                install._configuration_fields(partial)
        with self.assertRaisesRegex(install.Refused, "^CONFIG_MODEL_TEST$"):
            install._configuration_fields({**self.enabled, "model_test_keys_file": self.registration})
        for name in (*self.flags, "CREDENTIAL_STORE_KEYS", "CREDENTIAL_STORE_KEYS_FILE", "model_test_endpoint"):
            with self.assertRaisesRegex(install.Refused, "^CONFIG_KEYS$"):
                install._configuration_fields({**self.config, name: "synthetic"})

    def test_worker_only_paths_no_api_or_inherited_secrets(self):
        polluted = {name: "synthetic-host-value" for name in
                    (*self.flags, "CREDENTIAL_STORE_KEYS", "CREDENTIAL_STORE_KEYS_FILE")}
        with patch.dict(os.environ, polluted), patch.object(install.Path, "open", side_effect=AssertionError("禁止读取正文")):
            for config in (self.config, self.enabled):
                for command in (None, "api", "worker", "check", "migrate", "init-admin", "verify", "version"):
                    env = install.environment(config, self.root, command)
                    self.assertNotIn("CREDENTIAL_STORE_KEYS", env)
                    self.assertNotIn("CREDENTIAL_STORE_KEYS_FILE", env)
                    if config is self.enabled and command == "worker":
                        self.assertEqual(env[self.flags[0]], self.registration)
                        self.assertEqual(env[self.flags[1]], self.keys)
                    else:
                        for flag in self.flags:
                            self.assertNotIn(flag, env)

    def metadata_check(self, *, mode=stat.S_IFREG | 0o600, owner=1000, size=72,
                       links=1, parent_mode=stat.S_IFDIR | 0o755, parent_owner=0,
                       failure=False, inside=False, maximum=4096):
        from pathlib import PurePosixPath
        target = PurePosixPath("/private/registration")
        root = SimpleNamespace(resolve=lambda **kwargs: PurePosixPath("/private" if inside else "/package"))
        def info(fd):
            if fd == 12:
                return SimpleNamespace(st_mode=mode, st_uid=owner, st_size=size, st_nlink=links)
            return SimpleNamespace(st_mode=parent_mode, st_uid=parent_owner)
        with ExitStack() as stack:
            stack.enter_context(patch.object(install.sys, "platform", "linux"))
            stack.enter_context(patch.object(install.os, "geteuid", return_value=1000, create=True))
            for flag, value in (("O_DIRECTORY", 0x10000), ("O_NOFOLLOW", 0x20000), ("O_NONBLOCK", 0x800)):
                stack.enter_context(patch.object(install.os, flag, value, create=True))
            opened = stack.enter_context(patch.object(install.os, "open", side_effect=OSError("private") if failure else [10, 11, 12]))
            stack.enter_context(patch.object(install.os, "fstat", side_effect=info))
            closed = stack.enter_context(patch.object(install.os, "close"))
            stack.enter_context(patch.object(install.os, "read", side_effect=AssertionError("禁止读取正文")))
            install._model_test_file(target, root, maximum)
            self.assertEqual(opened.call_args_list[-1].kwargs, {"dir_fd": 11})
            self.assertEqual({call.args[0] for call in closed.call_args_list}, {10, 11, 12})

    def test_actual_opened_metadata_contract_without_reading_content(self):
        self.metadata_check()
        self.metadata_check(mode=stat.S_IFREG | 0o400)
        self.metadata_check(size=65536, maximum=65536, parent_mode=stat.S_IFDIR | 0o700, parent_owner=1000)
        for options in ({"mode": stat.S_IFREG | 0o644}, {"mode": stat.S_IFREG | 0o620},
                        {"mode": stat.S_IFREG | 0o200}, {"mode": stat.S_IFDIR | 0o600},
                        {"mode": stat.S_IFLNK | 0o600}, {"mode": stat.S_IFIFO | 0o600},
                        {"owner": 0}, {"size": 0}, {"size": 4097}, {"links": 2},
                        {"parent_owner": 2000}, {"parent_mode": stat.S_IFDIR | 0o777},
                        {"parent_mode": stat.S_IFLNK | 0o755}, {"failure": True}, {"inside": True}):
            with self.subTest(options=options), self.assertRaisesRegex(install.Refused, "^CONFIG_MODEL_TEST$"):
                self.metadata_check(**options)

    def test_unsupported_platform_refuses_before_open(self):
        with patch.object(install.sys, "platform", "win32"), \
                patch.object(install.os, "open", side_effect=AssertionError("拒绝前不得打开")), \
                self.assertRaisesRegex(install.Refused, "^CONFIG_MODEL_TEST$"):
            install._model_test_file(Path(self.keys), self.root, 4096)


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
