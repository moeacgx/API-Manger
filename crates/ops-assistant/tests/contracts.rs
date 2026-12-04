//! 合成数据验证领域边界；不启动服务、不连接数据库、不发送真实业务请求。
use api_manger_ops_assistant::{evidence::*, knowledge::*, preview::*, *};
use std::{
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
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
    snapshot: Mutex<Snapshot>,
    reads: AtomicUsize,
}
impl Reader {
    fn new(items: Vec<Evidence>) -> Self {
        Self {
            snapshot: Mutex::new(Snapshot {
                target: target(),
                business_version: 7,
                evidence: items,
            }),
            reads: AtomicUsize::new(0),
        }
    }
    fn snapshot(&self) -> Snapshot {
        self.snapshot.lock().unwrap().clone()
    }
    fn update(&self, change: impl FnOnce(&mut Snapshot)) {
        change(&mut self.snapshot.lock().unwrap());
    }
}
impl EvidenceRead for Reader {
    fn read(&self, requested: &Target) -> Result<Snapshot, Error> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let snapshot = self.snapshot.lock().unwrap();
        if *requested != snapshot.target {
            return Err(Error::NotFound);
        }
        Ok(snapshot.clone())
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
        action: Action::ReviewRouting,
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

struct CountProvider {
    reply: &'static [u8],
    calls: AtomicUsize,
    input: Mutex<Option<ProviderInput>>,
    delay: Duration,
}
impl Provider for CountProvider {
    async fn propose(&self, input: ProviderInput) -> Result<Vec<u8>, ProviderFailure> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        *self.input.lock().unwrap() = Some(input);
        tokio::time::sleep(self.delay).await;
        Ok(self.reply.to_vec())
    }
}
fn count_provider(reply: &'static [u8]) -> CountProvider {
    CountProvider {
        reply,
        calls: AtomicUsize::new(0),
        input: Mutex::new(None),
        delay: Duration::ZERO,
    }
}
struct Reply(&'static [u8]);
impl Provider for Reply {
    async fn propose(&self, _: ProviderInput) -> Result<Vec<u8>, ProviderFailure> {
        Ok(self.0.to_vec())
    }
}
struct UpdateDuringCall<'a> {
    reader: &'a Reader,
    update_version: bool,
}
impl Provider for UpdateDuringCall<'_> {
    async fn propose(&self, _: ProviderInput) -> Result<Vec<u8>, ProviderFailure> {
        if self.update_version {
            self.reader
                .update(|snapshot| snapshot.business_version += 1);
        } else {
            self.reader
                .update(|snapshot| snapshot.evidence[0].reference.version += 1);
        }
        Ok(VALID.to_vec())
    }
}
const VALID: &[u8] = br#"{"action":"review_routing","evidence_indices":[0],"used_tokens":20}"#;

struct ChangeContents<'a> {
    reader: &'a Reader,
    change: fn(&mut Snapshot),
}
impl Provider for ChangeContents<'_> {
    async fn propose(&self, input: ProviderInput) -> Result<Vec<u8>, ProviderFailure> {
        assert_eq!(
            input
                .assessment
                .evidence
                .iter()
                .find(|e| e.reference.id == id("traffic"))
                .unwrap()
                .summary,
            Summary::Available
        );
        self.reader.update(self.change);
        Ok(serde_json::to_vec(&serde_json::json!({
            "action":"review_routing",
            "evidence_indices":(0..input.assessment.evidence.len()).collect::<Vec<_>>(),
            "used_tokens":20
        }))
        .unwrap())
    }
}

#[tokio::test]
async fn full_evidence_summary_change_after_provider_is_conflict() {
    let reader = Reader::new(vec![traffic()]);
    let grants = Grants::default();
    let actor = Actor::User(id("operator"));
    let result = preview(
        &access(&reader, &grants, &actor),
        request(),
        &ChangeContents {
            reader: &reader,
            change: |s| s.evidence[0].summary = Summary::Unavailable,
        },
    )
    .await;
    assert_eq!(result, Err(Error::Conflict));
}

#[tokio::test]
async fn full_evidence_coverage_change_before_use_is_conflict() {
    let reader = Reader::new(vec![traffic()]);
    let grants = Grants::default();
    let actor = Actor::User(id("operator"));
    let access = access(&reader, &grants, &actor);
    let Outcome::Preview(result) = preview(&access, request(), &Reply(VALID)).await.unwrap() else {
        panic!("应为预览")
    };
    reader.update(|s| s.evidence[0].coverage = Some(90));
    assert_eq!(result.revalidate(&access), Err(Error::Conflict));
}

