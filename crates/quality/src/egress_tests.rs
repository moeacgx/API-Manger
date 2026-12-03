//! 注入合成DNS且意图端口一律拒绝；不解析真实域名、不建立出站连接。
use super::*;
use crate::egress::AddressResolver;
use std::{
    net::SocketAddr,
    sync::atomic::{AtomicUsize, Ordering},
};
struct Dns {
    answers: Vec<SocketAddr>,
    delay: Duration,
    calls: AtomicUsize,
}
impl AddressResolver for Dns {
    fn lookup<'a>(
        &'a self,
        host: &'a str,
        port: u16,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Vec<SocketAddr>, Reason>> + Send + 'a>,
    > {
        Box::pin(async move {
            assert_eq!(host, "approved.invalid");
            assert_eq!(port, 8443);
            self.calls.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(self.delay).await;
            Ok(self.answers.clone())
        })
    }
}
struct Trial {
    initial: &'static str,
    fresh: &'static str,
    fixture_fresh: bool,
    calls: AtomicUsize,
    intents: AtomicUsize,
    delay: Duration,
}
impl AuthorizedTargetPort for Trial {
    async fn authorize(&self, b: &ModelBinding) -> Result<AuthorizedTarget, Reason> {
        let first = self.calls.fetch_add(1, Ordering::SeqCst) == 0;
        if !first {
            tokio::time::sleep(self.delay).await;
        }
        let base = if first { self.initial } else { self.fresh };
        let caps = Capabilities {
            text: true,
            html_drawing: true,
            image_generation: true,
        };
        let target = if !first && self.fixture_fresh {
            AuthorizedTarget::protocol_fixture(b.clone(), base, "synthetic-only".into(), caps)
        } else {
            AuthorizedTarget::registered_https(b.clone(), base, "synthetic-only".into(), caps)
        }?;
        target.with_artifact_adapters(ArtifactAdapters {
            html: Some(HtmlAdapter::ChatCompletionsV1),
            image: Some(ImageAdapter::ImagesGenerateBase64PngV1),
        })
    }
    async fn before_request(&self, _: &ModelBinding, _: &str) -> Result<(), Reason> {
        self.intents.fetch_add(1, Ordering::SeqCst);
        Err(Reason::Forbidden)
    }
}
struct NoStore;
impl RestrictedArtifactStore for NoStore {
    fn enabled(&self) -> bool {
        true
    }
    async fn persist(&self, _: ArtifactSubmission) -> Result<(), ArtifactStoreError> {
        panic!("不得存储未发出的请求")
    }
}
fn trial() -> Trial {
    Trial {
        initial: "https://approved.invalid:8443/v1",
        fresh: "https://approved.invalid:8443/v1",
        fixture_fresh: false,
        calls: AtomicUsize::new(0),
        intents: AtomicUsize::new(0),
        delay: Duration::ZERO,
    }
}
fn dns(answers: Vec<SocketAddr>, delay: Duration) -> Arc<Dns> {
    Arc::new(Dns {
        answers,
        delay,
        calls: AtomicUsize::new(0),
    })
}
async fn run(
    port: &Trial,
    dns: Arc<Dns>,
    kind: CheckKind,
    request: Duration,
    round: Duration,
) -> RoundEvidence {
    let mut executor = QualityExecutor::new(1).unwrap();
    executor.resolver = dns;
    let mut bounded = limits(1);
    bounded.request_timeout = request;
    bounded.maximum_duration = round;
    executor
        .run_round_with_artifacts(
            port,
            binding("line", "alias", "model"),
            plan(vec![check(kind, 1, true)]),
            bounded,
            &NoStore,
        )
        .await
        .unwrap()
}
#[tokio::test]
async fn every_protocol_prepares_dns_before_intent_and_rejects_entire_mixed_answer() {
    for kind in [
        CheckKind::Availability,
        CheckKind::Candy,
        CheckKind::CacheStability,
        CheckKind::HtmlDrawing,
        CheckKind::ImageGeneration,
    ] {
        for mixed in [false, true] {
            let port = trial();
            let mut addresses = vec!["8.8.8.8:8443".parse().unwrap()];
            if mixed {
                addresses.push("10.0.0.1:8443".parse().unwrap());
            }
            let resolver = dns(addresses, Duration::ZERO);
            let evidence = run(
                &port,
                resolver.clone(),
                kind,
                Duration::from_secs(1),
                Duration::from_secs(2),
            )
            .await;
            assert_eq!(resolver.calls.load(Ordering::SeqCst), 1);
            assert_eq!(port.intents.load(Ordering::SeqCst), usize::from(!mixed));
            assert_eq!(
                evidence.checks[0].reason,
                if mixed {
                    Reason::AuthorizationDenied
                } else {
                    Reason::Forbidden
                }
            );
            assert_eq!(evidence.requests_used, 0);
            assert!(!evidence.checks[0].samples[0].request_attempted);
            let projection = serde_json::to_string(&evidence).unwrap();
            for hidden in ["approved.invalid", "8.8.8.8", "10.0.0.1", "synthetic-only"] {
                assert!(!projection.contains(hidden));
            }
        }
    }
}
#[tokio::test]
async fn endpoint_identity_and_source_drift_precede_dns_and_intent() {
    for fresh in [
        "https://changed.invalid:8443/v1",
        "https://approved.invalid:9443/v1",
        "https://approved.invalid:8443/v2",
        "http://127.0.0.1:8443/v1",
    ] {
        let mut port = trial();
        port.fresh = fresh;
        port.fixture_fresh = fresh.starts_with("http:");
        let resolver = dns(vec!["8.8.8.8:8443".parse().unwrap()], Duration::ZERO);
        let evidence = run(
            &port,
            resolver.clone(),
            CheckKind::Availability,
            Duration::from_secs(1),
            Duration::from_secs(2),
        )
        .await;
        assert_eq!(evidence.checks[0].reason, Reason::AuthorizationDenied);
        assert_eq!(resolver.calls.load(Ordering::SeqCst), 0);
        assert_eq!(port.intents.load(Ordering::SeqCst), 0);
        assert_eq!(evidence.requests_used, 0);
    }
}
#[tokio::test]
async fn empty_over_limit_direct_special_and_deadlines_never_reserve() {
    for case in [
        "empty",
        "over",
        "direct",
        "dns_request",
        "dns_round",
        "reauthorize",
    ] {
        let mut port = trial();
        let mut addresses = vec!["8.8.8.8:8443".parse().unwrap()];
        let mut delay = Duration::ZERO;
        match case {
            "empty" => addresses.clear(),
            "over" => addresses = vec![addresses[0]; 17],
            "direct" => {
                port.initial = "https://[::ffff:8.8.8.8]:8443/v1";
                port.fresh = port.initial;
            }
            "reauthorize" => port.delay = Duration::from_millis(80),
            _ => delay = Duration::from_millis(80),
        }
        let resolver = dns(addresses, delay);
        let short = Duration::from_millis(20);
        let long = Duration::from_secs(1);
        let evidence = run(
            &port,
            resolver,
            CheckKind::Availability,
            if case == "dns_round" { long } else { short },
            if case == "dns_round" { short } else { long },
        )
        .await;
        assert_eq!(port.intents.load(Ordering::SeqCst), 0);
        assert_eq!(evidence.requests_used, 0);
        assert_eq!(
            evidence.checks[0].reason,
            if matches!(case, "dns_request" | "dns_round" | "reauthorize") {
                Reason::Timeout
            } else {
                Reason::AuthorizationDenied
            }
        );
    }
}
#[tokio::test]
async fn public_literal_skips_dns_but_still_requires_intent_authority() {
    let mut port = trial();
    port.initial = "https://8.8.8.8:8443/v1";
    port.fresh = port.initial;
    let resolver = dns(vec![], Duration::ZERO);
    let evidence = run(
        &port,
        resolver.clone(),
        CheckKind::Availability,
        Duration::from_secs(1),
        Duration::from_secs(2),
    )
    .await;
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 0);
    assert_eq!(port.intents.load(Ordering::SeqCst), 1);
    assert_eq!(evidence.requests_used, 0);
    assert_eq!(evidence.checks[0].reason, Reason::Forbidden);
}
