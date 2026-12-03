"""候选空库验收的离线顺序/隔离/失败回归，所有数据库与服务均模拟。"""

from contextlib import ExitStack
import copy
import json
import os
from pathlib import Path
import unittest
from unittest.mock import MagicMock, mock_open, patch

import ci_rehearsal as rehearsal
import ci_bridge


class FreshTest(unittest.TestCase):
    def exercise(self, fail=None, wrong_identity=False, dirty=False, drift=False, injected=None):
        state = {'new_root': 'candidate-archive', 'old_root': 'old-archive',
                 'package_fresh': 'fresh-config', 'package_upgrade': 'upgrade-config',
                 'fresh_admin_secret': 'memory-only-fresh', 'admin_secret': 'memory-only-old'}
        original = copy.deepcopy(state)
        events = []
        candidate = 'a' * 40
        server = MagicMock()
        def event(name):
            events.append(name)
            if fail == name:
                if injected is not None:
                    raise injected
                raise RuntimeError('private credential https://do-not-emit.invalid')
        def run(args):
            self.assertEqual(args[1], str(Path('candidate-archive') / 'install.py'))
            self.assertEqual(args[-1], 'fresh-config')
            event(args[2])
            return json.dumps({'application_sha': rehearsal.BASE if wrong_identity else candidate,
                               'recipe_sha': candidate}).encode()
        def sql(statement, database):
            self.assertEqual(database, 'package_fresh')
            self.assertIn('pg_tables', statement)
            event('blank')
            return '1' if dirty else '0'
        def init(root, cfg, secret, success, login):
            self.assertEqual((root, cfg, secret, login),
                             ('candidate-archive', 'fresh-config', 'memory-only-fresh', 'package_fresh_admin'))
            event('init' if success else 'repeat_init')
        def enter():
            event('start')
            return server
        def leave(*args):
            event('stop')
            return False
        def login(secret, login):
            self.assertEqual((secret, login), ('memory-only-fresh', 'package_fresh_admin'))
            event('login')
        def request(method, path, body=None, expected=200):
            if expected == 401:
                event('logout_denial' if 'logout' in events else 'unauthenticated')
                return 401, {}
            if method == 'POST' and path.endswith('/sites'):
                self.assertEqual(body['entry_url'], 'https://package-fresh.invalid')
                self.assertEqual(expected, 201)
                event('write')
                return 201, {'id': 'fresh-id'}
            if path.endswith('/logout'):
                self.assertEqual(expected, 204)
                event('logout')
                return 204, {}
            self.assertEqual((method, path), ('GET', '/api/v1/catalog/sites'))
            event('readback')
            return 200, {'total': 1, 'items': [{'id': 'wrong' if drift else 'fresh-id',
                'name': '候选空库合成目录', 'entry_url': 'https://package-fresh.invalid'}]}
        server.request.side_effect = request
        server.login.side_effect = login
        server.__enter__.side_effect = enter
        server.__exit__.side_effect = leave
        with ExitStack() as stack:
            stack.enter_context(patch.dict(os.environ, CANDIDATE_SHA=candidate))
            stack.enter_context(patch.object(rehearsal, 'run_install', side_effect=run))
            stack.enter_context(patch.object(rehearsal, 'sql', side_effect=sql))
            stack.enter_context(patch.object(rehearsal, 'initialize', side_effect=init))
            constructor = stack.enter_context(patch.object(rehearsal, 'Server', return_value=server))
            emit = stack.enter_context(patch.object(rehearsal, 'emit'))
            error = None
            try:
                rehearsal.fresh(state)
            except RuntimeError as caught:
                error = str(caught)
            self.assertEqual(state, original)
            if 'start' in events:
                constructor.assert_called_once_with('candidate-archive', 'fresh-config', 18085)
            if error:
                emit.assert_not_called()
                self.assertNotIn('private', error)
                self.assertNotIn('https', error)
            else:
                payload = emit.call_args.args[1]
                self.assertEqual(payload['candidate_sha'], candidate)
                self.assertTrue(payload['api_worker_clean_stop'])
                self.assertNotIn('memory-only', json.dumps(payload))
                self.assertNotIn('invalid', json.dumps(payload))
                self.assertNotIn('fresh-id', json.dumps(payload))
            return events, error

    def test_exact_candidate_isolated_database_and_complete_order(self):
        events, error = self.exercise()
        self.assertIsNone(error)
        self.assertEqual(events, ['version', 'blank', 'migrate', 'migrate', 'check', 'init', 'repeat_init',
                                 'start', 'unauthenticated', 'login', 'write', 'readback', 'logout',
                                 'logout_denial', 'stop'])

    def test_wrong_archive_and_nonblank_database_stop_before_mutation(self):
        events, error = self.exercise(wrong_identity=True)
        self.assertEqual((events, error), (['version'], 'FRESH_IDENTITY_FAILED'))
        events, error = self.exercise(dirty=True)
        self.assertEqual((events, error), (['version', 'blank'], 'FRESH_BLANK_FAILED'))

    def test_typed_init_diagnostics_reach_both_fresh_stages(self):
        for point, mode in [('init', 'first'), ('repeat_init', 'repeat')]:
            diagnostic = rehearsal.InitializationFailure(mode, 'credentials_sent', 1)
            expected = rehearsal.initialization_error_code(diagnostic)
            self.assertIsNotNone(expected)
            _, error = self.exercise(fail=point, injected=diagnostic)
            self.assertEqual(error, expected)

    def test_forged_text_and_other_errors_remain_redacted(self):
        for point, phase, mode in [('init', 'INIT', 'first'), ('repeat_init', 'REPEAT_INIT', 'repeat')]:
            code = str(rehearsal.InitializationFailure(mode, 'credentials_sent', 1))
            for injected in (RuntimeError(code), RuntimeError(code + '\nprivate secret'),
                             RuntimeError('private database error'), OSError('private network error')):
                with self.subTest(point=point, kind=type(injected).__name__):
                    _, error = self.exercise(fail=point, injected=injected)
                    self.assertEqual(error, 'FRESH_' + phase + '_FAILED')

    def test_wrong_mode_phase_or_fields_cannot_forward_diagnostic(self):
        bad = rehearsal.InitializationFailure('first', 'credentials_sent', 1)
        bad.fields = (*bad.fields[:-1], 'private forged reason')
        for point, phase, diagnostic in (
            ('init', 'INIT', bad),
            ('init', 'INIT', rehearsal.InitializationFailure('repeat', 'credentials_sent', 1)),
            ('repeat_init', 'REPEAT_INIT', rehearsal.InitializationFailure('first', 'credentials_sent', 1)),
            ('write', 'WRITE', rehearsal.InitializationFailure('first', 'credentials_sent', 1)),
        ):
            _, error = self.exercise(fail=point, injected=diagnostic)
            self.assertEqual(error, 'FRESH_' + phase + '_FAILED')

    def test_failures_are_fixed_and_never_publish_success(self):
        for point, code in [('version', 'IDENTITY'), ('blank', 'BLANK'), ('migrate', 'MIGRATE'),
                            ('check', 'CHECK'), ('init', 'INIT'), ('repeat_init', 'REPEAT_INIT'),
                            ('start', 'START'), ('unauthenticated', 'UNAUTHENTICATED'), ('login', 'LOGIN'),
                            ('write', 'WRITE'), ('readback', 'READBACK'), ('logout', 'LOGOUT'),
                            ('logout_denial', 'LOGOUT_DENIAL'), ('stop', 'STOP')]:
            with self.subTest(point=point):
                events, error = self.exercise(fail=point)
                self.assertEqual(error, 'FRESH_' + code + '_FAILED')
                if point in ('login', 'write', 'readback', 'logout', 'logout_denial'):
                    self.assertEqual(events[-1], 'stop')
        _, error = self.exercise(drift=True)
        self.assertEqual(error, 'FRESH_READBACK_FAILED')


