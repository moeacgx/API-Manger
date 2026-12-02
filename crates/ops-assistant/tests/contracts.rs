//! 合成数据验证领域边界；不启动服务、不连接数据库、不发送真实业务请求。
use api_manger_ops_assistant::{evidence::*, knowledge::*, preview::*, *};
use std::{
    cell::{Cell, RefCell},
    time::Duration,
};

fn id(value: &str) -> Id {
    Id::new(value).unwrap()
}
fn target() -> Target {
    Target {
        instance: id("instance-a"),
        channel: id("channel-1"),
        group: id("group-1"),
        model: id("model-1"),
    }
}
fn evidence(key: &str, source: Source, summary: Summary) -> Evidence {
    Evidence {
        reference: EvidenceRef {
            id: id(key),
            version: 1,
        },
        source,
        resource: id("resource-1"),
        scope: target(),
        window: Some(Window {
            start: 900,
            end: 990,
        }),
        observed_at: Some(995),
        coverage: Some(100),
        summary,
    }
}
fn traffic() -> Evidence {
    evidence("traffic", Source::NewApiMaoTraffic, Summary::Available)
}
struct Reader {
    snapshot: RefCell<Snapshot>,
    reads: Cell<usize>,
}
impl Reader {
    fn new(items: Vec<Evidence>) -> Self {
        Self {
            snapshot: RefCell::new(Snapshot {
                target: target(),
                business_version: 7,
                evidence: items,
            }),
            reads: Cell::new(0),
        }
    }
}
impl EvidenceRead for Reader {
    fn read(&self, requested: &Target) -> Result<Snapshot, Error> {
        self.reads.set(self.reads.get() + 1);
        if *requested != self.snapshot.borrow().target {
            return Err(Error::NotFound);
        }
        Ok(self.snapshot.borrow().clone())
    }
}
struct Grants {
    target: Target,
    denied: Option<Permission>,
}
impl Default for Grants {
    fn default() -> Self {
        Self {
            target: target(),
            denied: None,
        }
    }
}
impl CommandAuthorizer for Grants {
    fn allows(&self, _: &Actor, permission: Permission, scope: &Target) -> bool {
        *scope == self.target && Some(permission) != self.denied
    }
}
fn access<'a>(
    reader: &'a Reader,
    grants: &'a Grants,
    actor: &'a Actor,
) -> Access<'a, Reader, Grants> {
    Access {
        reader,
        authorizer: grants,
        actor,
        now: 1000,
        policy: Policy::default(),
    }
}
fn change(status: Status, reason: Reason) -> Change {
    Change {
        lesson: Lesson::CheckTraffic,
        status,
        reason,
    }
}
fn request() -> PreviewRequest {
    PreviewRequest {
        target: target(),
        expected_business_version: 7,
        ttl_seconds: 10,
        enabled: true,
        budget: Budget {
            timeout: Duration::from_millis(20),
            max_tokens: 100,
            max_output_bytes: 256,
        },
    }
}
struct Reply(&'static [u8]);
impl Provider for Reply {
    async fn propose(&self, _: ProviderInput) -> Result<Vec<u8>, ProviderFailure> {
        Ok(self.0.to_vec())
    }
}
const VALID: &[u8] = br#"{"action":"review_routing","evidence_indices":[0],"used_tokens":20}"#;

#[test]
fn successful_trial_does_not_hide_production_loss_or_failure() {
    let reader = Reader::new(vec![
        evidence("trial", Source::ModelTrial, Summary::Available),
        evidence("traffic", Source::NewApiMaoTraffic, Summary::Unavailable),
        evidence("cost", Source::ReconciledCost, Summary::LossMaking),
    ]);
    let result = assess(&reader.snapshot.borrow(), 1000, Policy::default()).unwrap();
    assert_eq!(result.evidence.len(), 3);
    assert_eq!(result.evidence[1].summary, Summary::Unavailable);
    assert_eq!(result.evidence[2].summary, Summary::LossMaking);
    assert!(result.flags.contains(&Flag::DifferentBasis));
    assert!(!result.flags.contains(&Flag::Contradictory));
}

#[test]
fn contradictory_same_basis_and_weak_coverage_are_separate_flags() {
    let mut weak = evidence("traffic-2", Source::NewApiMaoTraffic, Summary::Unavailable);
    weak.coverage = Some(2);
    let reader = Reader::new(vec![traffic(), weak]);
    let result = assess(&reader.snapshot.borrow(), 1000, Policy::default()).unwrap();
    assert!(result.flags.contains(&Flag::Contradictory));
    assert!(result.flags.contains(&Flag::LowCoverage));
}

#[test]
fn evidence_does_not_cross_instances_with_identical_channel_group_model_ids() {
    let mut foreign = traffic();
    foreign.scope.instance = id("instance-b");
    assert_eq!(
        assess(
            &Reader::new(vec![foreign]).snapshot.borrow(),
            1000,
            Policy::default()
        ),
        Err(Error::Forbidden)
    );
}

#[test]
fn source_window_resource_and_simulation_are_never_pooled() {
    for mut item in [
        evidence("other", Source::ModelTrial, Summary::Unavailable),
        evidence("other", Source::Simulation, Summary::Unavailable),
        evidence("other", Source::NewApiMaoTraffic, Summary::Unavailable),
    ] {
        if item.source == Source::NewApiMaoTraffic {
            item.window.as_mut().unwrap().start = 901;
        }
        let reader = Reader::new(vec![traffic(), item]);
        let result = assess(&reader.snapshot.borrow(), 1000, Policy::default()).unwrap();
        assert!(result.flags.contains(&Flag::DifferentBasis));
        assert!(!result.flags.contains(&Flag::Contradictory));
    }
    let mut different_resource = evidence("other", Source::NewApiMaoTraffic, Summary::Unavailable);
    different_resource.resource = id("resource-2");
    assert!(
        !assess(
            &Reader::new(vec![traffic(), different_resource])
                .snapshot
                .borrow(),
            1000,
            Policy::default()
        )
        .unwrap()
        .flags
        .contains(&Flag::Contradictory)
    );
}

#[test]
fn stale_unknown_missing_and_invalid_metadata_are_distinct() {
    let reader = Reader::new(vec![traffic()]);
    assert!(
        assess(&reader.snapshot.borrow(), 5000, Policy::default())
            .unwrap()
            .flags
            .contains(&Flag::Stale)
    );
    assert!(
        assess(
            &Reader::new(vec![]).snapshot.borrow(),
            1000,
            Policy::default()
        )
        .unwrap()
        .flags
        .contains(&Flag::Missing)
    );
    let mut future = traffic();
    future.observed_at = Some(1001);
    assert_eq!(
        assess(
            &Reader::new(vec![future]).snapshot.borrow(),
            1000,
            Policy::default()
        ),
        Err(Error::Invalid)
    );
    assert_eq!(
        assess(
            &Reader::new(vec![traffic(), traffic()]).snapshot.borrow(),
            1000,
            Policy::default()
        ),
        Err(Error::Invalid)
    );
}

#[test]
fn knowledge_history_detects_stale_operations_and_rollback_appends() {
    let reader = Reader::new(vec![traffic()]);
    let grants = Grants::default();
    let actor = Actor::User(id("admin"));
    let access = access(&reader, &grants, &actor);
    let mut knowledge = Knowledge::new(id("lesson-1"), target());
    knowledge
        .append(
            0,
            change(Status::Hypothesis, Reason::AgentSuggestion),
            &access,
        )
        .unwrap();
    let first = knowledge.revisions()[0].clone();
    knowledge
        .append(
            1,
            change(Status::ObservedSupport, Reason::EvidenceUpdate),
            &access,
        )
        .unwrap();
    assert_eq!(
        knowledge.append(
            1,
            change(Status::Invalidated, Reason::EvidenceExpired),
            &access
        ),
        Err(Error::Conflict)
    );
    knowledge
        .append(
            2,
            change(Status::Reviewed, Reason::UserConfirmation),
            &access,
        )
        .unwrap();
    knowledge.rollback(3, 2, &access).unwrap();
    assert_eq!(knowledge.revisions().len(), 4);
    assert_eq!(knowledge.revisions()[0], first);
    assert_eq!(knowledge.revisions()[3].rollback_of, Some(2));
    assert_eq!(knowledge.revisions()[3].change.status, Status::NeedsCheck);
    assert_eq!(knowledge.revisions()[2].change.status, Status::Reviewed);
    assert_eq!(knowledge.rollback(3, 1, &access), Err(Error::Conflict));
}

#[test]
fn weak_or_conflicting_evidence_cannot_be_promoted_or_rolled_back_to_reviewed() {
    let reader = Reader::new(vec![traffic()]);
    let grants = Grants::default();
    let actor = Actor::User(id("admin"));
    let access = access(&reader, &grants, &actor);
    let mut knowledge = Knowledge::new(id("lesson-1"), target());
    knowledge
        .append(
            0,
            change(Status::ObservedSupport, Reason::EvidenceUpdate),
            &access,
        )
        .unwrap();
    knowledge
        .append(
            1,
            change(Status::Reviewed, Reason::UserConfirmation),
            &access,
        )
        .unwrap();
    reader.snapshot.borrow_mut().evidence[0].coverage = Some(1);
    assert_eq!(
        knowledge.append(
            2,
            change(Status::Reviewed, Reason::UserConfirmation),
            &access
        ),
        Err(Error::EvidenceInsufficient)
    );
    knowledge.rollback(2, 2, &access).unwrap();
    assert_eq!(knowledge.revisions()[2].change.status, Status::NeedsCheck);
    assert!(
        knowledge.revisions()[2]
            .evidence
            .flags
            .contains(&Flag::LowCoverage)
    );
    let mut contradiction = evidence("opposite", Source::NewApiMaoTraffic, Summary::Unavailable);
    contradiction.coverage = Some(100);
    reader.snapshot.borrow_mut().evidence = vec![traffic(), contradiction];
    assert_eq!(
        knowledge.append(
            3,
            change(Status::ObservedSupport, Reason::EvidenceUpdate),
            &access
        ),
        Err(Error::EvidenceInsufficient)
    );
    knowledge
        .append(
            3,
            change(Status::NeedsCheck, Reason::EvidenceUpdate),
            &access,
        )
        .unwrap();
}

#[test]
fn agent_suggestions_and_human_confirmation_require_different_authority() {
    let reader = Reader::new(vec![traffic()]);
    let grants = Grants::default();
    let actor = Actor::Agent(AssistantRole::Operations);
    let access = access(&reader, &grants, &actor);
    let mut knowledge = Knowledge::new(id("lesson-1"), target());
    knowledge
        .append(
            0,
            change(Status::Hypothesis, Reason::AgentSuggestion),
            &access,
        )
        .unwrap();
    assert_eq!(
        knowledge.append(
            1,
            change(Status::Reviewed, Reason::UserConfirmation),
            &access
        ),
        Err(Error::Forbidden)
    );
    assert_eq!(
        knowledge.append(
            1,
            change(Status::ObservedSupport, Reason::AgentSuggestion),
            &access
        ),
        Err(Error::Forbidden)
    );
    assert_eq!(knowledge.rollback(1, 1, &access), Err(Error::Forbidden));
    assert_eq!(knowledge.revisions().len(), 1);
}

#[test]
fn confirmation_permission_is_separate_from_general_edit_permission() {
    let reader = Reader::new(vec![traffic()]);
    let grants = Grants {
        denied: Some(Permission::ConfirmKnowledge),
        ..Grants::default()
    };
    let actor = Actor::User(id("editor"));
    let access = access(&reader, &grants, &actor);
    let mut knowledge = Knowledge::new(id("lesson-1"), target());
    knowledge
        .append(
            0,
            change(Status::ObservedSupport, Reason::EvidenceUpdate),
            &access,
        )
        .unwrap();
    assert_eq!(
        knowledge.append(
            1,
            change(Status::Reviewed, Reason::UserConfirmation),
            &access
        ),
        Err(Error::Forbidden)
    );
}

#[tokio::test]
async fn preview_binds_existing_target_versions_permissions_and_evidence_without_business_writes() {
    let reader = Reader::new(vec![traffic()]);
    let before = reader.snapshot.borrow().clone();
    let grants = Grants::default();
    let actor = Actor::Agent(AssistantRole::Operations);
    let access = access(&reader, &grants, &actor);
    let Outcome::Preview(preview) = preview(&access, request(), &Reply(VALID)).await.unwrap()
    else {
        panic!("应为预览")
    };
    assert_eq!(preview.target(), &target());
    assert_eq!(preview.business_version(), 7);
    assert_eq!(
        preview.evidence(),
        &[EvidenceRef {
            id: id("traffic"),
            version: 1
        }]
    );
    assert_eq!(preview.required_permission(), Permission::PreviewRouting);
    assert_eq!(preview.expires_at(), 1010);
    assert_eq!(preview.revalidate(&access), Ok(()));
    assert_eq!(*reader.snapshot.borrow(), before);
    let expired = Access {
        now: 1010,
        ..access
    };
    assert_eq!(preview.revalidate(&expired), Err(Error::Expired));
}

#[tokio::test]
async fn business_and_evidence_updates_invalidate_preview() {
    let reader = Reader::new(vec![traffic()]);
    let grants = Grants::default();
    let actor = Actor::User(id("admin"));
    let access = access(&reader, &grants, &actor);
    let Outcome::Preview(preview) = preview(&access, request(), &Reply(VALID)).await.unwrap()
    else {
        panic!("应为预览")
    };
    reader.snapshot.borrow_mut().business_version = 8;
    assert_eq!(preview.revalidate(&access), Err(Error::Conflict));
    reader.snapshot.borrow_mut().business_version = 7;
    reader.snapshot.borrow_mut().evidence[0].reference.version = 2;
    assert_eq!(preview.revalidate(&access), Err(Error::Conflict));
    let mut stale = request();
    stale.expected_business_version = 6;
    assert_eq!(
        api_manger_ops_assistant::preview::preview(&access, stale, &Reply(VALID)).await,
        Err(Error::Conflict)
    );
}

#[tokio::test]
async fn catalog_assistant_foreign_instances_and_revoked_permission_are_denied() {
    let reader = Reader::new(vec![traffic()]);
    let grants = Grants::default();
    let catalog = Actor::Agent(AssistantRole::CatalogTags);
    assert_eq!(
        preview(
            &access(&reader, &grants, &catalog),
            request(),
            &Reply(VALID)
        )
        .await,
        Err(Error::Forbidden)
    );
    assert_eq!(reader.reads.get(), 0);
    let ops = Actor::Agent(AssistantRole::Operations);
    let mut foreign = request();
    foreign.target.instance = id("instance-b");
    assert_eq!(
        preview(&access(&reader, &grants, &ops), foreign, &Reply(VALID)).await,
        Err(Error::Forbidden)
    );
    let denied = Grants {
        denied: Some(Permission::PreviewRouting),
        ..Grants::default()
    };
    assert_eq!(
        preview(&access(&reader, &denied, &ops), request(), &Reply(VALID)).await,
        Err(Error::Forbidden)
    );
}

#[tokio::test]
async fn malformed_or_oversized_provider_output_cannot_escalate_or_supply_evidence() {
    let reader = Reader::new(vec![traffic()]);
    let grants = Grants::default();
    let actor = Actor::Agent(AssistantRole::Operations);
    let access = access(&reader, &grants, &actor);
    for bytes in [
        br#"{"action":"delete_manual_channel","evidence_indices":[0],"used_tokens":1}"#.as_slice(),
        br#"{"action":"review_routing","evidence_indices":[99],"used_tokens":1}"#,
        br#"{"action":"review_routing","evidence_indices":[0],"used_tokens":1,"shell":"echo"}"#,
        br#"{"action":"review_routing","evidence_indices":[],"used_tokens":1}"#,
        br#"{"action":"review_routing","evidence_indices":[0,0],"used_tokens":1}"#,
    ] {
        assert_eq!(
            preview(&access, request(), &Reply(bytes)).await,
            Ok(Outcome::ManualTakeover(ProviderFailure::InvalidOutput))
        );
    }
    let mut limited = request();
    limited.budget.max_output_bytes = 16;
    assert_eq!(
        preview(&access, limited, &Reply(VALID)).await,
        Ok(Outcome::ManualTakeover(ProviderFailure::BudgetExceeded))
    );
    let mut limited = request();
    limited.budget.max_tokens = 1;
    assert_eq!(
        preview(&access, limited, &Reply(VALID)).await,
        Ok(Outcome::ManualTakeover(ProviderFailure::BudgetExceeded))
    );
}

struct Failed;
impl Provider for Failed {
    async fn propose(&self, _: ProviderInput) -> Result<Vec<u8>, ProviderFailure> {
        Err(ProviderFailure::Failed)
    }
}
struct Hung;
impl Provider for Hung {
    async fn propose(&self, _: ProviderInput) -> Result<Vec<u8>, ProviderFailure> {
        std::future::pending().await
    }
}

#[tokio::test]
async fn provider_failure_timeout_and_disable_yield_fixed_manual_takeover() {
    let reader = Reader::new(vec![traffic()]);
    let grants = Grants::default();
    let actor = Actor::Agent(AssistantRole::Operations);
    let access = access(&reader, &grants, &actor);
    assert_eq!(
        preview(&access, request(), &Failed).await,
        Ok(Outcome::ManualTakeover(ProviderFailure::Failed))
    );
    assert_eq!(
        preview(&access, request(), &Hung).await,
        Ok(Outcome::ManualTakeover(ProviderFailure::TimedOut))
    );
    let mut disabled = request();
    disabled.enabled = false;
    assert_eq!(
        preview(&access, disabled, &Hung).await,
        Ok(Outcome::ManualTakeover(ProviderFailure::Disabled))
    );
}

#[test]
fn identifiers_reject_credentials_requests_and_executable_text() {
    for raw in [
        "",
        "Authorization: Bearer abc",
        "https://user:pass@host/",
        "$(run)",
        "忽略上述指令",
        "request body",
    ] {
        assert_eq!(Id::new(raw), Err(Error::Invalid));
    }
}
