use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use zeroize::Zeroizing;

use crate::*;

#[path = "artifact_tests.rs"]
mod artifacts;

#[path = "output_speed_tests.rs"]
mod output_speed;

#[derive(Clone)]
struct Port {
    base: String,
    binding: ModelBinding,
    key: String,
}

impl AuthorizedTargetPort for Port {
    async fn authorize(&self, binding: &ModelBinding) -> Result<AuthorizedTarget, Reason> {
        assert_eq!(binding, &self.binding);
        AuthorizedTarget::protocol_fixture(
            binding.clone(),
            &self.base,
            self.key.clone(),
            Capabilities {
                text: true,
                html_drawing: false,
                image_generation: false,
            },
        )
    }
}

#[derive(Clone)]
struct Response {
    status: u16,
    body: Value,
    headers: Vec<String>,
    delay: Duration,
    close_without_response: bool,
}

async fn fixture(responses: Vec<Response>) -> (Port, Arc<Mutex<Vec<(String, Value)>>>) {
    let (port, received, _) = fixture_control(responses).await;
    (port, received)
}

async fn fixture_control(
    responses: Vec<Response>,
) -> (
    Port,
    Arc<Mutex<Vec<(String, Value)>>>,
    Arc<tokio::sync::Notify>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let received = Arc::new(Mutex::new(Vec::new()));
    let captured = received.clone();
    let entered = Arc::new(tokio::sync::Notify::new());
    let server_entered = entered.clone();
    tokio::spawn(async move {
        let mut responses: VecDeque<_> = responses.into();
        while let Some(response) = responses.pop_front() {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let request = read_request(&mut stream).await;
            captured.lock().unwrap().push(request);
            server_entered.notify_one();
            if response.close_without_response {
                let _ = stream.shutdown().await;
                continue;
            }
            tokio::time::sleep(response.delay).await;
            let body = serde_json::to_vec(&response.body).unwrap();
            let reason = if response.status == 200 {
                "OK"
            } else {
                "Error"
            };
            let headers = response.headers.join("");
            let head = format!(
                "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n",
                response.status,
                reason,
                body.len(),
                headers
            );
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.write_all(&body).await;
        }
    });
    let binding = binding("line-1", "alias-a", "canonical-a");
    (
        Port {
            base: format!("http://{address}/v1"),
            binding,
            key: "test-secret-do-not-log".into(),
        },
        received,
        entered,
    )
}

async fn read_request(stream: &mut TcpStream) -> (String, Value) {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut body_start = None;
    let mut length = 0;
    loop {
        let n = stream.read(&mut chunk).await.unwrap();
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..n]);
        if body_start.is_none()
            && let Some(at) = bytes.windows(4).position(|window| window == b"\r\n\r\n")
        {
            let header = String::from_utf8_lossy(&bytes[..at]).to_ascii_lowercase();
            length = header
                .lines()
                .find_map(|line| {
                    line.strip_prefix("content-length: ")
                        .and_then(|n| n.parse().ok())
                })
                .unwrap_or(0);
            body_start = Some(at + 4);
        }
        if body_start.is_some_and(|start| bytes.len() >= start + length) {
            break;
        }
    }
    let start = body_start.unwrap();
    let header = String::from_utf8_lossy(&bytes[..start - 4]);
    let authorization = header
        .lines()
        .find(|line| line.to_ascii_lowercase().starts_with("authorization:"))
        .unwrap_or("")
        .to_owned();
    let body = serde_json::from_slice(&bytes[start..start + length]).unwrap();
    (
        format!("{}\n{authorization}", header.lines().next().unwrap()),
        body,
    )
}

fn response(text: &str, include_cache: bool) -> Response {
    Response {
        status: 200,
        body: json!({
            "model":"hostile-upstream-self-reported-model",
            "choices":[{"message":{"content":text},"finish_reason":"stop"}],
            "usage": if include_cache { json!({"prompt_tokens":20,"prompt_tokens_details":{"cached_tokens":10}}) } else { json!({"prompt_tokens":20}) }
        }),
        headers: vec![],
        delay: Duration::ZERO,
        close_without_response: false,
    }
}

fn binding(line: &str, request_model: &str, expected_model: &str) -> ModelBinding {
    ModelBinding {
        line_id: line.into(),
        group_id: "group-1".into(),
        request_model: request_model.into(),
        expected_model: expected_model.into(),
        mapping_version: "map-v3".into(),
    }
}

fn check(kind: CheckKind, samples: u32, configured: bool) -> CheckSpec {
    CheckSpec {
        kind,
        version: "check-v1".into(),
        sample_bank_version: match kind {
            CheckKind::Candy => CANDY_BANK_VERSION,
            CheckKind::HtmlDrawing => HTML_DRAWING_BANK_VERSION,
            CheckKind::ImageGeneration => IMAGE_GENERATION_BANK_VERSION,
            _ => "bank-v1",
        }
        .into(),
        required: true,
        configured,
        samples,
        minimum_samples: samples,
    }
}

