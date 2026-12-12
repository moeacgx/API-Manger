use super::*;
use api_manger_traffic::{BindingProof, ModelKey};
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};
pub(super) fn id(s: &str) -> Id {
    Id::new(s).unwrap()
}
pub(super) fn grant(instance: i64, revision: u64) -> ReadOnlyGrant {
    ReadOnlyGrant {
        service: id("collector-service"),
        instance_id: instance,
        target: id("fixed-target"),
        revision,
        expires_at: 5000,
        expected: Registration {
            proof: BindingProof {
                key: ModelKey {
                    instance: id(&format!("ledger-{instance}")),
                    channel_id: 7,
                    group_code: id("Paid+组"),
                    requested_model: id("Model,A"),
                    upstream_model: id("Up/Model?B"),
                    binding_generation: 1,
                },
                source: id("fixed-source"),
                permitted: true,
                expires_at: 5000,
            },
            revision,
            window: Window {
                start: 900,
                end: 1200,
            },
            bucket_level: "5m".into(),
            bucket_seconds: 300,
            max_age_seconds: 600,
        },
    }
}
fn credential() -> DedicatedReadCredential {
    DedicatedReadCredential::new("invented-read-only-fixture".into(), 11).unwrap()
}
fn installed(instance: i64) -> InstalledCollector {
    InstalledCollector::install(
        ServiceSubject::new(id("collector-service")),
        grant(instance, 1),
        "https://fixture.invalid",
        credential(),
    )
    .unwrap()
}
#[derive(Clone)]
struct TestClock(Arc<AtomicU64>);
impl TestClock {
    fn at(n: u64) -> Self {
        Self(Arc::new(AtomicU64::new(n)))
    }
}
impl Clock for TestClock {
    fn now(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}
struct Memory {
    status: u16,
    body: Vec<u8>,
    delay: Duration,
    calls: Arc<AtomicU64>,
}
impl Memory {
    fn fixture() -> Self {
        Self {
            status: 200,
            body: include_bytes!(
                "../../../../crates/traffic/tests/fixtures/newapi-16e54faa-stability.json"
            )
            .to_vec(),
            delay: Duration::ZERO,
            calls: Arc::new(AtomicU64::new(0)),
        }
    }
}
impl Transport for Memory {
    async fn get(
        &self,
        _: &Policy,
        request: &StabilityRequest,
    ) -> Result<ReadResponse<Cursor<Vec<u8>>>, Error> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert_eq!(request.method(), "GET");
        assert!(request.relative_target().contains("traffic_source=relay"));
        tokio::time::sleep(self.delay).await;
        response_status(self.status)?;
        let mut bytes = Vec::new();
        for chunk in self.body.chunks(4096) {
            append(&mut bytes, chunk)?;
        }
        Ok(ReadResponse {
            status: 200,
            decoded_length: Some(bytes.len() as u64),
            body: Cursor::new(bytes),
        })
    }
}
fn request(reg: &Registration, now: u64) -> StabilityRequest {
    let key = &reg.proof.key;
    StabilityRequest::new(
        key.channel_id,
        key.group_code.as_str(),
        key.requested_model.as_str(),
        key.upstream_model.as_str(),
        (&reg.bucket_level, reg.bucket_seconds),
        reg.window,
        now,
    )
    .unwrap()
}
#[tokio::test]
async fn absent_installation_is_disabled_without_database_or_credentials() {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
        .unwrap();
    assert_eq!(run_once(pool, None).await.err().unwrap(), Error::Disabled);
}
#[test]
fn installer_rejects_unbound_identity_and_non_exact_https_origin() {
    for origin in [
        "http://fixture.invalid",
        "https://fixture.invalid/path",
        "https://user@fixture.invalid",
        "https://fixture.invalid?target=x",
        "https://fixture.invalid/#fragment",
        "https://fixture.invalid/",
    ] {
        assert!(
            InstalledCollector::install(
                ServiceSubject::new(id("collector-service")),
                grant(1, 1),
                origin,
                credential()
            )
            .is_err()
        );
    }
    assert!(
        InstalledCollector::install(
            ServiceSubject::new(id("other-service")),
            grant(1, 1),
            "https://fixture.invalid",
            credential()
        )
        .is_err()
    );
    assert!(DedicatedReadCredential::new("bad\nheader".into(), 1).is_err());
}
#[tokio::test]
async fn two_same_display_names_never_cross_instance_or_target() {
    let a = Attempt::start(&installed(1), Memory::fixture(), TestClock::at(1210))
        .await
        .unwrap();
    let b = Attempt::start(&installed(2), Memory::fixture(), TestClock::at(1210))
        .await
        .unwrap();
    assert_eq!(
        a.verify(2, &id("fixed-target"), b.expected())
            .err()
            .unwrap(),
        Error::Unauthorized
    );
    assert_eq!(
        a.verify(1, &id("other-target"), a.expected())
            .err()
            .unwrap(),
        Error::Unauthorized
    );
    assert_eq!(
        a.verify(1, &id("fixed-target"), b.expected())
            .err()
            .unwrap(),
        Error::Changed
    );
    // 显示名称完全不参与许可、SQL选择器或比较。
    assert_eq!(
        a.verify(1, &id("fixed-target"), a.expected())
            .unwrap()
            .proof
            .key
            .instance,
        id("ledger-1")
    );
}
#[tokio::test]
async fn changed_registration_or_generation_is_rejected_before_sample_commit() {
    let attempt = Attempt::start(&installed(1), Memory::fixture(), TestClock::at(1210))
        .await
        .unwrap();
    for field in 0..8 {
        let mut current = attempt.expected();
        match field {
            0 => current.revision += 1,
            1 => current.proof.key.binding_generation += 1,
            2 => current.proof.source = id("new-source"),
            3 => current.proof.key.requested_model = id("sibling"),
            4 => current.proof.key.upstream_model = id("sibling-up"),
            5 => current.proof.key.group_code = id("other-group"),
            6 => current.proof.key.channel_id = 8,
            _ => current.proof.permitted = false,
        }
        assert_eq!(
            attempt
                .verify(1, &id("fixed-target"), current)
                .err()
                .unwrap(),
            Error::Changed
        );
    }
}
#[tokio::test]
async fn revoked_or_replaced_endpoint_cannot_pass_second_transaction_gate() {
    let config = installed(1);
    let attempt = Attempt::start(&config, Memory::fixture(), TestClock::at(1210))
        .await
        .unwrap();
    drop(attempt.lock_authority().await.unwrap());
    let reg = attempt.expected();
    let req = request(&reg, 1210);
    attempt.fetch(&reg, &req).await.unwrap();
    config
        .replace(
            ServiceSubject::new(id("collector-service")),
            grant(1, 2),
            "https://replacement.invalid",
            credential(),
        )
        .await
        .unwrap();
    assert!(matches!(
        attempt.lock_authority().await,
        Err(Error::Changed)
    ));
    let current = Attempt::start(&config, Memory::fixture(), TestClock::at(1210))
        .await
        .unwrap();
    config.revoke().await;
    assert!(matches!(
        current.lock_authority().await,
        Err(Error::Unauthorized)
    ));
    assert!(matches!(
        Attempt::start(&config, Memory::fixture(), TestClock::at(1210)).await,
        Err(Error::Disabled)
    ));
}
#[tokio::test]
async fn commit_gate_holds_revocation_until_transaction_guard_is_dropped() {
    let config = installed(1);
    let attempt = Attempt::start(&config, Memory::fixture(), TestClock::at(1210))
        .await
        .unwrap();
    let gate = attempt.lock_authority().await.unwrap();
    let revoke = config.revoke();
    tokio::pin!(revoke);
    assert!(
        tokio::time::timeout(Duration::from_millis(10), &mut revoke)
            .await
            .is_err()
    );
    drop(gate);
    revoke.await;
    assert!(matches!(
        attempt.lock_authority().await,
        Err(Error::Unauthorized)
    ));
}
#[tokio::test]
async fn crossing_bucket_freezes_window_and_identical_response_is_replay_input() {
    let clock = TestClock::at(1210);
    let transport = Memory::fixture();
    let calls = transport.calls.clone();
    let attempt = Attempt::start(&installed(1), transport, clock.clone())
        .await
        .unwrap();
    let before = attempt.expected();
    let req = request(&before, clock.now());
    let first = attempt.fetch(&before, &req).await.unwrap();
    let first = newapi::decode_stability(&req, first, clock.now(), 600).unwrap();
    clock.0.store(1501, Ordering::SeqCst);
    let after = attempt
        .verify(1, &id("fixed-target"), attempt.expected())
        .unwrap();
    assert_eq!(
        after.window,
        Window {
            start: 900,
            end: 1200
        }
    );
    let second = attempt
        .fetch(&after, &request(&after, clock.now()))
        .await
        .unwrap();
    let second = newapi::decode_stability(&req, second, clock.now(), 600).unwrap();
    assert_eq!(first, second);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let newapi::ReadOutcome::Observed(sample) = second else {
        panic!("合成响应应有观察")
    };
    assert!(!sample.coverage.complete);
    assert_eq!(sample.metrics.channel_attempt_count, 20);
    assert!(
        sample
            .reasons
            .contains(&newapi::ObservationReason::NonAtomicAggregates)
    );
}
#[tokio::test(start_paused = true)]
async fn timeout_has_one_attempt_and_no_error_or_credential_text() {
    let mut transport = Memory::fixture();
    transport.delay = Duration::from_secs(11);
    let calls = transport.calls.clone();
    let attempt = Attempt::start(&installed(1), transport, TestClock::at(1210))
        .await
        .unwrap();
    let reg = attempt.expected();
    let error = attempt
        .fetch(&reg, &request(&reg, 1210))
        .await
        .err()
        .unwrap();
    assert_eq!(error, Error::Protocol(ReadError::Timeout));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(!format!("{error:?}").contains("invented"));
}
#[tokio::test]
async fn redirects_http_errors_and_large_bodies_never_reach_decoder_or_leak() {
    for (status, reason) in [
        (301, ReadError::RedirectRejected),
        (307, ReadError::RedirectRejected),
        (401, ReadError::Unauthorized),
        (403, ReadError::Forbidden),
        (500, ReadError::HttpStatus(500)),
    ] {
        let mut transport = Memory::fixture();
        transport.status = status;
        transport.body = b"secret-error-body".to_vec();
        let calls = transport.calls.clone();
        let attempt = Attempt::start(&installed(1), transport, TestClock::at(1210))
            .await
            .unwrap();
        let reg = attempt.expected();
        let error = attempt
            .fetch(&reg, &request(&reg, 1210))
            .await
            .err()
            .unwrap();
        assert_eq!(error, Error::Protocol(reason));
        assert!(!format!("{error:?}").contains("secret"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
    let mut transport = Memory::fixture();
    transport.body = vec![b'x'; 65537];
    let attempt = Attempt::start(&installed(1), transport, TestClock::at(1210))
        .await
        .unwrap();
    let reg = attempt.expected();
    assert!(matches!(
        attempt.fetch(&reg, &request(&reg, 1210)).await,
        Err(Error::Protocol(ReadError::TooLarge))
    ));
    let mut buffer = vec![0; 65535];
    assert!(append(&mut buffer, &[0]).is_ok());
    assert!(append(&mut buffer, &[0]).is_err());
    assert_eq!(buffer.len(), 65536);
}
#[tokio::test]
async fn malformed_fixture_still_uses_existing_protocol_validation() {
    let mut transport = Memory::fixture();
    let mut value: Value = serde_json::from_slice(&transport.body).unwrap();
    value["data"]["items"][0]["channel_id"] = 8.into();
    transport.body = serde_json::to_vec(&value).unwrap();
    let attempt = Attempt::start(&installed(1), transport, TestClock::at(1210))
        .await
        .unwrap();
    let reg = attempt.expected();
    let req = request(&reg, 1210);
    assert_eq!(
        newapi::decode_stability(&req, attempt.fetch(&reg, &req).await.unwrap(), 1210, 600),
        Err(ReadError::TargetMismatch)
    );
}

#[tokio::test]
async fn endpoint_replacement_requires_new_database_registration_and_service_permission_version() {
    let config = installed(1);
    let mut same_registration = grant(1, 2);
    same_registration.expected.revision = 1;
    assert_eq!(
        config
            .replace(
                ServiceSubject::new(id("collector-service")),
                same_registration,
                "https://new.invalid",
                credential()
            )
            .await
            .err()
            .unwrap(),
        Error::Changed
    );
    let mut same_permission = grant(1, 1);
    same_permission.expected.revision = 2;
    assert_eq!(
        config
            .replace(
                ServiceSubject::new(id("collector-service")),
                same_permission,
                "https://new.invalid",
                credential()
            )
            .await
            .err()
            .unwrap(),
        Error::Changed
    );
    let mut wrong_instance = grant(2, 2);
    wrong_instance.expected.revision = 2;
    assert_eq!(
        config
            .replace(
                ServiceSubject::new(id("collector-service")),
                wrong_instance,
                "https://new.invalid",
                credential()
            )
            .await
            .err()
            .unwrap(),
        Error::Changed
    );
}
#[tokio::test]
async fn expired_service_permission_after_response_blocks_commit_gate() {
    let config = installed(1);
    let clock = TestClock::at(1210);
    let attempt = Attempt::start(&config, Memory::fixture(), clock.clone())
        .await
        .unwrap();
    let reg = attempt.expected();
    attempt.fetch(&reg, &request(&reg, 1210)).await.unwrap();
    clock.0.store(5000, Ordering::SeqCst);
    assert!(matches!(
        attempt.lock_authority().await,
        Err(Error::Unauthorized)
    ));
}

#[tokio::test]
async fn already_revoked_permission_never_starts_transport() {
    let config = installed(1);
    let memory = Memory::fixture();
    let calls = memory.calls.clone();
    let attempt = Attempt::start(&config, memory, TestClock::at(1210))
        .await
        .unwrap();
    let reg = attempt.expected();
    config.revoke().await;
    assert!(matches!(
        attempt.fetch(&reg, &request(&reg, 1210)).await,
        Err(Error::Unauthorized)
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[cfg(feature = "postgres-integration")]
mod postgres;
