"""候选空库验收的离线顺序/隔离/失败回归，所有数据库与服务均模拟。"""

from contextlib import ExitStack, redirect_stdout, redirect_stderr
import copy
import json
import io
import os
from pathlib import Path
import unittest
from unittest.mock import MagicMock, mock_open, patch

import ci_rehearsal as rehearsal
import ci_bridge


SITE_ID = '11111111-1111-4111-8111-111111111111'
GROUP_ID = '22222222-2222-4222-8222-222222222222'
LINE_ID = '33333333-3333-4333-8333-333333333333'
FRESH_ORDER = ['version', 'blank', 'migrate', 'migrate', 'check', 'init', 'repeat_init',
               'start', 'unauthenticated', 'finance_unauthenticated', 'traffic_unauthenticated',
               'login', 'finance_targets', 'traffic_targets', 'write', 'readback', 'site_metadata',
               'group_write', 'group_metadata', 'line_write', 'detail_readback',
               'logout', 'logout_denial', 'stop']


class FreshTest(unittest.TestCase):
    def exercise(self, fail=None, wrong_identity=False, dirty=False, drift=False, injected=None,
                 changed=None, site_version=7):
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
        def response(name, value, status=200):
            event(name)
            if changed is not None and name == changed[0]:
                status, value = changed[1](status, copy.deepcopy(value))
            return status, value
        def request(method, path, body=None, expected=200):
            if path in ('/api/v1/finance/targets', '/api/v1/traffic/targets'):
                self.assertEqual((method, body), ('GET', None))
                service = 'finance' if path == '/api/v1/finance/targets' else 'traffic'
                if 'login' not in events:
                    self.assertEqual(expected, 401)
                    return response(service + '_unauthenticated', {}, 401)
                self.assertNotIn('logout', events)
                self.assertEqual(expected, 200)
                cursor = 'next_cursor' if service == 'finance' else 'next'
                return response(service + '_targets', {'items': [], cursor: None})
            if expected == 401:
                event('logout_denial' if 'logout' in events else 'unauthenticated')
                return 401, {}
            if method == 'POST' and path == '/api/v1/catalog/sites':
                self.assertEqual(body['entry_url'], 'https://package-fresh.invalid')
                self.assertEqual(expected, 201)
                return response('write', {'id': SITE_ID}, 201)
            if path.endswith('/logout'):
                self.assertEqual(expected, 204)
                event('logout')
                return 204, {}
            if path == '/api/v1/catalog/sites':
                self.assertEqual(method, 'GET')
                return response('readback', {'total': 1, 'items': [{'id': 'wrong' if drift else SITE_ID,
                    'name': '候选空库合成目录', 'entry_url': 'https://package-fresh.invalid'}]})
            if path == '/api/v1/catalog/sites/' + SITE_ID + '/metadata':
                self.assertEqual((method, body, expected), ('GET', None, 200))
                return response('site_metadata', {'id': SITE_ID, 'kind': 'site', 'version': site_version,
                    'display_name': '候选空库合成目录', 'icon_mode': 'automatic'})
            if path == '/api/v1/catalog/groups/' + GROUP_ID + '/metadata':
                self.assertEqual((method, body, expected), ('GET', None, 200))
                return response('group_metadata', {'id': GROUP_ID, 'kind': 'group', 'version': 1,
                    'display_name': '候选空库合成分组'})
            if path.endswith('/manual'):
                is_group = path == '/api/v1/catalog/sites/' + SITE_ID + '/groups/manual'
                if not is_group:
                    self.assertEqual(path, '/api/v1/catalog/groups/' + GROUP_ID + '/lines/manual')
                self.assertEqual((method, expected), ('POST', 201))
                parent_version = site_version if is_group else 1
                stable_key = 'package-fresh-group' if is_group else 'package-fresh/model'
                name = '候选空库合成分组' if is_group else '候选空库合成模型'
                self.assertEqual(body, {'expected_parent_version': parent_version,
                                       'stable_key': stable_key, 'display_name': name})
                return response('group_write' if is_group else 'line_write', {
                    'kind': 'group' if is_group else 'line', 'id': GROUP_ID if is_group else LINE_ID,
                    'parent_id': SITE_ID if is_group else GROUP_ID, 'parent_version': parent_version,
                    'stable_key': stable_key, 'display_name': name, 'version': 1, 'listed': False}, 201)
            self.assertEqual((method, path, body, expected), ('GET', '/api/v1/catalog/sites/' + SITE_ID, None, 200))
            return response('detail_readback', {
                'site': {'id': SITE_ID, 'name': '候选空库合成目录', 'entry_url': 'https://package-fresh.invalid',
                         'group_count': 1, 'version': site_version},
                'groups': [{'id': GROUP_ID, 'name': '候选空库合成分组', 'version': 1, 'listed': False,
                            'description': '', 'category_key': None, 'confirmed_tag_keys': [],
                            'lines': [{'id': LINE_ID, 'model_key': 'package-fresh/model',
                                       'model_name': '候选空库合成模型', 'listed': False,
                                       'site_id': SITE_ID, 'group_id': GROUP_ID,
                                       'site_name': '候选空库合成目录', 'group_name': '候选空库合成分组',
                                       'group_listed': False}]}]})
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
            output = io.StringIO()
            stack.enter_context(redirect_stdout(output))
            stack.enter_context(redirect_stderr(output))
            error = None
            try:
                rehearsal.fresh(state)
            except RuntimeError as caught:
                error = str(caught)
            self.assertEqual(output.getvalue(), "")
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
                for service in ('finance', 'traffic'):
                    self.assertEqual(payload[service + '_targets'],
                                     {'unauthenticated': 401, 'authenticated': 200, 'empty': True})
                self.assertNotIn('memory-only', json.dumps(payload))
                self.assertNotIn('invalid', json.dumps(payload))
                for identity in (SITE_ID, GROUP_ID, LINE_ID):
                    self.assertNotIn(identity, json.dumps(payload))
                for key, value in {'catalog_write': 201, 'catalog_readback': 200,
                                   'group_write': 201, 'line_write': 201, 'catalog_detail_readback': 200,
                                   'site_readback': True, 'group_readback': True, 'line_readback': True,
                                   'manual_children_unlisted': True}.items():
                    self.assertEqual(payload[key], value)
            return events, error

    def test_exact_candidate_isolated_database_and_complete_order(self):
        events, error = self.exercise()
        self.assertIsNone(error)
        self.assertEqual(events, FRESH_ORDER)

    def test_selector_anonymous_and_authenticated_statuses_are_exact(self):
        for service in ('finance', 'traffic'):
            for status in (200, 403, 404, 500, 503):
                with self.subTest(service=service, anonymous_status=status):
                    self.assert_rejected(service + '_unauthenticated', lambda _, body: (status, body))
            for status in (201, 204, 401, 403, 404, 500, 503):
                with self.subTest(service=service, authenticated_status=status):
                    self.assert_rejected(service + '_targets', lambda _, body: (status, body))

    def test_selectors_require_exact_empty_json_and_no_registered_target(self):
        for service, cursor in (('finance', 'next_cursor'), ('traffic', 'next')):
            for body in ({}, {'items': []}, {cursor: None}, {'items': [], cursor: None, 'extra': False},
                         {'items': [{'id': 'private-target'}], cursor: None}, {'items': [], cursor: 'private-cursor'},
                         {'items': [], cursor: False}, {'items': None, cursor: None},
                         {'items': {}, cursor: None}, {'items': [], 'wrong_cursor': None}, [], None,
                         '{"items":[],"' + cursor + '":null}'):
                with self.subTest(service=service, body_type=type(body).__name__):
                    self.assert_rejected(service + '_targets', lambda status, _: (status, body))

    def test_selector_failures_are_redacted_stop_and_never_emit_success(self):
        for point in ('finance_unauthenticated', 'traffic_unauthenticated', 'finance_targets', 'traffic_targets'):
            for error in (RuntimeError('private response\nCookie=secret'), OSError('private connection'),
                          rehearsal.InitializationFailure('first', 'credentials_sent', 1)):
                with self.subTest(point=point, kind=type(error).__name__):
                    events, code = self.exercise(fail=point, injected=error)
                    self.assertEqual(code, 'FRESH_' + point.upper() + '_FAILED')
                    self.assertEqual(events, FRESH_ORDER[:FRESH_ORDER.index(point) + 1] + ['stop'])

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
                            ('start', 'START'), ('unauthenticated', 'UNAUTHENTICATED'),
                            ('finance_unauthenticated', 'FINANCE_UNAUTHENTICATED'),
                            ('traffic_unauthenticated', 'TRAFFIC_UNAUTHENTICATED'),
                            ('login', 'LOGIN'), ('finance_targets', 'FINANCE_TARGETS'),
                            ('traffic_targets', 'TRAFFIC_TARGETS'),
                            ('write', 'WRITE'), ('readback', 'READBACK'), ('site_metadata', 'SITE_METADATA'),
                            ('group_write', 'GROUP_WRITE'), ('group_metadata', 'GROUP_METADATA'),
                            ('line_write', 'LINE_WRITE'), ('detail_readback', 'DETAIL_READBACK'), ('logout', 'LOGOUT'),
                            ('logout_denial', 'LOGOUT_DENIAL'), ('stop', 'STOP')]:
            with self.subTest(point=point):
                events, error = self.exercise(fail=point)
                self.assertEqual(error, 'FRESH_' + code + '_FAILED')
                cutoff = FRESH_ORDER.index(point) + 1
                expected = FRESH_ORDER[:cutoff]
                if FRESH_ORDER.index(point) > FRESH_ORDER.index('start') and point != 'stop':
                    expected = expected + ['stop']
                self.assertEqual(events, expected)
        _, error = self.exercise(drift=True)
        self.assertEqual(error, 'FRESH_READBACK_FAILED')

    def assert_rejected(self, point, mutate):
        events, error = self.exercise(changed=(point, mutate))
        self.assertEqual(error, 'FRESH_' + point.upper() + '_FAILED')
        self.assertEqual(events, FRESH_ORDER[:FRESH_ORDER.index(point) + 1] + ['stop'])

    def test_metadata_identity_and_safe_integer_parent_versions_are_required(self):
        for point in ('site_metadata', 'group_metadata'):
            for key, value in [('id', 'wrong'), ('kind', 'line'), ('display_name', 'wrong'),
                               ('version', 0), ('version', -1), ('version', True), ('version', 1.0),
                               ('version', '1'), ('version', None), ('version', 9_007_199_254_740_992)]:
                with self.subTest(point=point, key=key, value=value):
                    self.assert_rejected(point, lambda status, row: (status, {**row, key: value}))
            self.assert_rejected(point, lambda status, row: (status, {}))
        self.assert_rejected('group_metadata', lambda status, row: (status, {**row, 'version': 2}))
        events, error = self.exercise(site_version=9_007_199_254_740_991)
        self.assertIsNone(error)
        self.assertEqual(events, FRESH_ORDER)

    def test_both_receipts_require_exact_eight_fields_relationships_and_defaults(self):
        for point in ('group_write', 'line_write'):
            for key, value in [('kind', 'site'), ('id', ''), ('id', SITE_ID), ('id', '../secret'),
                               ('parent_id', 'wrong'), ('parent_version', 8), ('parent_version', True),
                               ('stable_key', 'wrong'), ('display_name', 'wrong'), ('version', 2),
                               ('version', True), ('listed', True), ('listed', 0)]:
                with self.subTest(point=point, key=key, value=value):
                    self.assert_rejected(point, lambda status, row: (status, {**row, key: value}))
            for missing in ('kind', 'id', 'parent_id', 'parent_version', 'stable_key', 'display_name', 'version', 'listed'):
                with self.subTest(point=point, missing=missing):
                    self.assert_rejected(point, lambda status, row: (status, {k: v for k, v in row.items() if k != missing}))
            self.assert_rejected(point, lambda status, row: (status, {**row, 'extra': 'private'}))
            self.assert_rejected(point, lambda status, row: (200, row))
        self.assert_rejected('line_write', lambda status, row: (status, {**row, 'id': GROUP_ID}))

    def test_independent_detail_read_rejects_missing_extra_moved_or_listed_records(self):
        def change(target, key, value):
            def mutate(status, detail):
                row = detail['site'] if target == 'site' else detail['groups'][0]
                if target == 'line':
                    row = row['lines'][0]
                row[key] = value
                return status, detail
            return mutate
        for target, key, value in [('site', 'id', 'wrong'), ('site', 'group_count', 2), ('site', 'version', 8),
                                    ('group', 'id', 'wrong'), ('group', 'version', 2), ('group', 'listed', True),
                                    ('group', 'listed', 0), ('line', 'id', 'wrong'), ('line', 'model_key', 'wrong'),
                                    ('line', 'model_name', 'wrong'), ('line', 'site_id', 'other-site'),
                                    ('line', 'group_id', 'other-group'), ('line', 'listed', True),
                                    ('line', 'group_listed', True)]:
            with self.subTest(target=target, key=key):
                self.assert_rejected('detail_readback', change(target, key, value))
        for target in ('group', 'line'):
            for count in (0, 2):
                def resized(status, detail):
                    if target == 'group':
                        detail['groups'] *= count
                    else:
                        detail['groups'][0]['lines'] *= count
                    return status, detail
                with self.subTest(target=target, count=count):
                    self.assert_rejected('detail_readback', resized)
        self.assert_rejected('detail_readback', lambda status, row: (status, {}))

    def test_site_receipt_must_be_201_and_have_safe_identity_before_parent_lookup(self):
        for value in ('', '../private', SITE_ID + '/metadata', None, 1):
            self.assert_rejected('write', lambda status, row: (status, {'id': value}))
        self.assert_rejected('write', lambda status, row: (200, row))

    def test_added_reads_require_200_and_errors_are_redacted_without_fallback(self):
        for point in ('site_metadata', 'group_metadata', 'detail_readback'):
            self.assert_rejected(point, lambda status, row: (404, row))
        for point in ('site_metadata', 'group_write', 'group_metadata', 'line_write', 'detail_readback'):
            for error in (RuntimeError('private body\nCookie=secret'), OSError('private database connection'),
                          rehearsal.InitializationFailure('first', 'credentials_sent', 1)):
                with self.subTest(point=point, kind=type(error).__name__):
                    events, code = self.exercise(fail=point, injected=error)
                    self.assertEqual(code, 'FRESH_' + point.upper() + '_FAILED')
                    self.assertEqual(events, FRESH_ORDER[:FRESH_ORDER.index(point) + 1] + ['stop'])


