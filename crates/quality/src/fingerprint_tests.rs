use super::*;
use crate::fingerprint::tests::{Fixture, budget, numbers, registration};
use std::sync::atomic::{AtomicUsize, Ordering};
struct FpPort {
    base: String,
    intents: AtomicUsize,
    available: bool,
    changed_budget: bool,
    text: bool,
}
impl AuthorizedTargetPort for FpPort {
    fn fingerprint_budget(&self, _: &ModelBinding) -> Option<FingerprintRequestBudget> {
        self.available.then(|| {
            let mut current = budget();
            if self.changed_budget {
                current.cost_micros_cny += 1;
            }
            current
        })
    }
    async fn authorize(&self, b: &ModelBinding) -> Result<AuthorizedTarget, Reason> {
        AuthorizedTarget::protocol_fixture(
            b.clone(),
            &self.base,
            "synthetic-only".into(),
            Capabilities {
                text: self.text,
                html_drawing: false,
                image_generation: false,
            },
        )
    }
    async fn before_request(&self, _: &ModelBinding, _: &str) -> Result<(), Reason> {
        self.intents.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}
struct Server {
    port: FpPort,
    received: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}
async fn server(mode: &'static str) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let received = Arc::new(AtomicUsize::new(0));
    let received_task = received.clone();
    let task = tokio::spawn(async move {
        for _ in 0..3 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let (path, payload) = read_request(&mut stream).await;
            assert!(path.starts_with("POST /v1/chat/completions HTTP/1.1\n"));
            assert_eq!(payload["model"], "alias");
            assert_eq!(payload["max_tokens"], 2048);
            let prompt = payload["messages"][0]["content"].as_str().unwrap();
            let count = prompt
                .split(|c: char| !c.is_ascii_digit())
                .filter_map(|s| s.parse::<usize>().ok())
                .find(|n| (292..=332).contains(n))
                .unwrap();
            received_task.fetch_add(1, Ordering::SeqCst);
            let body = match mode {
                "short" => "27".to_owned(),
                "text" => "credential=secret-arbitrary-text".to_owned(),
                _ => numbers(count),
            };
            let value = json!({"choices":[{"message":{"content":body},"finish_reason":if mode=="truncated" {"length"} else {"stop"}}]});
            let encoded = serde_json::to_vec(&value).unwrap();
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                encoded.len()
            );
            stream.write_all(header.as_bytes()).await.unwrap();
            stream.write_all(&encoded).await.unwrap();
            stream.shutdown().await.unwrap();
        }
    });
    Server {
        port: FpPort {
            base: format!("http://{addr}/v1"),
            intents: AtomicUsize::new(0),
            available: true,
            changed_budget: false,
            text: true,
        },
        received,
        task,
    }
}
#[tokio::test]
async fn exact_fingerprint_plan_uses_three_independent_library_challenges_never_qualifies() {
    let fixture = Fixture::new();
    let server = server("valid").await;
    let executor = QualityExecutor::new(1)
        .unwrap()
        .with_fingerprint(registration(&fixture).fixture_only());
    let p = crate::fingerprint::tests::plan();
    let binding = crate::fingerprint::tests::binding();
    let evidence = executor
        .run_round(&server.port, binding.clone(), p, limits(3))
        .await
        .unwrap();
    assert_eq!(evidence.requests_used, 3);
    assert_eq!(server.port.intents.load(Ordering::SeqCst), 3);
    assert_eq!(server.received.load(Ordering::SeqCst), 3);
    assert_eq!(evidence.outcome, Outcome::InsufficientEvidence);
    assert!(!evidence.qualifies_for_intake);
    let check = &evidence.checks[0];
    assert_eq!(check.reason, Reason::RankedCandidatesOnly);
    let ranking = check.statistics.fingerprint.as_ref().unwrap();
    assert!(ranking.valid_for(&binding));
    assert_eq!(
        ranking.sample_ids,
        check
            .samples
            .iter()
            .map(|s| s.sample_id.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(check.statistics.attempted, 3);
    assert_eq!(check.statistics.successful, 3);
    let wire = serde_json::to_string(&evidence).unwrap();
    for hidden in [
        "17,311",
        "secret-arbitrary-text",
        "127.0.0.1",
        "synthetic-only",
    ] {
        assert!(!wire.contains(hidden));
    }
}
#[tokio::test]
async fn incomplete_fingerprint_stops_after_one_paid_sample_and_never_substitutes_candy() {
    let fixture = Fixture::new();
    for mode in ["short", "truncated", "text"] {
        let server = server(mode).await;
        let executor = QualityExecutor::new(1)
            .unwrap()
            .with_fingerprint(registration(&fixture).fixture_only());
        let evidence = executor
            .run_round(
                &server.port,
                crate::fingerprint::tests::binding(),
                crate::fingerprint::tests::plan(),
                limits(3),
            )
            .await
            .unwrap();
        assert_eq!(evidence.requests_used, 1);
        assert_eq!(server.port.intents.load(Ordering::SeqCst), 1);
        assert_eq!(server.received.load(Ordering::SeqCst), 1);
        assert!(evidence.checks[0].statistics.fingerprint.is_none());
        assert!(!evidence.qualifies_for_intake);
    }
}
#[tokio::test]
async fn missing_detector_wrong_scope_counts_budget_and_text_capability_send_nothing() {
    let fixture = Fixture::new();
    for case in [
        "absent",
        "wrong_line",
        "wrong_group",
        "wrong_request_model",
        "wrong_expected_model",
        "wrong_mapping_version",
        "wrong_plan",
        "wrong_plan_key",
        "wrong_version",
        "two_samples",
        "two_requests",
        "no_budget",
        "changed_budget",
        "no_text",
        "expired_registration",
        "wrong_round",
    ] {
        let mut server = server("valid").await;
        let mut executor = QualityExecutor::new(1).unwrap();
        if case != "absent" {
            let registration = if case == "expired_registration" {
                registration(&fixture).expire_for_test()
            } else {
                registration(&fixture)
            };
            executor = executor.with_fingerprint(registration.fixture_only());
        }
        let mut binding = crate::fingerprint::tests::binding();
        let mut p = crate::fingerprint::tests::plan();
        let mut l = limits(3);
        match case {
            "wrong_line" => binding.line_id = "other".into(),
            "wrong_group" => binding.group_id = "other".into(),
            "wrong_request_model" => binding.request_model = "other".into(),
            "wrong_expected_model" => binding.expected_model = "other".into(),
            "wrong_mapping_version" => binding.mapping_version = "other".into(),
            "wrong_plan" => p.version = "2".into(),
            "wrong_plan_key" => p.key = "other".into(),
            "wrong_version" => p.checks[0].sample_bank_version = "wrong".into(),
            "two_samples" => {
                p.checks[0].samples = 2;
                p.checks[0].minimum_samples = 2;
            }
            "two_requests" => l.maximum_requests = 2,
            "no_budget" => server.port.available = false,
            "changed_budget" => server.port.changed_budget = true,
            "no_text" => server.port.text = false,
            "wrong_round" => p.round = 2,
            _ => {}
        }
        let evidence = executor
            .run_round(&server.port, binding, p, l)
            .await
            .unwrap();
        assert_eq!(evidence.requests_used, 0, "{case}");
        assert_eq!(server.port.intents.load(Ordering::SeqCst), 0, "{case}");
        assert_eq!(server.received.load(Ordering::SeqCst), 0);
        assert!(evidence.checks[0].statistics.fingerprint.is_none());
    }
}

#[tokio::test]
async fn scoped_registration_never_inherits_another_lines_fingerprint() {
    let fixture = Fixture::new();
    let server = server("valid").await;
    let original = QualityExecutor::new(1)
        .unwrap()
        .with_fingerprint(registration(&fixture));
    let mut other_binding = crate::fingerprint::tests::binding();
    other_binding.line_id = "other-line".into();
    let other_registration = FingerprintRegistration::trusted(
        fixture.detector(),
        other_binding,
        "plan".into(),
        "1".into(),
        1,
        crate::executor::now_ms() + 60_000,
        2048,
        budget(),
    )
    .unwrap();
    let scoped = original.scoped_registered_fingerprint(Some(Arc::new(other_registration)));
    let evidence = scoped
        .run_round(
            &server.port,
            crate::fingerprint::tests::binding(),
            crate::fingerprint::tests::plan(),
            limits(3),
        )
        .await
        .unwrap();
    assert_eq!(evidence.requests_used, 0);
    assert_eq!(server.port.intents.load(Ordering::SeqCst), 0);
    assert_eq!(server.received.load(Ordering::SeqCst), 0);
    assert_eq!(evidence.checks[0].outcome, Outcome::NotConfigured);
}
#[test]
fn explicit_registration_only_configures_matching_legacy_authenticity_placeholder() {
    let fixture = Fixture::new();
    let executor = QualityExecutor::new(1)
        .unwrap()
        .with_fingerprint(registration(&fixture));
    let mut p = crate::fingerprint::tests::plan();
    p.checks[0].configured = false;
    p.checks[0].version = "1".into();
    p.checks[0].sample_bank_version = "fixed-v1".into();
    let mut wrong = p.clone();
    wrong.version = "2".into();
    executor.configure_registered_fingerprint(&crate::fingerprint::tests::binding(), &mut wrong);
    assert!(!wrong.checks[0].configured);
    executor.configure_registered_fingerprint(&crate::fingerprint::tests::binding(), &mut p);
    assert!(p.checks[0].configured);
    assert_eq!(p.checks[0].version, FINGERPRINT_CHECK_VERSION);
}