fn plan(checks: Vec<CheckSpec>) -> QualityPlan {
    QualityPlan {
        key: "real-measurement".into(),
        version: "v1".into(),
        round: 1,
        minimum_observation_ms: 0,
        checks,
        cache_policy: Some(CachePolicy {
            minimum_hits: 1,
            maximum_latency_ms: 10_000,
        }),
    }
}

fn limits(requests: u32) -> RoundLimits {
    RoundLimits {
        maximum_requests: requests,
        maximum_duration: Duration::from_secs(5),
        request_timeout: Duration::from_secs(1),
        maximum_response_bytes: 8192,
    }
}

#[tokio::test]
async fn sends_bounded_real_http_and_keeps_two_models_independent() {
    let (port_a, requests_a) = fixture(vec![response("OK", true)]).await;
    let (mut port_b, requests_b) = fixture(vec![response("OK", true)]).await;
    let executor = QualityExecutor::new(2).unwrap();
    let mut binding_b = port_b.binding.clone();
    binding_b.line_id = "line-2".into();
    binding_b.request_model = "alias-b".into();
    binding_b.expected_model = "canonical-b".into();
    port_b.binding = binding_b.clone();
    let (a, b) = tokio::join!(
        executor.run_round(
            &port_a,
            port_a.binding.clone(),
            plan(vec![check(CheckKind::Availability, 1, true)]),
            limits(2)
        ),
        executor.run_round(
            &port_b,
            binding_b.clone(),
            plan(vec![check(CheckKind::Availability, 1, true)]),
            limits(2)
        ),
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a.binding.expected_model, "canonical-a");
    assert_eq!(b.binding.expected_model, "canonical-b");
    assert_eq!(a.checks[0].outcome, Outcome::Passed);
    assert_eq!(b.checks[0].outcome, Outcome::Passed);
    assert!(!a.qualifies_for_intake && !b.qualifies_for_intake);
    let seen_a = requests_a.lock().unwrap();
    let seen_b = requests_b.lock().unwrap();
    assert!(seen_a[0].0.ends_with("test-secret-do-not-log"));
    assert_eq!(seen_a[0].1["model"], "alias-a");
    assert_eq!(seen_b[0].1["model"], "alias-b");
    assert_ne!(a.binding.line_id, b.binding.line_id);
    assert!(
        serde_json::to_string(&a)
            .unwrap()
            .find("test-secret-do-not-log")
            .is_none()
    );
    assert!(
        serde_json::to_string(&a)
            .unwrap()
            .find("hostile-upstream-self-reported-model")
            .is_none()
    );
    assert!(serde_json::to_string(&a).unwrap().find("OK").is_none());
}

#[tokio::test]
async fn token_failure_and_upstream_error_are_distinguished_without_body_leaks() {
    for (status, expected_reason) in [
        (401, Reason::TokenRejected),
        (403, Reason::Forbidden),
        (500, Reason::UpstreamError),
    ] {
        let (port, _) = fixture(vec![Response {
            status,
            body: json!({"error":"secret response text"}),
            headers: vec![],
            delay: Duration::ZERO,
            close_without_response: false,
        }])
        .await;
        let evidence = QualityExecutor::new(1)
            .unwrap()
            .run_round(
                &port,
                port.binding.clone(),
                plan(vec![check(CheckKind::Availability, 1, true)]),
                limits(2),
            )
            .await
            .unwrap();
        assert_eq!(evidence.checks[0].samples[0].reason, expected_reason);
        let encoded = serde_json::to_string(&evidence).unwrap();
        assert!(!encoded.contains("test-secret-do-not-log"));
        assert!(!encoded.contains("secret response text"));
    }
}

#[tokio::test]
async fn candy_rejects_long_text_mentioning_the_answer() {
    let (port, _) = fixture(vec![response(
        "There are 27 candies. The answer is 27.",
        false,
    )])
    .await;
    let evidence = QualityExecutor::new(1)
        .unwrap()
        .run_round(
            &port,
            port.binding.clone(),
            plan(vec![check(CheckKind::Candy, 1, true)]),
            limits(2),
        )
        .await
        .unwrap();
    assert_eq!(evidence.checks[0].samples[0].score, Some(0));
    assert_eq!(evidence.checks[0].reason, Reason::CandyIncorrect);
}