#[tokio::test]
async fn full_evidence_ineligible_explanation_changes_at_both_fences_are_conflicts() {
    let changes: [fn(&mut Evidence); 6] = [
        |e| e.source = Source::ManualRecord,
        |e| e.resource = id("another-resource"),
        |e| e.window.as_mut().unwrap().start -= 1,
        |e| e.observed_at = Some(996),
        |e| e.coverage = Some(90),
        |e| e.summary = Summary::Unknown,
    ];
    for mutate in changes {
        for during_provider in [true, false] {
            let reader = Reader::new(vec![
                traffic(),
                evidence("estimate", Source::Estimate, Summary::CostEstimated),
            ]);
            let grants = Grants::default();
            let actor = Actor::User(id("operator"));
            let access = access(&reader, &grants, &actor);
            if during_provider {
                struct ChangeExplanation<'a> {
                    reader: &'a Reader,
                    mutate: fn(&mut Evidence),
                }
                impl Provider for ChangeExplanation<'_> {
                    async fn propose(
                        &self,
                        input: ProviderInput,
                    ) -> Result<Vec<u8>, ProviderFailure> {
                        assert_eq!(input.eligible_indices, vec![1]);
                        self.reader.update(|s| (self.mutate)(&mut s.evidence[1]));
                        Ok(br#"{"action":"review_routing","evidence_indices":[0,1],"used_tokens":20}"#.to_vec())
                    }
                }
                assert_eq!(
                    preview(
                        &access,
                        request(),
                        &ChangeExplanation {
                            reader: &reader,
                            mutate
                        }
                    )
                    .await,
                    Err(Error::Conflict)
                );
            } else {
                let Outcome::Preview(result) = preview(
                    &access,
                    request(),
                    &Reply(
                        br#"{"action":"review_routing","evidence_indices":[0,1],"used_tokens":20}"#,
                    ),
                )
                .await
                .unwrap() else {
                    panic!("应为预览")
                };
                reader.update(|s| mutate(&mut s.evidence[1]));
                assert_eq!(result.revalidate(&access), Err(Error::Conflict));
            }
        }
    }
}

#[tokio::test]
async fn full_evidence_unchanged_reordered_and_normal_time_progress_are_valid() {
    for reorder in [false, true] {
        let reader = Reader::new(vec![
            traffic(),
            evidence("estimate", Source::Estimate, Summary::CostEstimated),
        ]);
        let grants = Grants::default();
        let actor = Actor::User(id("operator"));
        let access = access(&reader, &grants, &actor);
        let provider = ChangeContents {
            reader: &reader,
            change: if reorder {
                |s| s.evidence.reverse()
            } else {
                |_| {}
            },
        };
        let Outcome::Preview(result) = preview(&access, request(), &provider).await.unwrap() else {
            panic!("应为预览")
        };
        reader.update(|s| s.evidence.reverse());
        assert_eq!(
            result.revalidate(&Access {
                now: 1001,
                ..access
            }),
            Ok(())
        );
    }
}

