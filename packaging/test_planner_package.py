"""双包契约、固定源码选择及无数据库预演的离线回归。"""
import ast
import copy
from contextlib import redirect_stderr, redirect_stdout
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import build
import ci_rehearsal as rehearsal
import install
import test_install


class PlannerPackageTest(unittest.TestCase):
    setUp = test_install.PackageTest.setUp
    seal = test_install.PackageTest.seal

    def candidate(self):
        self.manifest.update(format=2, application_sha='a' * 40, recipe_sha='a' * 40)
        for name in install.PLANNER_FILES:
            (self.root / name).write_bytes(b'synthetic package member')
            self.manifest['files'][name] = install.digest(self.root / name)
        self.seal()

    def test_both_contracts_and_no_unlisted_members(self):
        install.verify(self.root)
        self.candidate()
        install.verify(self.root)
        (self.root / 'bin/echo').write_text('echo')
        with self.assertRaisesRegex(install.Refused, 'PKG_ALLOWLIST'):
            install.verify(self.root)

    def test_candidate_cannot_claim_old_contract(self):
        self.manifest['application_sha'] = 'a' * 40
        self.seal()
        with self.assertRaisesRegex(install.Refused, 'PKG_CONTRACT'):
            install.verify(self.root)

    def test_old_cannot_claim_candidate_or_mix_planner(self):
        self.candidate()
        self.manifest['application_sha'] = install.LEGACY_SHA
        self.seal()
        with self.assertRaisesRegex(install.Refused, 'PKG_CONTRACT'):
            install.verify(self.root)
        self.manifest['format'] = 1
        self.seal()
        with self.assertRaisesRegex(install.Refused, 'PKG_CONTRACT'):
            install.verify(self.root)

    def test_candidate_requires_each_member_even_after_resealing(self):
        self.candidate()
        for name in install.PLANNER_FILES:
            data = (self.root / name).read_bytes()
            (self.root / name).unlink()
            digest = self.manifest['files'].pop(name)
            self.seal()
            with self.assertRaisesRegex(install.Refused, 'PKG_REQUIRED'):
                install.verify(self.root)
            (self.root / name).write_bytes(data)
            self.manifest['files'][name] = digest
            self.seal()

    def test_planner_and_guide_checksums_are_mandatory(self):
        self.candidate()
        for name in install.PLANNER_FILES:
            data = (self.root / name).read_bytes()
            (self.root / name).write_bytes(data + b'changed')
            with self.assertRaisesRegex(install.Refused, 'PKG_HASH'):
                install.verify(self.root)
            (self.root / name).write_bytes(data)
        sums = self.root / 'SHA256SUMS'
        sums.write_text('\n'.join(line for line in sums.read_text().splitlines()
                                  if 'MIGRATION-PLAN.md' not in line))
        with self.assertRaisesRegex(install.Refused, 'PKG_SUMS'):
            install.verify(self.root)

    def test_unsafe_members_still_refused(self):
        for name in ('bin/migration-apply', 'probe.json', 'secret.json', 'log.txt', '../outside',
                     'bin/echo', 'web/assets/../probe.js', 'bin/api-manger-migration-plan.exe'):
            self.assertFalse(install.allowed(name))

    def test_preflight_rejects_old_or_missing_tool_without_running(self):
        with patch.object(rehearsal.subprocess, 'run') as process:
            with self.assertRaisesRegex(RuntimeError, 'PLANNER_PACKAGE_IDENTITY'):
                rehearsal.planner_self_check(self.root, install.LEGACY_SHA)
            self.candidate()
            (self.root / 'bin/api-manger-migration-plan').unlink()
            with self.assertRaisesRegex(RuntimeError, 'PLANNER_PACKAGE_INVALID'):
                rehearsal.planner_self_check(self.root, 'a' * 40)
            process.assert_not_called()

    def test_preflight_identity_and_integrity_before_running(self):
        self.candidate()
        with patch.object(rehearsal.subprocess, 'run') as process:
            with self.assertRaisesRegex(RuntimeError, 'PLANNER_PACKAGE_IDENTITY'):
                rehearsal.planner_self_check(self.root, 'c' * 40)
            (self.root / 'MIGRATION-PLAN.md').write_text('changed')
            with self.assertRaisesRegex(RuntimeError, 'PLANNER_PACKAGE_INVALID'):
                rehearsal.planner_self_check(self.root, 'a' * 40)
            process.assert_not_called()

    def result(self):
        payload = rehearsal.planner_probe_input()
        payload['review'].update(group_tags=[], rules=[])
        plan = {'version': 1, 'source_code_revision': payload['sources'][0]['code_revision'],
                'mode': 'dry_run_only', 'summary': {'confirmable': 1, 'review': 1, 'skipped': 3},
                'plan_id': 'migration_v1_' + hashlib.sha256(json.dumps(payload, sort_keys=True,
                                      separators=(',', ':')).encode()).hexdigest(),
                'items': [{'kind': 'channel', 'old_keys': ['package_probe/Channels/1'],
                           'proposed_key': 'account_package_probe_1', 'status': 'confirmable', 'reasons': [],
                           'evidence': {'site_key': 'site_' + hashlib.sha256(b'https://probe.invalid').hexdigest(),
                                        'official_url': 'https://probe.invalid', 'name': 'probe',
                                        'account_label': 'null', 'parent_channel_id': 'null'}}]}

        for kind, key, status, reasons in (
            ('administration', 'administration', 'review',
             ['administrator_mapping_unknown', 'instance_mapping_requires_confirmation']),
            ('captcha', 'excluded/captcha', 'skipped', ['old_captcha_state_not_migratable']),
            ('credentials', 'excluded/credentials', 'skipped', ['credentials_permission_unknown_reconnect_required']),
            ('statistics', 'excluded/statistics', 'skipped', ['old_tests_errors_balances_not_current_quality_or_statistics'])):
            plan['items'].append({'kind': kind, 'old_keys': ['package_probe/' + key], 'proposed_key': None,
                                  'status': status, 'reasons': reasons, 'evidence': {}})
        plan['items'].sort(key=lambda item: item['kind'])
        return plan

    def success(self, *args, **kwargs):
        if not json.loads(kwargs['input'])['sanitized']:
            return SimpleNamespace(returncode=2, stdout=b'', stderr=b'MIG_CONTRACT\n')
        return SimpleNamespace(returncode=0, stdout=json.dumps(self.result()).encode(), stderr=b'')

    def test_probe_fixed_dto_scrubbed_environment_and_redacted_result(self):
        self.candidate()
        poison = {key: 'synthetic-forbidden' for key in ('DATABASE_URL', 'PGPASSWORD', 'PGSERVICE',
                  'PGPASSFILE', 'PGOPTIONS', 'HOME', 'PATH', 'HTTP_PROXY', 'HTTPS_PROXY',
                  'CREDENTIAL_STORE_KEYS', 'API_MANGER_UPSTREAM_PAT_KEYS_FILE')}
        with patch.dict(os.environ, poison), patch.object(rehearsal.subprocess, 'run', side_effect=self.success) as run, \
             patch.object(rehearsal, 'db', side_effect=AssertionError('database forbidden')):
            result = rehearsal.planner_self_check(self.root, 'a' * 40)
        self.assertEqual(run.call_count, 3)
        for call in run.call_args_list:
            self.assertEqual(call.args[0], [str(self.root.resolve() / 'bin/api-manger-migration-plan'), 'dry-run'])
            self.assertEqual(call.kwargs['cwd'], self.root.resolve())
            self.assertFalse(set(call.kwargs['env']) & set(poison))
            self.assertGreater(call.kwargs['timeout'], 0)
            self.assertLessEqual(call.kwargs['timeout'], 10)
        self.assertEqual(result['status'], 'passed')
        self.assertEqual(result['rejection'], 'MIG_CONTRACT')
        self.assertNotIn('probe.invalid', json.dumps(result))
        self.assertNotIn('old_keys', json.dumps(result))

    def test_probe_rejects_echo_logs_wrong_plan_and_bad_rejection(self):
        self.candidate()
        good = self.success([], input=b'{"sanitized":true}')
        bads = [SimpleNamespace(returncode=0, stdout=b'echo', stderr=b''),
                SimpleNamespace(returncode=0, stdout=good.stdout, stderr=b'log'),
                SimpleNamespace(returncode=0, stdout=b'{}', stderr=b''),
                SimpleNamespace(returncode=1, stdout=good.stdout, stderr=b'')]
        for bad in bads:
            with self.subTest(bad=bad), patch.object(rehearsal.subprocess, 'run', return_value=bad):
                with self.assertRaisesRegex(RuntimeError, 'PLANNER_RESULT_INVALID'):
                    rehearsal.planner_self_check(self.root, 'a' * 40)
        for bad in (SimpleNamespace(returncode=0, stdout=b'', stderr=b'MIG_CONTRACT\n'),
                    SimpleNamespace(returncode=2, stdout=b'echo', stderr=b'MIG_CONTRACT\n'),
                    SimpleNamespace(returncode=2, stdout=b'', stderr=b'log\nMIG_CONTRACT\n')):
            with patch.object(rehearsal.subprocess, 'run', side_effect=[good, good, bad]):
                with self.assertRaisesRegex(RuntimeError, 'PLANNER_REJECTION_INVALID'):
                    rehearsal.planner_self_check(self.root, 'a' * 40)

    def test_probe_timeout_and_runtime_error_are_fixed(self):
        self.candidate()
        for error, code in ((subprocess.TimeoutExpired('private', 10, output=b'private'), 'PLANNER_TIMEOUT'),
                            (OSError('private'), 'PLANNER_PROCESS_FAILED')):
            with patch.object(rehearsal.subprocess, 'run', side_effect=error):
                with self.assertRaisesRegex(RuntimeError, '^' + code + '$'):
                    rehearsal.planner_self_check(self.root, 'a' * 40)


