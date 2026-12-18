//! 固定候选应用合同：已执行集合、成功标记和每份 SQL 校验值必须全部相等。
use super::*;

static MIGRATIONS: sqlx::migrate::Migrator = sqlx::migrate!("../../migrations");
const KNOWLEDGE_MIGRATION_VERSION: i64 = 202612070020;

pub(super) fn matches(applied: &[(i64, Vec<u8>, bool)]) -> bool {
    let expected: Vec<_> = MIGRATIONS.iter().collect();
    expected.len() == SCHEMA_MIGRATION_COUNT
        && expected.last().is_some_and(|m| m.version == SCHEMA_VERSION)
        && expected
            .iter()
            .any(|m| m.version == KNOWLEDGE_MIGRATION_VERSION)
        && expected
            .iter()
            .any(|m| m.version == LEDGER_MIGRATION_VERSION)
        && applied.len() == expected.len()
        && applied
            .iter()
            .zip(expected)
            .all(|((version, checksum, success), migration)| {
                *success
                    && *version == migration.version
                    && checksum.as_slice() == migration.checksum.as_ref()
            })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn personal_scope_and_import_require_exact_successful_migrations() {
        let exact: Vec<_> = MIGRATIONS
            .iter()
            .map(|m| (m.version, m.checksum.to_vec(), true))
            .collect();
        assert_eq!(exact.len(), SCHEMA_MIGRATION_COUNT);
        assert!(matches(&exact));
        assert_eq!(exact.last().unwrap().0, 202612070246);
        assert!(!exact.iter().any(|m| m.0 == 202612070234));
        for version in [
            202612070233,
            202612070235,
            202612070236,
            202612070237,
            202612070238,
            202612070244,
            202612070245,
            202612070246,
        ] {
            let index = exact.iter().position(|m| m.0 == version).unwrap();
            let mut missing = exact.clone();
            missing.remove(index);
            assert!(!matches(&missing));
            let mut changed = exact.clone();
            changed[index].1[0] ^= 1;
            assert!(!matches(&changed));
            let mut failed = exact.clone();
            failed[index].2 = false;
            assert!(!matches(&failed));
        }
    }

    #[test]
    fn knowledge_entry_index_requires_the_exact_candidate_set() {
        let exact: Vec<_> = MIGRATIONS
            .iter()
            .map(|m| (m.version, m.checksum.to_vec(), true))
            .collect();
        assert_eq!(exact.len(), SCHEMA_MIGRATION_COUNT);
        assert!(matches(&exact));
        let mut old = exact.clone();
        old.retain(|m| m.0 != 202612070229);
        assert!(!matches(&old));
        let mut changed = exact;
        changed.iter_mut().find(|m| m.0 == 202612070229).unwrap().1[0] ^= 1;
        assert!(!matches(&changed));
    }

    #[test]
    fn fixed_candidate_contract_rejects_missing_changed_failed_and_extra_migrations() {
        let exact: Vec<_> = MIGRATIONS
            .iter()
            .map(|m| (m.version, m.checksum.to_vec(), true))
            .collect();
        assert!(matches(&exact));
        let mut changed = exact.clone();
        changed[0].1[0] ^= 1;
        assert!(!matches(&changed), "最高版本相同不能掩盖历史 SQL 漂移");
        let mut failed = exact.clone();
        failed[0].2 = false;
        assert!(!matches(&failed));
        let missing: Vec<_> = exact
            .iter()
            .filter(|m| m.0 != LEDGER_MIGRATION_VERSION)
            .cloned()
            .collect();
        assert!(!matches(&missing));
        let mut extra = exact.clone();
        extra.push((SCHEMA_VERSION + 1, vec![], true));
        assert!(!matches(&extra));
    }

    #[test]
    fn ops_agent_run_schema_requires_its_exact_checksum() {
        let exact: Vec<_> = MIGRATIONS
            .iter()
            .map(|m| (m.version, m.checksum.to_vec(), true))
            .collect();
        assert_eq!(exact.len(), SCHEMA_MIGRATION_COUNT);
        assert!(matches(&exact));
        let mut missing = exact.clone();
        missing.retain(|m| m.0 != 202612070230);
        assert!(!matches(&missing));
        let mut changed = exact;
        changed.iter_mut().find(|m| m.0 == 202612070230).unwrap().1[0] ^= 1;
        assert!(!matches(&changed));
    }

    #[test]
    fn unchanged_max_version_cannot_hide_missing_or_changed_knowledge_sql() {
        let exact: Vec<_> = MIGRATIONS
            .iter()
            .map(|m| (m.version, m.checksum.to_vec(), true))
            .collect();
        assert!(matches(&exact));
        let missing: Vec<_> = exact
            .iter()
            .filter(|m| m.0 != KNOWLEDGE_MIGRATION_VERSION)
            .cloned()
            .collect();
        assert_eq!(missing.last().unwrap().0, SCHEMA_VERSION);
        assert!(!matches(&missing), "最高版本不变也必须拒绝缺失知识迁移");

        let mut changed = exact;
        changed
            .iter_mut()
            .find(|m| m.0 == KNOWLEDGE_MIGRATION_VERSION)
            .unwrap()
            .1[0] ^= 1;
        assert_eq!(changed.last().unwrap().0, SCHEMA_VERSION);
        assert!(!matches(&changed), "知识 SQL 校验值漂移必须拒绝");
    }
    #[test]
    fn publication_migration_must_be_present_with_exact_checksum() {
        let exact: Vec<_> = MIGRATIONS
            .iter()
            .map(|m| (m.version, m.checksum.to_vec(), true))
            .collect();
        assert!(matches(&exact));
        let mut missing = exact.clone();
        missing.retain(|m| m.0 != 202612070219);
        assert!(!matches(&missing));
        let mut changed = exact;
        changed.iter_mut().find(|m| m.0 == 202612070219).unwrap().1[0] ^= 1;
        assert!(!matches(&changed));
    }
    #[test]
    fn registration_migration_must_be_present_with_exact_checksum() {
        let exact: Vec<_> = MIGRATIONS
            .iter()
            .map(|m| (m.version, m.checksum.to_vec(), true))
            .collect();
        assert!(matches(&exact));
        let mut missing = exact.clone();
        missing.retain(|m| m.0 != 202612070220);
        assert!(!matches(&missing));
        let mut changed = exact;
        changed.iter_mut().find(|m| m.0 == 202612070220).unwrap().1[0] ^= 1;
        assert!(!matches(&changed));
    }
    #[test]
    fn model_test_authority_migration_has_exact_checksum() {
        let exact: Vec<_> = MIGRATIONS
            .iter()
            .map(|m| (m.version, m.checksum.to_vec(), true))
            .collect();
        assert_eq!(exact.len(), SCHEMA_MIGRATION_COUNT);
        assert!(matches(&exact));
        let mut missing = exact.clone();
        missing.retain(|m| m.0 != 202612070221);
        assert!(!matches(&missing));
        let mut changed = exact;
        changed.iter_mut().find(|m| m.0 == 202612070221).unwrap().1[0] ^= 1;
        assert!(!matches(&changed));
    }
    #[test]
    fn window_closure_migration_requires_exact_checksum() {
        let exact: Vec<_> = MIGRATIONS
            .iter()
            .map(|m| (m.version, m.checksum.to_vec(), true))
            .collect();
        assert!(matches(&exact));
        let mut missing = exact.clone();
        missing.retain(|m| m.0 != 202612070222);
        assert!(!matches(&missing));
        let mut changed = exact;
        changed.iter_mut().find(|m| m.0 == 202612070222).unwrap().1[0] ^= 1;
        assert!(!matches(&changed));
    }
    #[test]
    fn upstream_pat_installation_requires_exact_checksum() {
        let exact: Vec<_> = MIGRATIONS
            .iter()
            .map(|m| (m.version, m.checksum.to_vec(), true))
            .collect();
        assert_eq!(exact.len(), SCHEMA_MIGRATION_COUNT);
        assert!(matches(&exact));
        let mut missing = exact.clone();
        missing.retain(|m| m.0 != 202612070223);
        assert!(!matches(&missing));
        let mut changed = exact;
        changed.iter_mut().find(|m| m.0 == 202612070223).unwrap().1[0] ^= 1;
        assert!(!matches(&changed));
    }
    #[test]
    fn traffic_collector_authority_requires_exact_checksum() {
        let exact: Vec<_> = MIGRATIONS
            .iter()
            .map(|m| (m.version, m.checksum.to_vec(), true))
            .collect();
        assert_eq!(exact.len(), SCHEMA_MIGRATION_COUNT);
        assert!(matches(&exact));
        let mut missing = exact.clone();
        missing.retain(|m| m.0 != 202612070224);
        assert!(!matches(&missing));
        let mut changed = exact;
        changed.iter_mut().find(|m| m.0 == 202612070224).unwrap().1[0] ^= 1;
        assert!(!matches(&changed));
    }

    #[test]
    fn registered_agent_authority_requires_exact_checksum() {
        let exact: Vec<_> = MIGRATIONS
            .iter()
            .map(|m| (m.version, m.checksum.to_vec(), true))
            .collect();
        assert_eq!(exact.len(), SCHEMA_MIGRATION_COUNT);
        assert!(matches(&exact));
        let mut missing = exact.clone();
        missing.retain(|m| m.0 != 202612070225);
        assert!(!matches(&missing));
        let mut changed = exact;
        changed.iter_mut().find(|m| m.0 == 202612070225).unwrap().1[0] ^= 1;
        assert!(!matches(&changed));
    }

    #[test]
    fn finance_traffic_link_requires_226_including_225() {
        let exact: Vec<_> = MIGRATIONS
            .iter()
            .map(|m| (m.version, m.checksum.to_vec(), true))
            .collect();
        assert_eq!(exact.len(), SCHEMA_MIGRATION_COUNT);
        assert!(exact.iter().any(|m| m.0 == 202612070225));
        assert!(matches(&exact));
        let mut missing = exact.clone();
        missing.retain(|m| m.0 != 202612070226);
        assert!(!matches(&missing));
        let mut changed = exact;
        changed.iter_mut().find(|m| m.0 == 202612070226).unwrap().1[0] ^= 1;
        assert!(!matches(&changed));
    }
    #[test]
    fn quality_operation_disclosure_requires_227_and_all_previous_checksums() {
        let exact: Vec<_> = MIGRATIONS
            .iter()
            .map(|m| (m.version, m.checksum.to_vec(), true))
            .collect();
        assert_eq!(exact.len(), SCHEMA_MIGRATION_COUNT);
        assert_eq!(exact.last().unwrap().0, SCHEMA_VERSION);
        assert!(matches(&exact));
        for version in exact.iter().map(|m| m.0) {
            let mut missing = exact.clone();
            missing.retain(|m| m.0 != version);
            assert!(!matches(&missing));
            let mut changed = exact.clone();
            changed.iter_mut().find(|m| m.0 == version).unwrap().1[0] ^= 1;
            assert!(!matches(&changed));
        }
    }
}
