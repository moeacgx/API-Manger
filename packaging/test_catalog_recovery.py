"""目录恢复证据的离线回归：HTTP/SQL/进程全部使用依赖替身。"""

from contextlib import ExitStack
import copy
import json
import subprocess
from pathlib import Path
import unittest
from unittest.mock import patch

import ci_rehearsal as rehearsal

SITE_IDS = ['11111111-1111-4111-8111-111111111111', '22222222-2222-4222-8222-222222222222']
NEW_TABLES = ('catalog_groups', 'catalog_lines', 'catalog_group_tags', 'catalog_categories', 'catalog_tags')


class CatalogHTTP:
    def __init__(self):
        self.fixture = rehearsal.catalog_fixture(SITE_IDS)
        self.details = {}
        for site in self.fixture['sites']:
            groups = []
            for group in self.fixture['groups']:
                if group['site_id'] != site['id']:
                    continue
                row = {key: value for key, value in group.items() if key not in {'site_id', 'upstream_key'}}
                row['lines'] = [{key: value for key, value in line.items() if key != 'version'}
                                for line in self.fixture['lines'] if line['group_id'] == group['id']]
                row['suggested_tag_keys'] = []
                groups.append(row)
            self.details[site['id']] = {'site': copy.deepcopy(site), 'groups': groups, 'sources': []}
        self.sites = {'total': 2, 'items': copy.deepcopy(self.fixture['sites'])}
        self.tags = {'items': copy.deepcopy(self.fixture['tags'])}
        self.calls = []
        self.actor = None
        self.created = 0
        self.rule = 0

    def __enter__(self):
        return self

    def __exit__(self, *args):
        return False

    def login(self, secret, login='package_admin'):
        self.actor = login

    def request(self, method, path, body=None, expected=200, **kwargs):
        self.calls.append((method, path, copy.deepcopy(body), expected))
        if expected in {401, 403}:
            return expected, {}
        if path.endswith('/logout'):
            self.actor = None
            return 204, {}
        if path == '/api/v1/intake/rules':
            if method == 'POST':
                self.rule += 1
                return 201, {'id': f'rule{self.rule}'}
            return 200, {'items': [{'id': 'rule1'}] + ([] if self.actor == 'package_reader' else [{'id': 'rule2'}])}
        if path == '/api/v1/catalog/sites':
            if method == 'POST':
                identity = SITE_IDS[self.created]
                self.created += 1
                return 201, {'id': identity}
            return 200, self.sites
        if path == '/api/v1/catalog/tags':
            return expected, self.tags
        if path.endswith('/classification'):
            return 200, self.details[SITE_IDS[0]]
        if path.startswith('/api/v1/catalog/sites/'):
            return 200, self.details[path.rsplit('/', 1)[1]]
        if path == '/':
            return 200, b'<div id="app"></div><script src="/assets/app.js"></script>'
        if expected in {403, 404}:
            return expected, {}
        raise AssertionError('UNEXPECTED_MOCK_REQUEST')


def state_for(server):
    return {'catalog_fixture': copy.deepcopy(server.fixture), 'admin_secret': 'memory-only',
            'allowed_rule': 'rule1', 'denied_rule': 'rule2',
            'old_root': 'old-archive', 'new_root': 'candidate-archive', 'restore_root': 'old-rollback',
            'package_old': 'old-config', 'package_upgrade': 'upgrade-config', 'package_restore': 'restore-config',
            'backup_snapshot': {key: 'same' for key in NEW_TABLES},
            'backup_public_snapshot': {key: 'public' for key in NEW_TABLES}, 'seeded_identities': {}}