class PlannerStageTest(unittest.TestCase):
    setUp = test_install.PackageTest.setUp
    seal = test_install.PackageTest.seal
    candidate = PlannerPackageTest.candidate
    result = PlannerPackageTest.result
    success = PlannerPackageTest.success

    def entry(self, stage, state, **overrides):
        # 执行真实主入口 AST；仅替换副作用，保留参数、双开关、派发与诊断。
        tree = ast.parse(Path(rehearsal.__file__).read_text(encoding='utf-8'))
        entry = ast.Module(body=[tree.body[-1]], type_ignores=[])
        namespace = dict(vars(rehearsal), __name__='__main__', STATE=state, **overrides)
        out, err = io.StringIO(), io.StringIO()
        with patch.object(sys, 'argv', ['ci_rehearsal.py', stage]), \
             patch.object(rehearsal.signal, 'signal'), redirect_stdout(out), redirect_stderr(err):
            try:
                exec(compile(entry, rehearsal.__file__, 'exec'), namespace)
            except SystemExit as error:
                return error.code, out.getvalue(), err.getvalue()
        return 0, out.getvalue(), err.getvalue()

    def test_stage_uses_verified_package_and_only_fixed_evidence(self):
        self.candidate()
        artifacts = self.base / 'artifacts'
        artifacts.mkdir()
        state = {'new_root': str(self.root), 'db_secret': 'forbidden-state',
                 'package_upgrade': 'forbidden-config'}
        with patch.dict(os.environ, {'CANDIDATE_SHA': 'a' * 40, 'DATABASE_URL': 'forbidden-env'}), \
             patch.object(rehearsal, 'ARTIFACTS', artifacts), \
             patch.object(rehearsal.subprocess, 'run', side_effect=self.success) as process, \
             patch.object(rehearsal, 'db', side_effect=AssertionError('database forbidden')), \
             patch.object(rehearsal, 'sql', side_effect=AssertionError('database forbidden')), \
             redirect_stdout(io.StringIO()):
            rehearsal.planner(state)
        self.assertEqual(process.call_count, 3)
        self.assertEqual(json.loads((artifacts / 'installation-evidence.json').read_text()), {
            'planner': {'command': 'bin/api-manger-migration-plan dry-run',
                        'stage': 'candidate_package', 'status': 'passed',
                        'summary': {'confirmable': 1, 'review': 1, 'skipped': 3},
                        'deterministic': True, 'rejection': 'MIG_CONTRACT'}})
        for call in process.call_args_list:
            self.assertNotIn(b'forbidden', call.kwargs['input'])
            self.assertNotIn('DATABASE_URL', call.kwargs['env'])

    def test_stage_rejects_missing_short_uppercase_or_wrong_sha_before_process(self):
        self.candidate()
        for sha in ('', 'a' * 39, 'A' * 40, 'g' * 40, 'b' * 40):
            with self.subTest(sha=sha), patch.dict(os.environ, {'CANDIDATE_SHA': sha}), \
                 patch.object(rehearsal.subprocess, 'run') as process, patch.object(rehearsal, 'emit') as emit:
                with self.assertRaises(RuntimeError):
                    rehearsal.planner({'new_root': str(self.root)})
                process.assert_not_called()
                emit.assert_not_called()

    def test_entry_requires_both_existing_private_ci_switches(self):
        state = self.base / 'state.json'
        state.write_text('{}')
        for actions, private in (('', ''), ('true', ''), ('', '1'), ('false', '1')):
            with self.subTest(actions=actions, private=private), \
                 patch.dict(os.environ, {'GITHUB_ACTIONS': actions, 'PACKAGE_PRIVATE_CI': private}), \
                 patch.object(rehearsal, 'planner') as stage:
                with self.assertRaisesRegex(RuntimeError, '仅限私有 CI'):
                    self.entry('planner', state)
                stage.assert_not_called()

    def test_entry_reads_existing_state_and_dispatches_planner(self):
        state = self.base / 'state.json'
        state.write_text(json.dumps({'new_root': 'candidate-root'}))
        with patch.dict(os.environ, {'GITHUB_ACTIONS': 'true', 'PACKAGE_PRIVATE_CI': '1'}), \
             patch.object(rehearsal, 'planner') as stage:
            self.assertEqual(self.entry('planner', state), (0, '', ''))
        stage.assert_called_once_with({'new_root': 'candidate-root'})

    def test_entry_failure_never_exposes_state_or_exception_text(self):
        state = self.base / 'state.json'
        for text in ('{forbidden-json', '{}'):
            state.write_text(text)
            with patch.dict(os.environ, {'GITHUB_ACTIONS': 'true', 'PACKAGE_PRIVATE_CI': '1'}), \
                 patch.object(rehearsal, 'planner', side_effect=RuntimeError('forbidden-detail')):
                self.assertEqual(self.entry('planner', state),
                                 (1, '', 'INSTALLATION_STAGE_FAILED:planner:PLANNER_STAGE_FAILED\n'))

    def test_failed_stage_leaves_cleanup_entry_available(self):
        state = self.base / 'missing-state.json'
        with patch.dict(os.environ, {'GITHUB_ACTIONS': 'true', 'PACKAGE_PRIVATE_CI': '1'}), \
             patch.object(rehearsal, 'cleanup') as cleanup:
            self.assertEqual(self.entry('planner', state)[0], 1)
            self.assertEqual(self.entry('cleanup', state), (0, '', ''))
        cleanup.assert_called_once_with()

    def test_workflow_planner_after_business_before_always_cleanup(self):
        workflow = (Path(rehearsal.__file__).resolve().parent.parent /
                    '.github/workflows/install-package-ci.yml').read_text(encoding='utf-8')
        guards, package = workflow.split('  package:', 1)
        self.assertNotIn('ci_rehearsal.py planner', guards)
        steps = package.split('      - ')
        phases = [(index, stage) for index, step in enumerate(steps)
                  for stage in ('setup', 'baseline', 'fresh', 'upgrade', 'recovery', 'negative', 'planner', 'cleanup')
                  if 'ci_rehearsal.py ' + stage + '\n' in step]
        self.assertEqual([stage for _, stage in phases],
                         ['setup', 'baseline', 'fresh', 'upgrade', 'recovery', 'negative', 'planner', 'cleanup'])
        planner_index, cleanup_index = phases[-2][0], phases[-1][0]
        self.assertEqual(cleanup_index, planner_index + 1)
        self.assertNotIn('if:', steps[planner_index])
        self.assertIn('timeout --signal=TERM --kill-after=5s 55s python3 -B packaging/ci_rehearsal.py planner',
                      steps[planner_index])
        self.assertIn('        if: always()', steps[cleanup_index])


