use super::*;

struct ArtifactPort(Port, bool);

impl AuthorizedTargetPort for ArtifactPort {
    async fn authorize(&self, binding: &ModelBinding) -> Result<AuthorizedTarget, Reason> {
        let target = AuthorizedTarget::protocol_fixture(
            binding.clone(),
            &self.0.base,
            self.0.key.clone(),
            Capabilities {
                text: true,
                html_drawing: true,
                image_generation: true,
            },
        )?;
        if self.1 {
            target.with_artifact_adapters(ArtifactAdapters {
                html: Some(HtmlAdapter::ChatCompletionsV1),
                image: Some(ImageAdapter::ImagesGenerateBase64PngV1),
            })
        } else {
            Ok(target)
        }
    }
}

#[tokio::test]
async fn unregistered_artifact_adapter_is_explicitly_not_configured() {
    let (port, received) = fixture(vec![]).await;
    let result = QualityExecutor::new(1)
        .unwrap()
        .run_round(
            &ArtifactPort(port.clone(), false),
            port.binding,
            plan(vec![check(CheckKind::HtmlDrawing, 1, true)]),
            limits(1),
        )
        .await
        .unwrap();
    assert_eq!(result.checks[0].outcome, Outcome::NotConfigured);
    assert_eq!(result.requests_used, 0);
    assert!(received.lock().unwrap().is_empty());
}

#[derive(Default)]
pub(super) struct MemoryStore(pub(super) Mutex<Vec<ArtifactSubmission>>);

impl RestrictedArtifactStore for MemoryStore {
    fn enabled(&self) -> bool {
        true
    }
    async fn persist(&self, artifact: ArtifactSubmission) -> Result<(), ArtifactStoreError> {
        self.0.lock().unwrap().push(artifact);
        Ok(())
    }
}

pub(super) fn png_bytes(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer
            .write_image_data(&vec![128; width as usize * height as usize * 4])
            .unwrap();
    }
    bytes
}

fn image_response(bytes: &[u8]) -> Response {
    use base64::Engine;
    let mut value = response("", false);
    value.body =
        json!({"data":[{"b64_json":base64::engine::general_purpose::STANDARD.encode(bytes)}]});
    value
}

#[tokio::test]
async fn html_and_png_share_paid_request_budget_and_preserve_opaque_evidence() {
    let html = "<!doctype html><script>fetch('https://never.invalid/private')</script><p>secret-artwork</p>";
    let (port, received) = fixture(vec![
        response(html, false),
        image_response(&png_bytes(2, 2)),
    ])
    .await;
    let store = MemoryStore::default();
    let round = QualityExecutor::new(1)
        .unwrap()
        .run_round_with_artifacts(
            &ArtifactPort(port.clone(), true),
            port.binding.clone(),
            plan(vec![
                check(CheckKind::HtmlDrawing, 1, true),
                check(CheckKind::ImageGeneration, 1, true),
                check(CheckKind::Availability, 1, true),
            ]),
            limits(2),
            &store,
        )
        .await
        .unwrap();
    assert_eq!(round.requests_used, 2);
    assert_eq!(round.outcome, Outcome::BudgetExhausted);
    assert!(!round.qualifies_for_intake);
    assert!(!round.checks[2].samples[0].request_attempted);
    for check in &round.checks[..2] {
        assert_eq!(check.outcome, Outcome::InsufficientEvidence);
        assert_eq!(check.reason, Reason::ManualReviewRequired);
        let sample = &check.samples[0];
        assert!(sample.score.is_none());
        let speed = sample.output_performance.as_ref().unwrap();
        assert!(speed.first_text_ms.is_none());
        assert!(speed.first_preview_ms.is_none());
        assert!(speed.output_tokens.is_none());
        if check.kind == CheckKind::ImageGeneration {
            assert_eq!(speed.mode, OutputMode::ImageFinal);
            assert_eq!(speed.final_image_ms, speed.request_duration_ms);
        }
        let evidence = sample.artifact.as_ref().unwrap();
        assert_eq!(evidence.source, EvidenceSource::ProtocolFixture);
        assert_eq!(evidence.binding, port.binding);
        assert_eq!(evidence.review.renderer, Outcome::NotConfigured);
        assert!(evidence.restricted_reference.starts_with("qa-"));
    }
    let saved = store.0.lock().unwrap();
    assert_eq!(saved.len(), 2);
    assert_eq!(saved[0].content(), html.as_bytes());
    assert_eq!(saved[0].evidence().sha256, crate::digest(html.as_bytes()));
    assert_eq!(saved[1].evidence().width, Some(2));
    let visible = format!("{round:?} {}", serde_json::to_string(&round).unwrap());
    for secret in [
        html,
        "secret-artwork",
        "never.invalid",
        "test-secret-do-not-log",
        "b64_json",
    ] {
        assert!(!visible.contains(secret));
    }
    let requests = received.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[0]
            .0
            .starts_with("POST /v1/chat/completions HTTP/1.1\n")
    );
    assert!(
        requests[1]
            .0
            .starts_with("POST /v1/images/generations HTTP/1.1\n")
    );
    assert_eq!(requests[0].1["model"], "alias-a");
    assert_eq!(requests[0].1["max_tokens"], 2048);
    assert!(
        requests[0].1["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains(HTML_DRAWING_BANK_VERSION)
    );
    assert_eq!(
        requests[1].1,
        json!({"model":"alias-a", "prompt":crate::artifacts::SCENE_PROMPT,"n":1,"size":"1024x1024","output_format":"png"})
    );
}