class CatalogReadTest(unittest.TestCase):
    def test_valid_old_and_candidate_shared_shapes_and_exact_relations(self):
        for candidate in (False, True):
            server = CatalogHTTP()
            if candidate:
                for detail in server.details.values():
                    detail['source_history_count'] = 0
                    detail['sources'] = [{'candidate_only': True}]
                    for group in detail['groups']:
                        group['suggested_tag_keys'] = [{'record_kind': 'candidate_suggestion'}]
            rehearsal.verify_business(server, state_for(server))
            requests = [(method, path, expected) for method, path, _, expected in server.calls]
            for identity in SITE_IDS:
                self.assertIn(('GET', '/api/v1/catalog/sites/' + identity, 200), requests)
            self.assertIn(('GET', '/api/v1/intake/rules/rule2', 403), requests)
            self.assertEqual(server.actor, None)

    def test_group_missing_extra_moved_version_listing_or_confirmation_fails(self):
        for field, value in [('id', 'wrong'), ('version', 3), ('listed', False),
                             ('category_key', None), ('confirmed_tag_keys', []), ('name', 'wrong')]:
            server = CatalogHTTP()
            server.details[SITE_IDS[0]]['groups'][0][field] = value
            with self.subTest(field=field), self.assertRaisesRegex(RuntimeError, '^CATALOG_GROUPS_MISMATCH$'):
                rehearsal.verify_catalog(server, server.fixture)
        for mode in ('missing', 'extra', 'moved', 'tag_wrong_group'):
            server = CatalogHTTP()
            groups = server.details[SITE_IDS[0]]['groups']
            if mode == 'missing':
                groups.pop()
            elif mode == 'extra':
                groups.append(copy.deepcopy(groups[0]))
            elif mode == 'moved':
                server.details[SITE_IDS[1]]['groups'].append(groups.pop())
            else:
                groups[1]['confirmed_tag_keys'] = ['package_tag']
            with self.subTest(mode=mode), self.assertRaisesRegex(RuntimeError, '^CATALOG_GROUPS_MISMATCH$'):
                rehearsal.verify_catalog(server, server.fixture)

    def test_model_missing_extra_drift_or_cross_site_association_fails_with_same_site(self):
        for field, value in [('id', 'wrong'), ('model_key', 'changed'), ('model_name', 'changed'),
                             ('listed', False), ('site_id', SITE_IDS[1]), ('group_id', 'package_group_1'),
                             ('group_name', 'changed'), ('group_listed', False), ('confirmed_tag_keys', []),
                             ('category_key', None), ('authorization_state', 'authorized')]:
            server = CatalogHTTP()
            server.details[SITE_IDS[0]]['groups'][0]['lines'][0][field] = value
            with self.subTest(field=field), self.assertRaisesRegex(RuntimeError, '^CATALOG_LINES_MISMATCH$'):
                rehearsal.verify_catalog(server, server.fixture)
        for mode in ('missing', 'extra', 'moved'):
            server = CatalogHTTP()
            lines = server.details[SITE_IDS[0]]['groups'][0]['lines']
            if mode == 'missing':
                lines.clear()
            elif mode == 'extra':
                lines.append(copy.deepcopy(lines[0]))
            else:
                server.details[SITE_IDS[1]]['groups'][0]['lines'].append(lines.pop())
            with self.subTest(mode=mode), self.assertRaisesRegex(RuntimeError, '^CATALOG_LINES_MISMATCH$'):
                rehearsal.verify_catalog(server, server.fixture)

    def test_exact_sites_and_tag_definitions_not_string_presence(self):
        for mode, code in [('site_missing', 'SITES'), ('site_extra', 'SITES'), ('site_url', 'SITES'),
                           ('tag_missing', 'TAGS'), ('tag_extra', 'TAGS'), ('tag_definition', 'TAGS')]:
            server = CatalogHTTP()
            if mode == 'site_missing':
                server.sites['items'].pop()
            elif mode == 'site_extra':
                server.sites['items'].append(copy.deepcopy(server.sites['items'][0]))
            elif mode == 'site_url':
                server.sites['items'][0]['entry_url'] += '/wrong'
            elif mode == 'tag_missing':
                server.tags['items'].clear()
            elif mode == 'tag_extra':
                server.tags['items'].append(copy.deepcopy(server.tags['items'][0]))
            else:
                server.tags['items'][0]['match_prompt'] = 'changed'
            # 旧实现仍会看到同一 package.invalid 字串；新实现必须拒绝。
            self.assertIn('package.invalid', json.dumps(server.sites))
            with self.subTest(mode=mode), self.assertRaisesRegex(RuntimeError, f'^CATALOG_{code}_MISMATCH$'):
                rehearsal.verify_catalog(server, server.fixture)

    def test_nested_site_mismatch_and_malformed_dto_are_fixed_codes(self):
        for mutation, code in [('site', 'CATALOG_SITE_MISMATCH'), ('groups', 'CATALOG_GROUPS_MISMATCH'),
                               ('lines', 'CATALOG_LINES_MISMATCH')]:
            server = CatalogHTTP()
            detail = server.details[SITE_IDS[0]]
            if mutation == 'site':
                detail['site']['id'] = SITE_IDS[1]
            elif mutation == 'groups':
                detail['groups'] = None
            else:
                del detail['groups'][0]['lines']
            with self.subTest(mutation=mutation), self.assertRaisesRegex(RuntimeError, '^' + code + '$'):
                rehearsal.verify_catalog(server, server.fixture)

    def test_transport_error_never_exposes_path_body_or_secret(self):
        server = CatalogHTTP()
        original = server.request
        def request(method, path, *args, **kwargs):
            if path.endswith(SITE_IDS[0]):
                raise RuntimeError('private transcript\nhttps://secret.invalid/' + SITE_IDS[0])
            return original(method, path, *args, **kwargs)
        with patch.object(server, 'request', side_effect=request), self.assertRaisesRegex(RuntimeError, '^CATALOG_READ_FAILED$'):
            rehearsal.verify_catalog(server, server.fixture)