class BuildSelectionTest(unittest.TestCase):
    def test_fixed_old_tree_never_needs_or_adds_planner(self):
        with patch.object(build, 'output', side_effect=AssertionError('must not inspect cwd')):
            self.assertEqual(build.build_binaries(Path('unused'), install.LEGACY_SHA), ['api-server', 'worker'])

    def test_missing_candidate_source_fails_even_with_other_binaries_available(self):
        with patch.object(build, 'output', return_value='apps/api-server/src/main.rs'):
            with self.assertRaisesRegex(install.Refused, 'BUILD_PLANNER_SOURCE'):
                build.build_binaries(Path('unused'), 'a' * 40)

    def test_current_source_uses_exact_recipe_for_all_three_binaries(self):
        source = Path(__file__).resolve().parent.parent
        names = build.build_binaries(source, 'a' * 40)
        self.assertEqual(names, ['api-server', 'worker', 'api-manger-migration-plan'])
        cmd = build.cargo_command(names, 'x86_64-unknown-linux-gnu')
        self.assertEqual(cmd[:7], ['cargo', 'build', '--release', '--locked', '--no-default-features',
                                   '--target', 'x86_64-unknown-linux-gnu'])
        self.assertEqual(cmd[7:], [part for name in names for part in ('-p', name, '--bin', name)])


