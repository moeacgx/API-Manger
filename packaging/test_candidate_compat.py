"""候选迁移兼容性：内存逐查询夹具，不启动数据库或创建安装包。"""

import copy
import hashlib
import json
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch

import ci_rehearsal as rehearsal


class SnapshotTest(unittest.TestCase):
    def test_upgrade_checks_versions_before_starting_business_service(self):
        state = {'backup_snapshot': {'instances': 'full'},
                 'backup_public_snapshot': {'instances': 'public'},
                 'seeded_identities': {'users': [3, 9], 'instances': [7, 11]},
                 'new_root': 'unused', 'package_upgrade': 'unused-config'}
        with patch.object(Path, 'read_bytes', return_value=b'synthetic-not-a-dump'), \
             patch.object(rehearsal, 'db'), patch.object(rehearsal, 'run_install'), \
             patch.object(rehearsal, 'snapshot', side_effect=[state['backup_snapshot'], state['backup_public_snapshot']]) as snapshots, \
             patch.object(rehearsal, 'verify_setup_versions', side_effect=RuntimeError('UPGRADE_SETUP_VERSION_ROWS')) as versions, \
             patch.object(rehearsal, 'Server') as server:
            with self.assertRaisesRegex(RuntimeError, '^UPGRADE_SETUP_VERSION_ROWS$'):
                rehearsal.upgrade(state)
            self.assertEqual(snapshots.call_args_list[0].kwargs, {})
            self.assertEqual(snapshots.call_args_list[1].kwargs, {'cross_version': True})
            versions.assert_called_once_with('package_upgrade', 'unused', state['seeded_identities'])
            server.assert_not_called()

    def query(self, statement, database):
        if 'FROM access_instances ' in statement:
            row = {'id': 7, 'display_name': '合成实例', 'enabled': True}
            if 'SELECT *' in statement and database == 'candidate':
                row['version'] = 1
            return json.dumps([row])
        return '[]'

    def test_old_broad_projection_fails_but_public_projection_matches(self):
        with patch.object(rehearsal, 'sql', side_effect=self.query):
            self.assertNotEqual(rehearsal.snapshot('old'), rehearsal.snapshot('candidate'))
            self.assertEqual(rehearsal.snapshot('old', cross_version=True),
                             rehearsal.snapshot('candidate', cross_version=True))

    def test_same_schema_still_compares_new_instance_version(self):
        def changed(statement, database):
            result = self.query(statement, 'candidate')
            return result.replace('"version": 1', '"version": 2') if database == 'changed' else result
        with patch.object(rehearsal, 'sql', side_effect=changed):
            self.assertNotEqual(rehearsal.snapshot('candidate'), rehearsal.snapshot('changed'))

    def test_other_business_digests_remain_sensitive(self):
        for table, key in (('access_grants', 'grants'), ('intake_rule_versions', 'rules'),
                           ('intake_rule_scopes', 'scopes'), ('access_instance_targets', 'targets'),
                           ('access_audit', 'auth_audit'), ('access_business_audit', 'business_audit')):
            def changed(statement, database):
                return '[1]' if database == 'changed' and 'FROM ' + table + ' ' in statement else '[]'
            with self.subTest(table=table), patch.object(rehearsal, 'sql', side_effect=changed):
                old = rehearsal.snapshot('old', cross_version=True)
                new = rehearsal.snapshot('changed', cross_version=True)
                self.assertNotEqual(old[key], new[key])