class CatalogSeedTest(unittest.TestCase):
    def test_explicit_sql_and_real_classification_only_intended_group(self):
        server = CatalogHTTP()
        with patch.object(rehearsal, 'sql') as sql:
            fixture = rehearsal.seed_catalog(server)
        self.assertEqual(fixture, server.fixture)
        self.assertEqual([g['confirmed_tag_keys'] for g in fixture['groups']], [['package_tag'], [], []])
        self.assertEqual([g['version'] for g in fixture['groups']], [2, 1, 1])
        self.assertEqual([line['version'] for line in fixture['lines']], [1, 1, 1])
        query, database = sql.call_args.args
        self.assertEqual(database, 'package_old')
        self.assertIn('BEGIN;', query)
        self.assertTrue(query.endswith('COMMIT;'))
        chunks = query.split('$fixture$')
        groups, lines = json.loads(chunks[1]), json.loads(chunks[3])
        self.assertEqual([g['site_id'] for g in groups], [SITE_IDS[0], SITE_IDS[0], SITE_IDS[1]])
        self.assertEqual([line['group_id'] for line in lines], [g['id'] for g in groups])
        self.assertNotIn('catalog_group_tags', query)
        self.assertEqual(server.calls[-1], ('PUT', '/api/v1/catalog/groups/package_group_0/classification',
                                          {'category_key': 'codex', 'tag_keys': ['package_tag'], 'expected_version': 1}, 200))
        self.assertFalse(any(path.endswith('/groups') or path.endswith('/lines') for _, path, _, _ in server.calls))

    def test_bad_identity_or_write_error_cannot_reach_snapshot(self):
        for bad in ['not-a-uuid', "quote';secret", SITE_IDS[0]]:
            server = CatalogHTTP()
            with patch.object(server, 'request', side_effect=[(201, {'id': SITE_IDS[0]}), (201, {'id': bad})]), \
                 patch.object(rehearsal, 'sql') as sql, self.assertRaisesRegex(RuntimeError, '^CATALOG_SEED_FAILED$'):
                rehearsal.seed_catalog(server)
            sql.assert_not_called()
        server = CatalogHTTP()
        with patch.object(rehearsal, 'sql', side_effect=RuntimeError('private body\nsecret')), \
             self.assertRaisesRegex(RuntimeError, '^CATALOG_SEED_FAILED$'):
            rehearsal.seed_catalog(server)
        self.assertFalse(any(method == 'PUT' for method, _, _, _ in server.calls))