#[tokio::test]
async fn full_evidence_time_derived_flags_do_not_change_bound_content() {
    let mut live = traffic();
    live.window.as_mut().unwrap().end = 995;
    let reader = Reader::new(vec![
        live,
        evidence("estimate", Source::Estimate, Summary::CostEstimated),
    ]);
    let grants = Grants::default();
    let actor = Actor::User(id("operator"));
    let context = Access {
        policy: Policy {
            max_age_seconds: 10,
            ..Policy::default()
        },
        ..access(&reader, &grants, &actor)
    };
    let Outcome::Preview(result) = preview(
        &context,
        request(),
        &Reply(br#"{"action":"review_routing","evidence_indices":[0,1],"used_tokens":20}"#),
    )
    .await
    .unwrap() else {
        panic!("应为预览")
    };
    assert!(!result.assessment().flags.contains(&Flag::Stale));
    assert!(
        assess(&reader.snapshot(), 1001, context.policy)
            .unwrap()
            .flags
            .contains(&Flag::Stale)
    );
    assert_eq!(
        result.revalidate(&Access {
            now: 1001,
            ..context
        }),
        Ok(())
    );
    assert_eq!(
        result.revalidate(&Access {
            now: 1006,
            ..context
        }),
        Err(Error::EvidenceInsufficient)
    );
    assert_eq!(
        result.revalidate(&Access {
            now: 1010,
            ..context
        }),
        Err(Error::Expired)
    );
}

#[tokio::test]
async fn full_evidence_preserves_authorization_and_lost_qualification_errors() {
    let reader = Reader::new(vec![traffic()]);
    let grants = Grants::default();
    let actor = Actor::User(id("operator"));
    let context = access(&reader, &grants, &actor);
    let Outcome::Preview(result) = preview(&context, request(), &Reply(VALID)).await.unwrap()
    else {
        panic!("应为预览")
    };
    reader.update(|s| s.evidence[0].coverage = Some(1));
    assert_eq!(
        result.revalidate(&context),
        Err(Error::EvidenceInsufficient)
    );
    let revoked = Grants {
        denied: Some(Permission::PreviewRouting),
        ..Grants::default()
    };
    assert_eq!(
        result.revalidate(&Access {
            authorizer: &revoked,
            ..context
        }),
        Err(Error::Forbidden)
    );
    reader.update(|s| s.evidence[0] = traffic());
    assert_eq!(
        preview(
            &context,
            request(),
            &ChangeContents {
                reader: &reader,
                change: |s| s.evidence[0].coverage = Some(1),
            }
        )
        .await,
        Err(Error::EvidenceInsufficient)
    );
}

#[test]
fn successful_trial_does_not_hide_production_loss_or_failure() {
    let reader = Reader::new(vec![
        evidence("trial", Source::ModelTrial, Summary::Available),
        evidence("traffic", Source::NewApiMaoTraffic, Summary::Unavailable),
        evidence("cost", Source::ReconciledCost, Summary::LossMaking),
    ]);
    let result = assess(&reader.snapshot(), 1000, Policy::default()).unwrap();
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
    let result = assess(&reader.snapshot(), 1000, Policy::default()).unwrap();
    assert!(result.flags.contains(&Flag::Contradictory));
    assert!(result.flags.contains(&Flag::LowCoverage));
}

#[test]
fn evidence_does_not_cross_instances_with_identical_channel_group_model_ids() {
    let mut foreign = traffic();
    foreign.scope.instance = id("instance-b");
    assert_eq!(
        assess(
            &Reader::new(vec![foreign]).snapshot(),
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
        let result = assess(&reader.snapshot(), 1000, Policy::default()).unwrap();
        assert!(result.flags.contains(&Flag::DifferentBasis));
        assert!(!result.flags.contains(&Flag::Contradictory));
    }
    let mut different_resource = evidence("other", Source::NewApiMaoTraffic, Summary::Unavailable);
    different_resource.resource = id("resource-2");
    assert!(
        !assess(
            &Reader::new(vec![traffic(), different_resource]).snapshot(),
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
        assess(&reader.snapshot(), 5000, Policy::default())
            .unwrap()
            .flags
            .contains(&Flag::Stale)
    );
    assert!(
        assess(&Reader::new(vec![]).snapshot(), 1000, Policy::default())
            .unwrap()
            .flags
            .contains(&Flag::Missing)
    );
    let mut future = traffic();
    future.observed_at = Some(1001);
    assert_eq!(
        assess(
            &Reader::new(vec![future]).snapshot(),
            1000,
            Policy::default()
        ),
        Err(Error::Invalid)
    );
    assert_eq!(
        assess(
            &Reader::new(vec![traffic(), traffic()]).snapshot(),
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
    let agent = Actor::Agent(AssistantRole::Operations);
    let agent_access = access(&reader, &grants, &agent);
    let access = access(&reader, &grants, &actor);
    let mut knowledge = Knowledge::new(id("lesson-1"), target());
    knowledge
        .append(
            0,
            change(Status::Hypothesis, Reason::AgentSuggestion),
            &agent_access,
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
    reader.update(|snapshot| snapshot.evidence[0].coverage = Some(1));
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
    reader.update(|snapshot| snapshot.evidence = vec![traffic(), contradiction]);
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

#[test]
fn high_coverage_simulation_cannot_be_promoted_even_with_fresh_metadata() {
    let simulated = evidence("simulation", Source::Simulation, Summary::Available);
    let reader = Reader::new(vec![simulated]);
    let grants = Grants::default();
    let actor = Actor::User(id("admin"));
    let access = access(&reader, &grants, &actor);
    let mut knowledge = Knowledge::new(id("lesson-1"), target());
    assert_eq!(
        knowledge.append(
            0,
            change(Status::ObservedSupport, Reason::EvidenceUpdate),
            &access
        ),
        Err(Error::EvidenceInsufficient)
    );
    assert_eq!(
        knowledge.append(
            0,
            change(Status::Reviewed, Reason::UserConfirmation),
            &access
        ),
        Err(Error::EvidenceInsufficient)
    );
}

#[test]
fn estimate_and_manual_observations_are_visible_and_may_only_form_hypotheses() {
    for (source, summary) in [
        (Source::Estimate, Summary::CostEstimated),
        (Source::ManualRecord, Summary::HumanObservation),
    ] {
        let item = evidence("unverified", source, summary);
        let reader = Reader::new(vec![item]);
        let grants = Grants::default();
        let actor = Actor::Agent(AssistantRole::Operations);
        let agent_access = access(&reader, &grants, &actor);
        let mut knowledge = Knowledge::new(id("lesson-1"), target());
        knowledge
            .append(
                0,
                change(Status::Hypothesis, Reason::AgentSuggestion),
                &agent_access,
            )
            .unwrap();
        assert!(
            knowledge.revisions()[0]
                .evidence
                .flags
                .contains(&Flag::UnverifiedSource)
        );
        let human = Actor::User(id("admin"));
        let human_access = access(&reader, &grants, &human);
        let mut promoted = Knowledge::new(id("lesson-2"), target());
        assert_eq!(
            promoted.append(
                0,
                change(Status::ObservedSupport, Reason::EvidenceUpdate),
                &human_access
            ),
            Err(Error::EvidenceInsufficient)
        );
    }
}

#[test]
fn expired_evidence_can_be_invalidated_but_fresh_evidence_cannot() {
    let reader = Reader::new(vec![traffic()]);
    let grants = Grants::default();
    let actor = Actor::User(id("admin"));
    let fresh = access(&reader, &grants, &actor);
    let mut knowledge = Knowledge::new(id("lesson-1"), target());
    knowledge
        .append(
            0,
            change(Status::ObservedSupport, Reason::EvidenceUpdate),
            &fresh,
        )
        .unwrap();
    assert_eq!(
        knowledge.append(
            1,
            change(Status::Invalidated, Reason::EvidenceExpired),
            &fresh
        ),
        Err(Error::EvidenceInsufficient)
    );
    let expired = Access { now: 5000, ..fresh };
    knowledge
        .append(
            1,
            change(Status::Invalidated, Reason::EvidenceExpired),
            &expired,
        )
        .unwrap();
    assert_eq!(
        knowledge.revisions()[0].change.status,
        Status::ObservedSupport
    );
    assert_eq!(knowledge.revisions()[1].change.status, Status::Invalidated);
}

#[test]
fn expired_reason_cannot_invalidate_without_prior_supported_history() {
    let reader = Reader::new(vec![traffic()]);
    let grants = Grants::default();
    let actor = Actor::User(id("admin"));
    let expired = Access {
        now: 5000,
        ..access(&reader, &grants, &actor)
    };
    let mut knowledge = Knowledge::new(id("lesson-1"), target());
    assert_eq!(
        knowledge.append(
            0,
            change(Status::Invalidated, Reason::EvidenceExpired),
            &expired
        ),
        Err(Error::Conflict)
    );
}

#[test]
fn invalidation_requires_its_dedicated_permission() {
    let reader = Reader::new(vec![traffic()]);
    let editor = Actor::User(id("editor"));
    let edit_only = Grants {
        denied: Some(Permission::InvalidateKnowledge),
        ..Grants::default()
    };
    let mut knowledge = Knowledge::new(id("lesson-1"), target());
    knowledge
        .append(
            0,
            change(Status::ObservedSupport, Reason::EvidenceUpdate),
            &access(&reader, &Grants::default(), &editor),
        )
        .unwrap();
    let expired = Access {
        now: 5000,
        ..access(&reader, &edit_only, &editor)
    };
    assert_eq!(
        knowledge.append(
            1,
            change(Status::Invalidated, Reason::EvidenceExpired),
            &expired
        ),
        Err(Error::Forbidden)
    );
}

#[test]
fn qualified_real_basis_still_supports_knowledge_alongside_simulation_and_estimate() {
    let mut simulation = evidence("simulated", Source::Simulation, Summary::Available);
    simulation.resource = id("simulation-resource");
    let mut estimate = evidence("estimate", Source::Estimate, Summary::CostEstimated);
    estimate.resource = id("estimate-resource");
    let reader = Reader::new(vec![traffic(), simulation, estimate]);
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
    assert!(
        knowledge.revisions()[0]
            .evidence
            .flags
            .contains(&Flag::Simulated)
    );
}

#[test]
fn agent_cannot_append_invalidated_or_needs_check_with_generic_edit_grant() {
    let reader = Reader::new(vec![traffic()]);
    let grants = Grants::default();
    let actor = Actor::Agent(AssistantRole::Operations);
    let access = access(&reader, &grants, &actor);
    let mut knowledge = Knowledge::new(id("lesson-1"), target());
    assert_eq!(
        knowledge.append(
            0,
            change(Status::Invalidated, Reason::EvidenceExpired),
            &access
        ),
        Err(Error::Forbidden)
    );
    assert_eq!(
        knowledge.append(
            0,
            change(Status::NeedsCheck, Reason::EvidenceUpdate),
            &access
        ),
        Err(Error::Forbidden)
    );
    assert_eq!(
        knowledge.append(0, change(Status::NeedsCheck, Reason::Rollback), &access),
        Err(Error::Forbidden)
    );
}

#[test]
fn append_cannot_use_rollback_reason_to_bypass_rollback_history_and_permission() {
    let reader = Reader::new(vec![traffic()]);
    let grants = Grants::default();
    let actor = Actor::User(id("admin"));
    let agent = Actor::Agent(AssistantRole::Operations);
    let agent_access = access(&reader, &grants, &agent);
    let access = access(&reader, &grants, &actor);
    let mut knowledge = Knowledge::new(id("lesson-1"), target());
    knowledge
        .append(
            0,
            change(Status::Hypothesis, Reason::AgentSuggestion),
            &agent_access,
        )
        .unwrap();
    assert_eq!(
        knowledge.append(1, change(Status::NeedsCheck, Reason::Rollback), &access),
        Err(Error::Forbidden)
    );
    assert_eq!(knowledge.revisions().len(), 1);
}

#[tokio::test]
async fn each_preview_action_uses_its_own_permission_before_provider_call() {
    let reader = Reader::new(vec![traffic()]);
    let actor = Actor::Agent(AssistantRole::Operations);
    for (action, permission, source) in [
        (
            Action::ReviewRouting,
            Permission::PreviewRouting,
            Source::NewApiMaoTraffic,
        ),
        (
            Action::ReviewIntake,
            Permission::PreviewIntake,
            Source::ModelTrial,
        ),
        (
            Action::ReviewCleanup,
            Permission::PreviewCleanup,
            Source::ReconciledCost,
        ),
    ] {
        let mut item = traffic();
        item.source = source;
        item.reference.id = id("basis");
        item.summary = match source {
            Source::ReconciledCost => Summary::CostReconciled,
            _ => Summary::Available,
        };
        reader.update(|snapshot| {
            *snapshot = Snapshot {
                target: target(),
                business_version: 7,
                evidence: vec![item],
            }
        });
        let grants = Grants {
            denied: Some(permission),
            ..Grants::default()
        };
        let provider = count_provider(VALID);
        let mut req = request();
        req.action = action;
        assert_eq!(
            preview(&access(&reader, &grants, &actor), req, &provider).await,
            Err(Error::Forbidden)
        );
        assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
        assert_eq!(reader.reads.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test]
async fn authorized_intake_and_cleanup_previews_use_only_their_qualified_basis() {
    let reader = Reader::new(vec![traffic()]);
    let actor = Actor::Agent(AssistantRole::Operations);
    for (action, source, output) in [
        (
            Action::ReviewIntake,
            Source::ModelTrial,
            br#"{"action":"review_intake","evidence_indices":[0],"used_tokens":1}"#.as_slice(),
        ),
        (
            Action::ReviewCleanup,
            Source::ReconciledCost,
            br#"{"action":"review_cleanup","evidence_indices":[0],"used_tokens":1}"#,
        ),
    ] {
        let mut item = traffic();
        item.reference.id = id("selected");
        item.source = source;
        item.summary = if source == Source::ReconciledCost {
            Summary::CostReconciled
        } else {
            Summary::Available
        };
        reader.update(|snapshot| {
            *snapshot = Snapshot {
                target: target(),
                business_version: 7,
                evidence: vec![item],
            }
        });
        let provider = count_provider(output);
        let mut req = request();
        req.action = action;
        let outcome = preview(&access(&reader, &Grants::default(), &actor), req, &provider)
            .await
            .unwrap();
        assert!(matches!(outcome, Outcome::Preview(_)));
        assert_eq!(
            provider
                .input
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .eligible_indices,
            vec![0]
        );
    }
}

#[tokio::test]
async fn weak_evidence_is_rejected_before_provider_receives_it() {
    let mut item = traffic();
    item.coverage = Some(1);
    let reader = Reader::new(vec![item]);
    let grants = Grants::default();
    let actor = Actor::Agent(AssistantRole::Operations);
    let provider = count_provider(VALID);
    let result = preview(&access(&reader, &grants, &actor), request(), &provider).await;
    assert_eq!(result, Err(Error::EvidenceInsufficient));
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn qualified_mixed_sources_explain_independently_and_indices_cannot_hide_evidence() {
    let mut trial = evidence("trial", Source::ModelTrial, Summary::Available);
    trial.resource = id("trial-resource");
    let mut simulation = evidence("simulated", Source::Simulation, Summary::Unavailable);
    simulation.resource = id("simulation-resource");
    let mut estimate = evidence("estimated", Source::Estimate, Summary::CostEstimated);
    estimate.resource = id("estimate-resource");
    let reader = Reader::new(vec![
        traffic(),
        trial.clone(),
        simulation.clone(),
        estimate.clone(),
    ]);
    let grants = Grants::default();
    let actor = Actor::Agent(AssistantRole::Operations);
    let provider = count_provider(
        br#"{"action":"review_routing","evidence_indices":[0,1,2,3],"used_tokens":20}"#,
    );
    let outcome = preview(&access(&reader, &grants, &actor), request(), &provider)
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::Preview(_)));
    {
        let input = provider.input.lock().unwrap();
        assert_eq!(input.as_ref().unwrap().assessment.evidence.len(), 4);
        assert!(
            input
                .as_ref()
                .unwrap()
                .assessment
                .flags
                .contains(&Flag::DifferentBasis)
        );
        assert!(
            input
                .as_ref()
                .unwrap()
                .assessment
                .flags
                .contains(&Flag::Simulated)
        );
        assert_eq!(input.as_ref().unwrap().eligible_indices, vec![2]);
    }
    let reordered = Reader::new(vec![
        estimate.clone(),
        simulation.clone(),
        trial.clone(),
        traffic(),
    ]);
    let access2 = access(&reordered, &grants, &actor);
    let Outcome::Preview(preview_result) = preview(
        &access2,
        request(),
        &count_provider(
            br#"{"action":"review_routing","evidence_indices":[0,1,2,3],"used_tokens":20}"#,
        ),
    )
    .await
    .unwrap() else {
        panic!("应为预览")
    };
    reordered.update(|snapshot| {
        *snapshot = Snapshot {
            target: target(),
            business_version: 7,
            evidence: vec![traffic(), trial, estimate, simulation],
        }
    });
    assert_eq!(preview_result.revalidate(&access2), Ok(()));
    let provider = count_provider(
        br#"{"action":"review_routing","evidence_indices":[0,2,3],"used_tokens":20}"#,
    );
    assert_eq!(
        preview(&access(&reader, &grants, &actor), request(), &provider).await,
        Ok(Outcome::ManualTakeover(ProviderFailure::InvalidOutput))
    );
}

#[tokio::test]
async fn provider_cannot_change_the_requested_action() {
    let reader = Reader::new(vec![traffic()]);
    let grants = Grants::default();
    let actor = Actor::Agent(AssistantRole::Operations);
    let provider =
        count_provider(br#"{"action":"review_cleanup","evidence_indices":[0],"used_tokens":1}"#);
    assert_eq!(
        preview(&access(&reader, &grants, &actor), request(), &provider).await,
        Ok(Outcome::ManualTakeover(ProviderFailure::InvalidOutput))
    );
}

#[tokio::test]
async fn slow_provider_cannot_return_suggestion_after_preview_expiry() {
    let reader = Reader::new(vec![traffic()]);
    let grants = Grants::default();
    let actor = Actor::Agent(AssistantRole::Operations);
    let provider = CountProvider {
        reply: VALID,
        calls: AtomicUsize::new(0),
        input: Mutex::new(None),
        delay: Duration::from_millis(1100),
    };
    let mut req = request();
    req.ttl_seconds = 1;
    req.budget.timeout = Duration::from_secs(2);
    let result = preview(
        &Access {
            now: 1000,
            ..access(&reader, &grants, &actor)
        },
        req,
        &provider,
    )
    .await;
    assert_eq!(
        result,
        Ok(Outcome::ManualTakeover(ProviderFailure::TimedOut))
    );
}

#[tokio::test]
async fn preview_binds_existing_target_versions_permissions_and_evidence_without_business_writes() {
    let reader = Reader::new(vec![traffic()]);
    let before = reader.snapshot();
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
    assert_eq!(reader.snapshot(), before);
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
    reader.update(|snapshot| snapshot.business_version = 8);
    assert_eq!(preview.revalidate(&access), Err(Error::Conflict));
    reader.update(|snapshot| snapshot.business_version = 7);
    reader.update(|snapshot| snapshot.evidence[0].reference.version = 2);
    assert_eq!(preview.revalidate(&access), Err(Error::Conflict));
    let mut stale = request();
    stale.expected_business_version = 6;
    assert_eq!(
        api_manger_ops_assistant::preview::preview(&access, stale, &Reply(VALID)).await,
        Err(Error::Conflict)
    );
}

#[tokio::test]
async fn preview_rechecks_business_and_evidence_versions_after_provider_returns() {
    for update_version in [true, false] {
        let reader = Reader::new(vec![traffic()]);
        let grants = Grants::default();
        let actor = Actor::Agent(AssistantRole::Operations);
        let result = preview(
            &access(&reader, &grants, &actor),
            request(),
            &UpdateDuringCall {
                reader: &reader,
                update_version,
            },
        )
        .await;
        assert_eq!(result, Err(Error::Conflict));
    }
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
    assert_eq!(reader.reads.load(Ordering::SeqCst), 0);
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

#[tokio::test]
async fn review_round_two_evidence_expires_during_provider_before_ttl() {
    for max_age_seconds in [10, 100] {
        let reader = Reader::new(vec![traffic()]);
        let before = reader.snapshot();
        let grants = Grants::default();
        let actor = Actor::Agent(AssistantRole::Operations);
        let mut context = access(&reader, &grants, &actor);
        context.policy.max_age_seconds = max_age_seconds;
        let mut req = request();
        req.budget.timeout = Duration::from_secs(5);
        let provider = CountProvider {
            delay: Duration::from_millis(1100),
            ..count_provider(VALID)
        };
        let result = preview(&context, req, &provider).await;
        assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
        assert_eq!(reader.snapshot(), before);
        if max_age_seconds == 10 {
            assert_eq!(result, Err(Error::EvidenceInsufficient));
        } else {
            assert!(matches!(result, Ok(Outcome::Preview(_))));
        }
    }
}

#[test]
fn review_round_two_invalidation_must_preserve_supported_lesson() {
    let reader = Reader::new(vec![traffic()]);
    let grants = Grants::default();
    let actor = Actor::User(id("admin"));
    let context = access(&reader, &grants, &actor);
    let mut knowledge = Knowledge::new(id("lesson-1"), target());
    knowledge
        .append(
            0,
            change(Status::ObservedSupport, Reason::EvidenceUpdate),
            &context,
        )
        .unwrap();
    let history = knowledge.revisions().to_vec();
    let expired = Access {
        now: 5000,
        ..context
    };
    let wrong = Change {
        lesson: Lesson::ReconcileCost,
        ..change(Status::Invalidated, Reason::EvidenceExpired)
    };
    assert_eq!(knowledge.append(1, wrong, &expired), Err(Error::Conflict));
    assert_eq!(knowledge.revisions(), history);
    knowledge
        .append(
            1,
            change(Status::Invalidated, Reason::EvidenceExpired),
            &expired,
        )
        .unwrap();
    assert_eq!(knowledge.revisions()[0], history[0]);
    assert_eq!(knowledge.revisions()[1].change.lesson, Lesson::CheckTraffic);
    assert_eq!(knowledge.revisions()[1].change.status, Status::Invalidated);
}