@unittest.skipUnless(os.environ.get('PLANNER_NATIVE_BINARY'), '未指定本机规划器构建目标；不代替 Linux 包验收')
class NativePlannerTest(unittest.TestCase):
    def invoke(self, data, args=('dry-run',)):
        binary = Path(os.environ['PLANNER_NATIVE_BINARY']).resolve(strict=True)
        env = {'SYSTEMROOT': os.environ['SYSTEMROOT']} if os.name == 'nt' else {}
        return subprocess.run([str(binary), *args], input=data, capture_output=True, env=env, timeout=5)

    def test_fixed_dto_deterministic_with_no_database_environment(self):
        data = json.dumps(rehearsal.planner_probe_input()).encode()
        first = self.invoke(data)
        self.assertEqual(first.returncode, 0)
        self.assertEqual(first.stderr, b'')
        plan = json.loads(first.stdout)
        self.assertEqual(plan['mode'], 'dry_run_only')
        self.assertEqual(plan['summary'], {'confirmable': 1, 'review': 1, 'skipped': 3})
        self.assertEqual(self.invoke(data).stdout, first.stdout)

    def test_sensitive_fields_missing_candidate_and_unattested_input_rejected(self):
        original = rehearsal.planner_probe_input()
        cases = []
        for key, value, code in [('sanitized', False, 'MIG_CONTRACT'), ('version', 2, 'MIG_VERSION'),
                                 ('DATABASE_URL', 'forbidden', 'MIG_CONTRACT'),
                                 ('credentials_file', 'forbidden', 'MIG_CONTRACT')]:
            payload = copy.deepcopy(original)
            payload[key] = value
            cases.append((payload, code))
        payload = copy.deepcopy(original)
        del payload['review']['candidates']
        cases.append((payload, 'MIG_CONTRACT'))
        for payload, code in cases:
            result = self.invoke(json.dumps(payload).encode())
            self.assertEqual((result.returncode, result.stdout, result.stderr), (2, b'', (code + '\n').encode()))

    def test_only_bounded_stdin_dry_run_is_accepted(self):
        for data, args, code in [(b'{}', ('apply',), 'MIG_CONTRACT'),
                                 (b'{}', ('dry-run', 'file.json'), 'MIG_CONTRACT'),
                                 (b'{}', (), 'MIG_CONTRACT'),
                                 (b' ' * 1048577, ('dry-run',), 'MIG_SIZE')]:
            result = self.invoke(data, args)
            self.assertEqual((result.returncode, result.stdout, result.stderr), (2, b'', (code + '\n').encode()))


if __name__ == '__main__':
    unittest.main()