#[tokio::test]
async fn unknown_url_bad_images_and_timeout_never_become_quality_passes() {
    let mut cases = vec![
        (
            image_response(b"<svg onload='bad()'/>"),
            Reason::InvalidRaster,
        ),
        (image_response(b"<html>bad</html>"), Reason::InvalidRaster),
        (image_response(&png_bytes(1025, 1)), Reason::RasterLimit),
    ];
    let mut corrupt = png_bytes(2, 2);
    let end = corrupt.len() - 1;
    corrupt[end] ^= 1;
    cases.push((image_response(&corrupt), Reason::InvalidRaster));
    let mut url = response("", false);
    url.body = json!({"data":[{"url":"http://127.0.0.1:9/do-not-request"}]});
    cases.push((url, Reason::UnsupportedProtocol));
    let mut unknown = response("", false);
    unknown.body = json!({"unknown":"upstream-secret"});
    cases.push((unknown, Reason::IncompleteResponse));
    let mut delayed = image_response(&png_bytes(1, 1));
    delayed.delay = Duration::from_millis(100);
    cases.push((delayed, Reason::Timeout));
    for (reply, reason) in cases {
        let (port, received) = fixture(vec![reply]).await;
        let store = MemoryStore::default();
        let mut short = limits(1);
        short.request_timeout = Duration::from_millis(40);
        let result = QualityExecutor::new(1)
            .unwrap()
            .run_round_with_artifacts(
                &ArtifactPort(port.clone(), true),
                port.binding,
                plan(vec![check(CheckKind::ImageGeneration, 1, true)]),
                short,
                &store,
            )
            .await
            .unwrap();
        assert_eq!(result.checks[0].reason, reason);
        assert_eq!(result.checks[0].outcome, Outcome::Failed);
        assert_eq!(result.requests_used, 1);
        assert!(store.0.lock().unwrap().is_empty());
        assert_eq!(received.lock().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn artifact_refs_are_stable_and_separate_for_same_group_routes() {
    let executor = QualityExecutor::new(1).unwrap();
    let store = MemoryStore::default();
    let mut refs = Vec::new();
    for line in ["line-a", "line-b", "line-a"] {
        let (mut port, _) = fixture(vec![response("<html>same</html>", false)]).await;
        port.binding = binding(line, &format!("alias-{line}"), "same-canonical");
        let result = executor
            .run_round_with_artifacts(
                &ArtifactPort(port.clone(), true),
                port.binding,
                plan(vec![check(CheckKind::HtmlDrawing, 1, true)]),
                limits(1),
                &store,
            )
            .await
            .unwrap();
        refs.push(
            result.checks[0].samples[0]
                .artifact
                .as_ref()
                .unwrap()
                .restricted_reference
                .clone(),
        );
    }
    assert_ne!(refs[0], refs[1]);
    assert_eq!(refs[0], refs[2]);
}

#[tokio::test]
async fn version_and_default_store_block_calls_before_spending() {
    let (port, received) = fixture(vec![]).await;
    let target = ArtifactPort(port.clone(), true);
    let result = QualityExecutor::new(1)
        .unwrap()
        .run_round(
            &target,
            port.binding.clone(),
            plan(vec![check(CheckKind::ImageGeneration, 1, true)]),
            limits(1),
        )
        .await
        .unwrap();
    assert_eq!(result.checks[0].outcome, Outcome::NotConfigured);
    let mut wrong = check(CheckKind::HtmlDrawing, 1, true);
    wrong.sample_bank_version = "unregistered-bank".into();
    let result = QualityExecutor::new(1)
        .unwrap()
        .run_round_with_artifacts(
            &target,
            port.binding,
            plan(vec![wrong]),
            limits(1),
            &MemoryStore::default(),
        )
        .await;
    assert_eq!(result.unwrap_err(), Reason::InvalidConfiguration);
    assert!(received.lock().unwrap().is_empty());
}

#[tokio::test]
async fn truncated_html_remains_reviewable_after_failure() {
    let mut partial = response("<html>unfinished-secret", false);
    partial.body["choices"][0]["finish_reason"] = json!("length");
    let (port, _) = fixture(vec![partial]).await;
    let store = MemoryStore::default();
    let result = QualityExecutor::new(1)
        .unwrap()
        .run_round_with_artifacts(
            &ArtifactPort(port.clone(), true),
            port.binding,
            plan(vec![check(CheckKind::HtmlDrawing, 1, true)]),
            limits(1),
            &store,
        )
        .await
        .unwrap();
    assert_eq!(result.outcome, Outcome::Failed);
    assert_eq!(result.checks[0].reason, Reason::IncompleteResponse);
    assert!(result.checks[0].samples[0].artifact.is_some());
    assert_eq!(
        store.0.lock().unwrap()[0].content(),
        b"<html>unfinished-secret"
    );
    assert!(!format!("{result:?}").contains("unfinished-secret"));
}

struct FailingStore(bool);
impl RestrictedArtifactStore for FailingStore {
    fn enabled(&self) -> bool {
        true
    }
    async fn persist(&self, _: ArtifactSubmission) -> Result<(), ArtifactStoreError> {
        if self.0 {
            std::future::pending::<()>().await;
        }
        Err(ArtifactStoreError::Unavailable)
    }
}

#[tokio::test]
async fn store_error_or_timeout_does_not_claim_persisted_artifact() {
    for stall in [false, true] {
        let (port, _) = fixture(vec![response("<html>private-art</html>", false)]).await;
        let mut bounded = limits(1);
        bounded.maximum_duration = Duration::from_millis(100);
        let result = QualityExecutor::new(1)
            .unwrap()
            .run_round_with_artifacts(
                &ArtifactPort(port.clone(), true),
                port.binding,
                plan(vec![check(CheckKind::HtmlDrawing, 1, true)]),
                bounded,
                &FailingStore(stall),
            )
            .await
            .unwrap();
        assert_eq!(
            result.checks[0].reason,
            if stall {
                Reason::Timeout
            } else {
                Reason::ArtifactStoreUnavailable
            }
        );
        assert_eq!(result.checks[0].outcome, Outcome::InsufficientEvidence);
        assert!(result.checks[0].samples[0].artifact.is_none());
        assert_eq!(result.requests_used, 1);
    }
}

#[test]
fn raster_limits_reject_animation_ancillary_chunks_trailing_bytes_and_expansion() {
    let decode_raster = |encoded: &str| {
        crate::artifacts::decode_raster(encoded, std::time::Instant::now() + Duration::from_secs(2))
    };
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mut trailing = png_bytes(1, 1);
    trailing.extend_from_slice(b"<html>payload</html>");
    assert!(matches!(
        decode_raster(&STANDARD.encode(trailing)),
        Err(Reason::InvalidRaster)
    ));
    for kind in [b"acTL", b"zTXt", b"iCCP", b"tEXt"] {
        let mut bytes = png_bytes(1, 1);
        bytes.splice(
            8..8,
            [0, 0, 0, 0]
                .into_iter()
                .chain(kind.iter().copied())
                .chain([0, 0, 0, 0]),
        );
        assert!(matches!(
            decode_raster(&STANDARD.encode(bytes)),
            Err(Reason::InvalidRaster)
        ));
    }
    assert!(matches!(
        decode_raster(&"A".repeat(6 * 1024 * 1024)),
        Err(Reason::RasterLimit)
    ));
    assert!(matches!(
        decode_raster(&STANDARD.encode(png_bytes(1024, 1025))),
        Err(Reason::RasterLimit)
    ));
    let maximum = decode_raster(&STANDARD.encode(png_bytes(1024, 1024))).unwrap();
    assert_eq!((maximum.width, maximum.height), (1024, 1024));
    assert!(matches!(
        crate::artifacts::decode_raster(
            &STANDARD.encode(png_bytes(1, 1)),
            std::time::Instant::now()
        ),
        Err(Reason::Timeout)
    ));
}

#[tokio::test]
async fn hostile_html_and_image_url_never_fetch_resource_listener() {
    let (resource, resource_requests) =
        fixture(vec![response("resource-must-not-be-read", false)]).await;
    let html = format!(
        "<html><img src='{0}/pixel'><style>@import url('{0}/css');</style><script>fetch('{0}/secret')</script></html>",
        resource.base
    );
    let mut image = response("", false);
    image.body = json!({"data":[{"url":format!("{}/image", resource.base)}]});
    let (port, received) = fixture(vec![response(&html, false), image]).await;
    let store = MemoryStore::default();
    let result = QualityExecutor::new(1)
        .unwrap()
        .run_round_with_artifacts(
            &ArtifactPort(port.clone(), true),
            port.binding,
            plan(vec![
                check(CheckKind::HtmlDrawing, 1, true),
                check(CheckKind::ImageGeneration, 1, true),
            ]),
            limits(2),
            &store,
        )
        .await
        .unwrap();
    assert_eq!(result.checks[1].reason, Reason::UnsupportedProtocol);
    assert!(result.checks[0].samples[0].artifact.is_some());
    assert_eq!(received.lock().unwrap().len(), 2);
    assert!(resource_requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn artifact_concurrency_wait_counts_against_round_deadline() {
    let mut slow = response("<html>slow</html>", false);
    slow.delay = Duration::from_millis(160);
    let (port, received, entered) = fixture_control(vec![slow]).await;
    let executor = Arc::new(QualityExecutor::new(1).unwrap());
    let first = {
        let executor = executor.clone();
        let port = port.clone();
        tokio::spawn(async move {
            executor
                .run_round_with_artifacts(
                    &ArtifactPort(port.clone(), true),
                    port.binding,
                    plan(vec![check(CheckKind::HtmlDrawing, 1, true)]),
                    limits(1),
                    &MemoryStore::default(),
                )
                .await
                .unwrap()
        })
    };
    entered.notified().await;
    let mut short = limits(1);
    short.maximum_duration = Duration::from_millis(40);
    let waiting = executor
        .run_round_with_artifacts(
            &ArtifactPort(port.clone(), true),
            port.binding,
            plan(vec![check(CheckKind::ImageGeneration, 1, true)]),
            short,
            &MemoryStore::default(),
        )
        .await
        .unwrap();
    assert_eq!(waiting.outcome, Outcome::BudgetExhausted);
    assert_eq!(waiting.requests_used, 0);
    assert!(waiting.checks[0].samples[0].concurrency_wait_ms >= 30);
    assert_eq!(first.await.unwrap().requests_used, 1);
    assert_eq!(received.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn image_response_byte_limit_stops_before_decode() {
    let mut oversized = image_response(&png_bytes(2, 2));
    oversized.body["padding"] = json!("x".repeat(256));
    assert!(serde_json::to_vec(&oversized.body).unwrap().len() > 128);
    let (port, _) = fixture(vec![oversized]).await;
    let mut bounded = limits(1);
    bounded.maximum_response_bytes = 128;
    let store = MemoryStore::default();
    let result = QualityExecutor::new(1)
        .unwrap()
        .run_round_with_artifacts(
            &ArtifactPort(port.clone(), true),
            port.binding,
            plan(vec![check(CheckKind::ImageGeneration, 1, true)]),
            bounded,
            &store,
        )
        .await
        .unwrap();
    assert_eq!(result.checks[0].reason, Reason::ResponseTooLarge);
    assert!(store.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn failed_storage_stops_other_samples_without_another_paid_request() {
    let (port, received) = fixture(vec![response("<html>private</html>", false)]).await;
    let result = QualityExecutor::new(1)
        .unwrap()
        .run_round_with_artifacts(
            &ArtifactPort(port.clone(), true),
            port.binding,
            plan(vec![
                check(CheckKind::HtmlDrawing, 3, true),
                check(CheckKind::Availability, 1, true),
            ]),
            limits(4),
            &FailingStore(false),
        )
        .await
        .unwrap();
    assert_eq!(result.requests_used, 1);
    assert_eq!(received.lock().unwrap().len(), 1);
    assert_eq!(result.checks[0].samples.len(), 1);
    assert!(
        result
            .checks
            .iter()
            .flat_map(|c| &c.samples)
            .all(|s| s.artifact.is_none())
    );
    assert!(!result.checks[1].samples[0].request_attempted);
}