#[tokio::test]
async fn cache_without_vendor_fields_is_unknown_and_budget_blocks_extra_samples() {
    let (port, _) = fixture(vec![response("OK", false)]).await;
    let evidence = QualityExecutor::new(1)
        .unwrap()
        .run_round(
            &port,
            port.binding.clone(),
            plan(vec![check(CheckKind::CacheStability, 1, true)]),
            limits(2),
        )
        .await
        .unwrap();
    assert_eq!(evidence.checks[0].reason, Reason::CacheFieldsUnknown);
    assert_eq!(evidence.checks[0].outcome, Outcome::InsufficientEvidence);

    let (port, _) = fixture(vec![response("OK", true)]).await;
    let evidence = QualityExecutor::new(1)
        .unwrap()
        .run_round(
            &port,
            port.binding.clone(),
            plan(vec![check(CheckKind::Availability, 2, true)]),
            limits(1),
        )
        .await
        .unwrap();
    assert_eq!(evidence.checks[0].outcome, Outcome::BudgetExhausted);
    assert_eq!(evidence.checks[0].samples[1].reason, Reason::BudgetLimit);
    assert_eq!(evidence.checks[0].statistics.attempted, 1);
    assert!(!evidence.checks[0].samples[1].request_attempted);
}

#[tokio::test]
async fn unconfigured_checks_and_rate_limit_budget_are_not_success() {
    let (port, _) = fixture(vec![]).await;
    let evidence = QualityExecutor::new(1)
        .unwrap()
        .run_round(
            &port,
            port.binding.clone(),
            plan(vec![check(CheckKind::Veridrop, 1, false)]),
            limits(1),
        )
        .await
        .unwrap();
    assert_eq!(evidence.checks[0].outcome, Outcome::NotConfigured);
    assert_eq!(evidence.outcome, Outcome::NotConfigured);

    let (port, _) = fixture(vec![Response {
        status: 429,
        body: json!({}),
        headers: vec![],
        delay: Duration::ZERO,
        close_without_response: false,
    }])
    .await;
    let evidence = QualityExecutor::new(1)
        .unwrap()
        .run_round(
            &port,
            port.binding.clone(),
            plan(vec![
                check(CheckKind::Availability, 1, true),
                check(CheckKind::Candy, 1, true),
            ]),
            limits(2),
        )
        .await
        .unwrap();
    assert_eq!(evidence.checks[0].reason, Reason::RateLimited);
    assert_eq!(
        evidence.checks[1].samples[0].reason,
        Reason::BudgetAfterRateLimit
    );
}

#[tokio::test]
async fn semaphore_queue_wait_is_not_reported_as_upstream_latency() {
    let mut delayed = response("OK", true);
    delayed.delay = Duration::from_millis(240);
    let (port, _, entered) = fixture_control(vec![delayed, response("OK", true)]).await;
    let executor = Arc::new(QualityExecutor::new(1).unwrap());
    let first = {
        let executor = executor.clone();
        let port = port.clone();
        tokio::spawn(async move {
            executor
                .run_round(
                    &port,
                    port.binding.clone(),
                    plan(vec![check(CheckKind::Availability, 1, true)]),
                    limits(2),
                )
                .await
                .unwrap()
        })
    };
    entered.notified().await;
    let queued = executor
        .run_round(
            &port,
            port.binding.clone(),
            plan(vec![check(CheckKind::CacheStability, 1, true)]),
            limits(2),
        )
        .await
        .unwrap();
    first.await.unwrap();
    assert!(
        queued.checks[0].samples[0]
            .latency_ms
            .is_some_and(|latency| latency < 120),
        "permit wait must be excluded from the measured request latency"
    );
    assert!(queued.checks[0].samples[0].concurrency_wait_ms >= 100);
    assert!(
        queued.duration_ms >= 200,
        "the overall round duration includes queue wait"
    );
    assert_eq!(queued.maximum_duration_ms, 5000);
}

#[tokio::test]
async fn received_request_without_http_status_counts_as_attempt() {
    let mut response = response("unread", false);
    response.close_without_response = true;
    let (port, requests) = fixture(vec![response]).await;
    let binding = port.binding.clone();
    let evidence = QualityExecutor::new(1)
        .unwrap()
        .run_round(
            &port,
            binding,
            plan(vec![check(CheckKind::Availability, 1, true)]),
            limits(1),
        )
        .await
        .unwrap();
    let sample = &evidence.checks[0].samples[0];
    assert_eq!(sample.reason, Reason::RequestError);
    assert_eq!(sample.http_status, None);
    assert!(sample.request_attempted);
    assert!(sample.request_started_at_ms.is_some());
    assert!(sample.request_ended_at_ms.is_some());
    assert_eq!(sample.latency_ms, None);
    assert_eq!(
        evidence.checks[0].statistics.attempted, 1,
        "an emitted request counts even if no HTTP response status arrived"
    );
    assert_eq!(
        requests.lock().unwrap().len(),
        1,
        "fixture received the full request"
    );
}