class FreshIsolationTest(unittest.TestCase):
    def test_setup_allocates_new_config_port_database_and_independent_secret(self):
        private = MagicMock()
        with patch.object(rehearsal, 'PRIVATE', private), patch.object(rehearsal, 'ARTIFACTS'), \
             patch.object(rehearsal, 'sql') as sql, patch.object(rehearsal, 'extract', side_effect=['old', 'new', 'restore']), \
             patch.object(rehearsal, 'config', side_effect=lambda state, database, port: database) as config, \
             patch.object(rehearsal, 'save') as save, patch.object(rehearsal, 'emit'), \
             patch.object(rehearsal.secrets, 'token_hex', side_effect=['db-memory', 'old-memory', 'fresh-memory']), \
             patch('builtins.open', mock_open()), \
             patch.dict(os.environ, PG_CONTAINER='b'*64, CANDIDATE_SHA='a'*40, GITHUB_PATH='unused'):
            rehearsal.setup()
        self.assertEqual([call.args[1:] for call in config.call_args_list],
                         [('package_old',18081), ('package_upgrade',18082), ('package_restore',18083),
                          ('package_empty',18084), ('package_fresh',18085)])
        self.assertEqual(save.call_args.args[0]['fresh_admin_secret'], 'fresh-memory')
        self.assertEqual(sum(call.args[0] == 'CREATE DATABASE package_fresh OWNER package_owner;'
                             for call in sql.call_args_list), 1)

    def test_bridge_allows_only_exact_fresh_database_with_existing_role_guards(self):
        env = dict(PGHOST='127.0.0.1', PGHOSTADDR='127.0.0.1', PGPORT='5432', PGUSER='package_owner',
                   PGPASSWORD='a'*64, PGDATABASE='package_fresh', PGCONNECT_TIMEOUT='3',
                   PGOPTIONS='-c statement_timeout=5000 -c lock_timeout=2000',
                   PGPASSFILE='/dev/null', PGSERVICEFILE='/dev/null', PGSSLMODE='prefer')
        args = ['-X','-w','-qAt','-v','ON_ERROR_STOP=1']
        command = ci_bridge.command('b'*64, args, env)
        self.assertNotIn('a'*64, command)
        for key, value in [('PGDATABASE','package_fresh_other'), ('PGUSER','postgres')]:
            with self.assertRaises(ValueError):
                ci_bridge.command('b'*64, args, {**env, key:value})

    def test_cleanup_removes_exact_fixed_pool_set_and_private_tree(self):
        private = MagicMock()
        private.resolve.return_value = rehearsal.WORK.resolve() / 'private'
        with patch.object(rehearsal, 'PRIVATE', private), patch.object(rehearsal, 'ARTIFACTS'), \
             patch.object(rehearsal, 'sql') as sql, patch.object(rehearsal.shutil, 'rmtree') as remove, \
             patch.object(rehearsal, 'emit'):
            rehearsal.cleanup()
        self.assertEqual([call.args[0] for call in sql.call_args_list],
                         ['DROP DATABASE IF EXISTS ' + name + ' WITH (FORCE);' for name in
                          ('package_old','package_upgrade','package_restore','package_empty','package_fresh')]
                         + ['DROP ROLE IF EXISTS package_owner;'])
        remove.assert_called_once_with(private)

    def test_packaged_api_and_worker_both_stop_and_nonzero_exit_fails(self):
        for exitcode in (0, 1):
            server = rehearsal.Server('unused', 'unused', 18085)
            api, worker = MagicMock(), MagicMock()
            for process in (api, worker):
                process.poll.return_value = None
                process.wait.return_value = exitcode
            server.processes = [api, worker]
            if exitcode:
                with self.assertRaises(RuntimeError):
                    server.__exit__(None, None, None)
            else:
                server.__exit__(None, None, None)
            for process in (api, worker):
                process.terminate.assert_called_once()
                process.wait.assert_called_once_with(timeout=7)


if __name__ == '__main__':
    unittest.main()