class FreshConfigurationTest(unittest.TestCase):
    def test_only_fresh_adds_literal_booleans_other_configs_preserve_parent_bytes(self):
        # 一次只读父对象探针确认的冻结合成合同；常规测试不需要 Git 或外部历史。
        private = Path('synthetic-private')
        cases = (('package_old', 18081), ('package_upgrade', 18082), ('package_restore', 18083),
                 ('package_empty', 18084), ('package_fresh', 18085))
        self.assertEqual(rehearsal.DATABASES, tuple(database for database, _ in cases))
        state = {'db_secret': 'memory-only'}
        for database, port in cases:
            folder = private / database
            file = private / (database + '.json')
            # 仅路径按平台作 JSON 转义，字段顺序、空格和其余字节均独立冻结。
            original_bytes = (
                '{"DATABASE_URL": "postgres://package_owner:memory-only@127.0.0.1:5432/' + database + '", '
                '"dedicated_database": "' + database + '", "HTTP_ADDR": "127.0.0.1:' + str(port) + '", '
                '"AUTH_ORIGIN": "http://127.0.0.1:' + str(port) + '", "state_directory": ' + json.dumps(str(folder)) + ', '
                '"isolated_loopback": true}').encode('utf-8')
            with self.subTest(database=database), patch.object(rehearsal, 'PRIVATE', private), \
                 patch.object(Path, 'mkdir', autospec=True) as mkdir, \
                 patch.object(Path, 'write_text', autospec=True) as write, \
                 patch.object(Path, 'chmod', autospec=True) as chmod:
                result_path = rehearsal.config(state,database,port)
                self.assertEqual(result_path, str(file))
                write.assert_called_once()
                self.assertEqual(write.call_args.args[0], file)
                actual_bytes = write.call_args.args[1].encode('utf-8')
                value = json.loads(actual_bytes)
                if database == 'package_fresh':
                    self.assertEqual(actual_bytes, original_bytes[:-1] +
                                     b', "finance_read_enabled": true, "traffic_history_enabled": true}')
                    for key in ('finance_read_enabled','traffic_history_enabled'):
                        self.assertIs(value.pop(key), True)
                    self.assertEqual(value, json.loads(original_bytes))
                else:
                    self.assertEqual(actual_bytes, original_bytes)
                    self.assertFalse({'finance_read_enabled','traffic_history_enabled'} & value.keys())
                mkdir.assert_called_once_with(folder, mode=0o700, exist_ok=True)
                chmod.assert_called_once_with(file, 0o600)
                self.assertEqual(state, {'db_secret':'memory-only'})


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

    def test_failed_business_path_still_terminates_both_packaged_processes(self):
        server = rehearsal.Server('unused', 'unused', 18085)
        api, worker = MagicMock(), MagicMock()
        for process in (api, worker):
            process.poll.return_value = None
            process.wait.return_value = 0
        server.processes = [api, worker]
        server.__exit__(RuntimeError, RuntimeError('fixed-test-failure'), None)
        for process in (api, worker):
            process.terminate.assert_called_once()
            process.wait.assert_called_once_with(timeout=7)


if __name__ == '__main__':
    unittest.main()