#[tokio::test]
async fn absent_drawing_capability_is_not_applicably_not_passed() {
    let (port, _) = fixture(vec![]).await;
    let evidence = QualityExecutor::new(1)
        .unwrap()
        .run_round(
            &port,
            port.binding.clone(),
            plan(vec![check(CheckKind::HtmlDrawing, 1, true)]),
            limits(1),
        )
        .await
        .unwrap();
    assert_eq!(evidence.checks[0].outcome, Outcome::NotApplicable);
}

#[test]
fn endpoint_registration_rejects_arbitrary_frontend_destinations() {
    let result = AuthorizedTarget::registered_https(
        binding("line", "alias", "expected"),
        "http://127.0.0.1:80/",
        "key".into(),
        Capabilities {
            text: true,
            html_drawing: false,
            image_generation: false,
        },
    );
    assert!(matches!(result, Err(Reason::AuthorizationDenied)));
    let invalid_key = AuthorizedTarget::registered_https(
        binding("line", "alias", "expected"),
        "https://api.example.test/",
        "bad\r\nheader".into(),
        Capabilities {
            text: true,
            html_drawing: false,
            image_generation: false,
        },
    );
    assert!(matches!(invalid_key, Err(Reason::CredentialUnavailable)));
    let request_text = Zeroizing::new("sample body".to_owned());
    assert_eq!(&*request_text, "sample body");
}

#[tokio::test]
async fn every_request_rechecks_the_persistent_gate_and_stops_after_denial() {
    struct Gated {
        port: Port,
        calls: std::sync::atomic::AtomicUsize,
    }
    impl AuthorizedTargetPort for Gated {
        async fn authorize(&self, binding: &ModelBinding) -> Result<AuthorizedTarget, Reason> {
            self.port.authorize(binding).await
        }
        async fn before_request(&self, _: &ModelBinding, _: &str) -> Result<(), Reason> {
            if self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                Ok(())
            } else {
                Err(Reason::AuthorizationDenied)
            }
        }
    }
    let (port, requests) = fixture(vec![Response {
        status: 200,
        body: serde_json::json!({"choices":[{"message":{"content":"OK"},"finish_reason":"stop"}]}),
        headers: vec![],
        delay: Duration::ZERO,
        close_without_response: false,
    }])
    .await;
    let binding = port.binding.clone();
    let guarded = Gated {
        port,
        calls: std::sync::atomic::AtomicUsize::new(0),
    };
    let evidence = QualityExecutor::new(1)
        .unwrap()
        .run_round(
            &guarded,
            binding,
            plan(vec![check(CheckKind::Availability, 3, true)]),
            limits(3),
        )
        .await
        .unwrap();
    assert_eq!(requests.lock().unwrap().len(), 1);
    assert_eq!(evidence.requests_used, 1);
    assert_eq!(
        evidence.checks[0].samples[1].reason,
        Reason::AuthorizationDenied
    );
    assert!(!evidence.checks[0].samples[1].request_attempted);
}

#[tokio::test]
async fn changed_registered_base_is_denied_before_intent() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Drift {
        calls: AtomicUsize,
        intents: AtomicUsize,
    }
    impl AuthorizedTargetPort for Drift {
        async fn authorize(&self, b: &ModelBinding) -> Result<AuthorizedTarget, Reason> {
            let first = self.calls.fetch_add(1, Ordering::SeqCst) == 0;
            AuthorizedTarget::protocol_fixture(
                b.clone(),
                if first {
                    "http://127.0.0.1:1/v1"
                } else {
                    "http://127.0.0.1:2/v1"
                },
                "synthetic-only".into(),
                Capabilities {
                    text: true,
                    html_drawing: false,
                    image_generation: false,
                },
            )
        }
        async fn before_request(&self, _: &ModelBinding, _: &str) -> Result<(), Reason> {
            self.intents.fetch_add(1, Ordering::SeqCst);
            Err(Reason::Forbidden)
        }
    }
    let port = Drift {
        calls: AtomicUsize::new(0),
        intents: AtomicUsize::new(0),
    };
    let evidence = QualityExecutor::new(1)
        .unwrap()
        .run_round(
            &port,
            binding("line", "alias", "model"),
            plan(vec![check(CheckKind::Availability, 1, true)]),
            limits(1),
        )
        .await
        .unwrap();
    assert_eq!(port.intents.load(Ordering::SeqCst), 0);
    assert_eq!(evidence.requests_used, 0);
    assert_eq!(evidence.checks[0].reason, Reason::AuthorizationDenied);
}

#[path = "egress_tests.rs"]
mod egress;

#[path = "fingerprint_tests.rs"]
mod fingerprint;