class SetupVersionTest(unittest.TestCase):
    def setUp(self):
        self.identities = {'users': [3, 9], 'instances': [7, 11]}
        self.metadata = {'migrations': [dict(rehearsal.SETUP_MIGRATION)]}
        self.ledger = [{'version': 202612070112, 'success': True,
                        'checksum': rehearsal.SETUP_MIGRATION['sha384']}]
        self.instances = [{'id': value, 'initial_version': 1} for value in [7, 11]]
        self.users = [{'id': value, 'initial_version': 1} for value in [3, 9]]

    def check(self):
        def query(statement, database):
            self.assertEqual(database, 'candidate')
            if 'FROM _sqlx_migrations ' in statement:
                return json.dumps(self.ledger)
            if 'FROM access_instances ' in statement:
                self.assertIn('SELECT id,version AS initial_version', statement)
                self.assertNotIn('WHERE', statement)
                return json.dumps(self.instances)
            if 'FROM access_users ' in statement:
                self.assertIn('SELECT id,management_version AS initial_version', statement)
                self.assertNotIn('WHERE', statement)
                return json.dumps(self.users)
            raise AssertionError('非预期查询')
        with patch.object(Path, 'read_text', return_value=json.dumps(self.metadata)), \
             patch.object(rehearsal, 'sql', side_effect=query):
            rehearsal.verify_setup_versions('candidate', Path('unused'), self.identities)

    def test_exact_preexisting_rows_receive_documented_initial_versions(self):
        self.check()

    def test_version_drift_null_missing_and_wrong_type_rejected(self):
        for table in ('users', 'instances'):
            for value in (0, 2, None, True, '1'):
                original = copy.deepcopy(getattr(self, table))
                getattr(self, table)[0]['initial_version'] = value
                with self.subTest(table=table, value=value), self.assertRaisesRegex(RuntimeError, '^UPGRADE_SETUP_VERSION_ROWS$'):
                    self.check()
                setattr(self, table, original)

    def test_missing_extra_duplicate_or_replaced_ids_rejected(self):
        for table in ('users', 'instances'):
            original = copy.deepcopy(getattr(self, table))
            for rows in ([], original[:1], original + [{'id': 99, 'initial_version': 1}],
                         [original[0], original[0]], [{'id': 99, 'initial_version': 1}, original[1]],
                         [{'id': original[0]['id']}, original[1]]):
                setattr(self, table, rows)
                with self.subTest(table=table), self.assertRaisesRegex(RuntimeError, '^UPGRADE_SETUP_VERSION_ROWS$'):
                    self.check()
            setattr(self, table, original)

    def test_migration_contract_and_ledger_cannot_be_inferred_from_columns(self):
        good = copy.deepcopy(self.metadata)
        for rows in ([], [dict(rehearsal.SETUP_MIGRATION, name='other.sql')],
                     [dict(rehearsal.SETUP_MIGRATION, sha384='0' * 96)],
                     [dict(rehearsal.SETUP_MIGRATION)] * 2):
            self.metadata['migrations'] = rows
            with self.assertRaisesRegex(RuntimeError, '^UPGRADE_SETUP_CONTRACT$'):
                self.check()
        self.metadata = good
        for rows in ([], [dict(self.ledger[0], success=False)], [dict(self.ledger[0], checksum='0' * 96)]):
            self.ledger = rows
            with self.assertRaisesRegex(RuntimeError, '^UPGRADE_SETUP_CONTRACT$'):
                self.check()

    def test_recorded_migration_with_absent_columns_is_fixed_failure(self):
        with patch.object(Path, 'read_text', return_value=json.dumps(self.metadata)), \
             patch.object(rehearsal, 'sql', side_effect=[json.dumps(self.ledger), RuntimeError('private SQL row/credential')]):
            with self.assertRaisesRegex(RuntimeError, '^UPGRADE_SETUP_VERSION_ROWS$'):
                rehearsal.verify_setup_versions('candidate', Path('unused'), self.identities)

    def test_seed_collection_is_complete_and_not_based_on_candidate_rows(self):
        rows = [{'id': 3, 'login': 'package_admin'}, {'id': 9, 'login': 'package_reader'}]
        with patch.object(rehearsal, 'sql', side_effect=[json.dumps(rows), '[7,11]']):
            self.assertEqual(rehearsal.seeded_identities('old'), self.identities)
        for users, instances in ((rows[:1], [7,11]), (rows, []), (rows, [7,7]),
                                 (rows + [{'id': 20, 'login': 'unexpected'}], [7,11])):
            with patch.object(rehearsal, 'sql', side_effect=[json.dumps(users), json.dumps(instances)]):
                with self.assertRaisesRegex(RuntimeError, '^UPGRADE_SEED_IDENTITY$'):
                    rehearsal.seeded_identities('old')

    def test_pinned_contract_matches_actual_candidate_migration(self):
        root = Path(__file__).resolve().parent.parent
        data = subprocess.check_output(['git', 'show',
            'a6189bc13a315ba2fd04df625e6bfad3d157cb55:migrations/' + rehearsal.SETUP_MIGRATION['name']], cwd=root)
        self.assertEqual(hashlib.sha384(data).hexdigest(), rehearsal.SETUP_MIGRATION['sha384'])
        self.assertIn(b'access_users ADD COLUMN management_version bigint NOT NULL DEFAULT 1', data)
        self.assertIn(b'access_instances ADD COLUMN version bigint NOT NULL DEFAULT 1', data)


if __name__ == '__main__':
    unittest.main()