class CatalogSnapshotTest(unittest.TestCase):
    def test_all_new_ordered_shared_projections_and_existing_protection_remain(self):
        with patch.object(rehearsal, 'sql', return_value='[]') as sql:
            result = rehearsal.snapshot('package_old', cross_version=True)
        queries = [call.args[0] for call in sql.call_args_list]
        self.assertTrue(set(NEW_TABLES).issubset(result))
        self.assertTrue({'catalog', 'users', 'instances', 'targets', 'grants', 'rules', 'scopes',
                         'auth_audit', 'business_audit'}.issubset(result))
        for table in NEW_TABLES:
            query = next(query for query in queries if 'FROM ' + table + ' ' in query)
            self.assertIn('ORDER BY', query)
            self.assertNotIn('SELECT *', query)
            for excluded in ('intake_created_xid', 'current_quote_id', 'positive_examples', 'negative_examples'):
                self.assertNotIn(excluded, query)
        self.assertTrue(any('SELECT id,group_id,model_key,model_name,listed,version FROM catalog_lines' in q for q in queries))

    def test_each_new_table_drift_changes_both_full_and_public_digest(self):
        for table in NEW_TABLES:
            def query(statement, database):
                return '[1]' if database == 'changed' and 'FROM ' + table + ' ' in statement else '[]'
            for public in (False, True):
                with self.subTest(table=table, public=public), patch.object(rehearsal, 'sql', side_effect=query):
                    self.assertNotEqual(rehearsal.snapshot('old', cross_version=public)[table],
                                        rehearsal.snapshot('changed', cross_version=public)[table])


class RecoveryFlowTest(unittest.TestCase):
    def context(self, server, snapshots):
        stack = ExitStack()
        self.addCleanup(stack.close)
        stack.enter_context(patch.object(rehearsal, 'db', return_value=b'not-a-dump'))
        stack.enter_context(patch.object(Path, 'read_bytes', return_value=b'not-a-dump'))
        stack.enter_context(patch.object(rehearsal, 'run_install'))
        stack.enter_context(patch.object(rehearsal, 'verify_setup_versions'))
        stack.enter_context(patch.object(rehearsal, 'snapshot', side_effect=snapshots))
        constructor = stack.enter_context(patch.object(rehearsal, 'Server', return_value=server))
        emit = stack.enter_context(patch.object(rehearsal, 'emit'))
        return constructor, emit

    def test_upgrade_and_old_recovery_use_exact_cookie_detail(self):
        for stage, root, cfg, port in [('upgrade', 'candidate-archive', 'upgrade-config', 18082),
                                      ('recovery', 'old-rollback', 'restore-config', 18083)]:
            server = CatalogHTTP()
            state = state_for(server)
            values = [state['backup_snapshot'], state['backup_public_snapshot'] if stage == 'upgrade' else state['backup_snapshot']]
            constructor, emit = self.context(server, values)
            getattr(rehearsal, stage)(state)
            constructor.assert_called_once_with(root, cfg, port)
            self.assertTrue(emit.call_args.args[1]['catalog_relationships_confirmed'])
            self.assertNotIn(SITE_IDS[0], json.dumps(emit.call_args.args[1]))
            for identity in SITE_IDS:
                self.assertTrue(any(path.endswith(identity) for _, path, _, _ in server.calls))

    def test_upgrade_and_recovery_detail_drift_cannot_pass_equal_snapshots(self):
        for stage in ('upgrade', 'recovery'):
            server = CatalogHTTP()
            state = state_for(server)
            server.details[SITE_IDS[0]]['groups'][0]['lines'].clear()
            values = [state['backup_snapshot'], state['backup_public_snapshot']]
            _, emit = self.context(server, values)
            with self.subTest(stage=stage), self.assertRaisesRegex(RuntimeError, '^CATALOG_LINES_MISMATCH$'):
                getattr(rehearsal, stage)(state)
            emit.assert_not_called()

    def test_every_added_digest_is_required_before_after_upgrade_and_old_recovery(self):
        for stage, position in [('upgrade', 0), ('upgrade', 1), ('recovery', 0), ('recovery', 1)]:
            for key in NEW_TABLES:
                server = CatalogHTTP()
                state = state_for(server)
                values = [copy.deepcopy(state['backup_snapshot']), copy.deepcopy(
                    state['backup_public_snapshot'] if stage == 'upgrade' else state['backup_snapshot'])]
                del values[position][key]
                constructor, emit = self.context(server, values)
                with self.subTest(stage=stage, position=position, key=key), self.assertRaises(RuntimeError):
                    getattr(rehearsal, stage)(state)
                emit.assert_not_called()
                if stage == 'upgrade' or position == 0:
                    constructor.assert_not_called()

    def test_baseline_verifies_seed_before_both_snapshots_and_backup(self):
        for drift in (False, True):
            server = CatalogHTTP()
            state = state_for(server)
            if drift:
                server.details[SITE_IDS[0]]['groups'][0]['confirmed_tag_keys'] = []
            events = []
            with ExitStack() as stack:
                for name in ('run_install', 'initialize', 'sql', 'save', 'seeded_identities', 'emit'):
                    stack.enter_context(patch.object(rehearsal, name))
                stack.enter_context(patch.object(rehearsal, 'Server', return_value=server))
                snapshots = stack.enter_context(patch.object(rehearsal, 'snapshot', side_effect=lambda *a, **k: events.append('snapshot') or {}))
                backup = stack.enter_context(patch.object(rehearsal, 'db', side_effect=lambda *a: events.append('dump') or b''))
                stack.enter_context(patch.object(Path, 'write_bytes'))
                stack.enter_context(patch.object(Path, 'chmod'))
                if drift:
                    with self.assertRaisesRegex(RuntimeError, '^CATALOG_GROUPS_MISMATCH$'):
                        rehearsal.baseline(state)
                    snapshots.assert_not_called()
                    backup.assert_not_called()
                else:
                    rehearsal.baseline(state)
                    self.assertEqual(events, ['snapshot', 'snapshot', 'dump'])
                    self.assertEqual([c.kwargs for c in snapshots.call_args_list], [{}, {'cross_version': True}])
                    self.assertEqual(state['catalog_fixture'], server.fixture)
                    self.assertTrue(any(path.endswith(SITE_IDS[0]) for _, path, _, _ in server.calls))


class FixedSourceContractTest(unittest.TestCase):
    def test_old_and_current_site_write_and_shared_dto_contract(self):
        root = Path(__file__).resolve().parent.parent
        old = subprocess.run(['git', 'show', rehearsal.BASE + ':crates/catalog/src/postgres.rs'],
                             cwd=root, capture_output=True, check=True, timeout=10).stdout.decode('utf-8')
        current = (root / 'crates/catalog/src/postgres.rs').read_text(encoding='utf-8')
        fixture = rehearsal.catalog_fixture(SITE_IDS)
        for source in (old, current):
            create = source.split('pub async fn create_site(', 1)[1].split('pub async fn collect_site(', 1)[0]
            self.assertIn('INSERT INTO catalog_sites(name,entry_url,collected) VALUES($1,$2,true)', create)
            self.assertIn('SELECT id,name,description,listed,category_key,version FROM catalog_groups', source)
            line_dto = source.split('pub struct Line {', 1)[1].split('}', 1)[0]
            self.assertNotIn('pub version:', line_dto)
            for key in fixture['lines'][0]:
                if key != 'version':
                    self.assertIn('pub ' + key + ':', line_dto)
        self.assertEqual([site['collection_state'] for site in fixture['sites']], ['collected', 'collected'])
        self.assertTrue(all(line['collection_state'] == 'collected' for line in fixture['lines']))


if __name__ == '__main__':
    unittest.main()
