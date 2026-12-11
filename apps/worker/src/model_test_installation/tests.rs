use super::*;
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

fn document() -> Value {
    json!({
        "format": 1, "maximum_concurrency": 2,
        "registrations": [{
            "instance_id": 7, "upstream_target_id": 8,
            "credential_id": 9, "credential_version": 10,
            "binding": {"line_id":"line", "group_id":"group", "request_model":"alias",
                "expected_model":"canonical", "mapping_version":"v1"},
            "registration_version": 3, "endpoint":"https://approved.invalid/v1",
            "actors":[11], "plan_key":"plan", "plan_version_min":1, "plan_version_max":2,
            "allow_periodic":false, "expires_at":"2099-01-01T00:00:00Z"
        }]
    })
}

fn parse(value: &Value) -> Result<Approved, &'static str> {
    parse_registrations(&serde_json::to_vec(value).unwrap(), Utc::now())
}

fn format_two() -> Value {
    let mut value = document();
    value["format"] = json!(2);
    value["registrations"][0]["artifacts"] = json!({
        "html":"chat_completions_v1",
        "policy":{"maximum_bytes":1024,"job_bytes":4096,"instance_bytes":8192,"retention_seconds":3600}
    });
    value
}

#[test]
fn chat_stream_options_follow_registration_version_and_reject_unknown_fields() {
    let mut current = format_two();
    let mut legacy = document();
    assert!(parse(&legacy).is_ok());
    assert!(parse(&current).is_ok());
    legacy["registrations"][0]["chat_streaming"] = json!(false);
    assert!(parse(&legacy).is_err());
    current["registrations"][0]["chat_stream_usage"] = json!(false);
    assert!(parse(&current).is_err());
    current["registrations"][0]["chat_streaming"] = json!(true);
    current["registrations"][0]["chat_stream_logprobs"] = json!(true);
    current["registrations"][0]["artifacts"]["image"] =
        json!("images_generate_base64_png_stream_v1");
    assert!(parse(&current).is_ok());
    current["registrations"][0]["chat_stream_usage"] = Value::Null;
    assert!(parse(&current).is_err());
    current["registrations"][0]["chat_stream_usage"] = json!(true);
    current["registrations"][0]["chat_unknown"] = json!(true);
    assert!(parse(&current).is_err());
}

#[cfg(feature = "postgres-integration")]
#[tokio::test]
async fn parsed_streaming_and_legacy_registrations_reach_real_http_once() {
    use api_manger_quality::{
        AuthorizedTarget, AuthorizedTargetPort, CheckKind, CheckSpec, ModelBinding, OutputMode,
        QualityExecutor, QualityPlan, Reason, RoundLimits,
    };
    use std::time::Duration;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    struct Port(ApprovedRegistration, String);
    impl AuthorizedTargetPort for Port {
        async fn authorize(&self, binding: &ModelBinding) -> Result<AuthorizedTarget, Reason> {
            self.0.fixture_target(binding, &self.1)
        }
    }

    for streaming in [false, true] {
        let mut registration = if streaming { format_two() } else { document() };
        if streaming {
            registration["registrations"][0]["chat_streaming"] = json!(true);
        }
        let mut approved = parse(&registration).unwrap();
        let binding = approved.bindings.pop().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let fixture = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let payload: Value = loop {
                let mut buffer = [0; 1024];
                let count = socket.read(&mut buffer).await.unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
                if let Some(end) = request.windows(4).position(|part| part == b"\r\n\r\n")
                    && let Ok(payload) = serde_json::from_slice(&request[end + 4..])
                {
                    break payload;
                }
            };
            let (media, body) = if streaming {
                (
                    "text/event-stream",
                    concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"OK\"},\"finish_reason\":\"stop\"}]}\n\n",
                        "data: {\"choices\":[],\"usage\":{\"completion_tokens\":2}}\n\n",
                        "data: [DONE]\n\n"
                    ),
                )
            } else {
                (
                    "application/json",
                    r#"{"choices":[{"message":{"content":"OK"},"finish_reason":"stop"}],"usage":{"completion_tokens":2}}"#,
                )
            };
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {media}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(reply.as_bytes()).await.unwrap();
            payload
        });
        let port = Port(approved.registrations.pop().unwrap(), base);
        let mut unregistered = binding.clone();
        unregistered.line_id = "unregistered".into();
        assert!(port.authorize(&unregistered).await.is_err());
        let round = QualityExecutor::new(1)
            .unwrap()
            .run_round(
                &port,
                binding,
                QualityPlan {
                    key: "plan".into(),
                    version: "1".into(),
                    round: 1,
                    minimum_observation_ms: 0,
                    checks: vec![CheckSpec {
                        kind: CheckKind::Availability,
                        version: "1".into(),
                        sample_bank_version: "bank-v1".into(),
                        required: true,
                        configured: true,
                        samples: 1,
                        minimum_samples: 1,
                    }],
                    cache_policy: None,
                },
                RoundLimits {
                    maximum_requests: 1,
                    maximum_duration: Duration::from_secs(3),
                    request_timeout: Duration::from_secs(2),
                    maximum_response_bytes: 8192,
                },
            )
            .await
            .unwrap();
        assert_eq!(round.requests_used, 1);
        let speed = round.checks[0].samples[0]
            .output_performance
            .as_ref()
            .unwrap();
        assert_eq!(
            speed.mode,
            if streaming {
                OutputMode::TextStream
            } else {
                OutputMode::TextFinal
            }
        );
        assert_eq!(speed.output_tokens, Some(2));
        assert_eq!(speed.first_text_ms.is_some(), streaming);
        assert!(speed.post_first_output_tokens.is_none());
        let payload = fixture.await.unwrap();
        assert_eq!(payload["model"], "alias");
        assert_eq!(payload["stream"], streaming);
        assert_eq!(
            payload["stream_options"]["include_usage"].as_bool(),
            streaming.then_some(true)
        );
    }
}

fn format_three_fingerprint() -> Value {
    json!({
        "license_approved":true,
        "workspace_path":std::env::temp_dir().join("fp-workspace").to_string_lossy(),
        "reference_path":std::env::temp_dir().join("fp-reference").to_string_lossy(),
        "bank_sha256":"a".repeat(64),
        "detector_sha256":"b".repeat(64),
        "reference_version":"fixture-v1",
        "binding":{"line_id":"line","group_id":"group","request_model":"alias",
            "expected_model":"canonical","mapping_version":"v1"},
        "plan_key":"plan", "plan_version":1, "round":1,
        "expires_at":"2099-01-01T00:00:00Z", "max_output_tokens":2048,
        "token_ceiling":8192, "cost_micros_cny":7, "billing_version":"bill-v1"
    })
}

fn fingerprint_config(value: &Value) -> FingerprintConfig {
    serde_json::from_value(value.clone()).unwrap()
}

struct SyntheticKeyFile(PathBuf);
impl SyntheticKeyFile {
    fn new() -> Self {
        use std::io::Write;
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp/model-test-unit");
        fs::create_dir_all(&directory).unwrap();
        let directory = directory.canonicalize().unwrap();
        let path = directory.join(format!(
            "{}-{}.keys",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path).unwrap();
        write!(file, "1;1:{}", "ab".repeat(32)).unwrap();
        Self(path)
    }
    fn keys(&self) -> KeyRing {
        KeyRing::from_file(&self.0).unwrap()
    }
}
impl Drop for SyntheticKeyFile {
    fn drop(&mut self) {
        fs::remove_file(&self.0).unwrap();
    }
}

#[test]
fn default_and_partial_configuration_cannot_invoke_loader() {
    assert!(
        Installation::load(None, None, |_, _| panic!("默认禁止加载"))
            .unwrap()
            .0
            .is_none()
    );
    let path = std::env::current_dir().unwrap().join("synthetic");
    for (r, k) in [
        (Some(path.as_os_str()), None),
        (None, Some(path.as_os_str())),
        (Some(path.as_os_str()), Some(path.as_os_str())),
    ] {
        assert!(Installation::load(r, k, |_, _| panic!("无完整路径禁止加载")).is_err());
    }
    let other = path.with_file_name("other");
    assert!(
        Installation::load(Some(path.as_os_str()), Some(other.as_os_str()), |_, _| Err(
            INVALID
        ))
        .is_err()
    );
}

#[test]
fn exact_registration_bounds_and_absolute_expiration() {
    let approved = parse(&document()).unwrap();
    assert_eq!(approved.registrations.len(), 1);
    assert_eq!(approved.maximum_concurrency, 2);
    let deadline = DateTime::parse_from_rfc3339("2099-01-01T00:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let bytes = serde_json::to_vec(&document()).unwrap();
    assert!(parse_registrations(&bytes, deadline - chrono::Duration::nanoseconds(1)).is_ok());
    assert!(parse_registrations(&bytes, deadline).is_err());
    assert!(parse_registrations(&bytes, deadline + chrono::Duration::seconds(1)).is_err());
    for (key, value) in [
        ("format", json!(2)),
        ("format", json!(0)),
        ("format", json!(3)),
        ("maximum_concurrency", json!(0)),
        ("maximum_concurrency", json!(9)),
        ("registrations", json!([])),
        ("extra", json!(true)),
    ] {
        let mut changed = document();
        changed[key] = value;
        assert!(parse(&changed).is_err());
    }
    let mut too_many = document();
    too_many["registrations"] = json!(vec![document()["registrations"][0].clone(); 65]);
    assert!(parse(&too_many).is_err());
    assert!(parse_registrations(&vec![b' '; MAX_REGISTRATION_BYTES + 1], Utc::now()).is_err());
}

#[test]
fn format_one_remains_text_only_and_format_two_requires_an_explicit_artifact() {
    let version_one = parse(&document()).unwrap();
    assert_eq!(version_one.artifact_modes, vec![None]);
    let version_two = format_two();
    assert_eq!(
        parse(&version_two).unwrap().artifact_modes,
        vec![Some(ArtifactMode::Html)]
    );

    let mut forbidden_v1 = document();
    forbidden_v1["registrations"][0]["artifacts"] = json!(null);
    assert!(parse(&forbidden_v1).is_err());
    forbidden_v1["registrations"][0]["artifacts"] = json!({
        "html":"chat_completions_v1",
        "policy":{"maximum_bytes":1024,"job_bytes":4096,"instance_bytes":8192,"retention_seconds":3600}
    });
    assert!(parse(&forbidden_v1).is_err());
    let mut missing_v2 = document();
    missing_v2["format"] = json!(2);
    assert!(parse(&missing_v2).is_err());
    let mut null_v2 = format_two();
    null_v2["registrations"][0]["artifacts"] = json!(null);
    assert!(parse(&null_v2).is_err());
    let mut empty_v2 = format_two();
    empty_v2["registrations"][0]["artifacts"] = json!({
        "policy":{"maximum_bytes":1024,"job_bytes":4096,"instance_bytes":8192,"retention_seconds":3600}
    });
    assert!(parse(&empty_v2).is_err());

    // format 2 只给所选登记启用作品；另一条精确登记仍保持纯文本。
    let mut mixed = format_two();
    let mut text_registration = document()["registrations"][0].clone();
    text_registration["plan_key"] = json!("other-plan");
    text_registration["binding"]["line_id"] = json!("other-line");
    mixed["registrations"]
        .as_array_mut()
        .unwrap()
        .push(text_registration);
    assert_eq!(
        parse(&mixed).unwrap().artifact_modes,
        vec![Some(ArtifactMode::Html), None]
    );

    let mut duplicate_registration = format_two();
    let repeated = duplicate_registration["registrations"][0].clone();
    duplicate_registration["registrations"]
        .as_array_mut()
        .unwrap()
        .push(repeated);
    assert!(parse(&duplicate_registration).is_err());
}

#[test]
fn format_two_selects_only_closed_protocols_and_independent_media() {
    let mut html = format_two();
    html["registrations"][0]["artifacts"]
        .as_object_mut()
        .unwrap()
        .remove("image");
    assert_eq!(
        parse(&html).unwrap().artifact_modes,
        vec![Some(ArtifactMode::Html)]
    );

    let mut image = format_two();
    image["registrations"][0]["artifacts"] = json!({
        "image":"images_generate_base64_png_v1",
        "policy":{"maximum_bytes":128,"job_bytes":128,"instance_bytes":128,"retention_seconds":1}
    });
    assert_eq!(
        parse(&image).unwrap().artifact_modes,
        vec![Some(ArtifactMode::Image)]
    );

    let mut both = format_two();
    both["registrations"][0]["artifacts"]["image"] = json!("images_generate_base64_png_v1");
    assert_eq!(
        parse(&both).unwrap().artifact_modes,
        vec![Some(ArtifactMode::HtmlAndImage)]
    );

    for (key, value) in [
        ("html", json!("images_generate_base64_png_v1")),
        ("image", json!("chat_completions_v1")),
        ("html", json!("unknown")),
        ("image", json!("unknown")),
        ("extra", json!(true)),
    ] {
        let mut invalid = format_two();
        invalid["registrations"][0]["artifacts"][key] = value;
        assert!(parse(&invalid).is_err(), "作品登记字段 {key}");
    }

    // null 不是显式关闭或省略，不能与一份有效作品许可并存。
    let mut null_image = format_two();
    null_image["registrations"][0]["artifacts"]["image"] = json!(null);
    assert!(parse(&null_image).is_err());
    let mut null_html = format_two();
    null_html["registrations"][0]["artifacts"]["html"] = json!(null);
    assert!(parse(&null_html).is_err());
}

#[test]
fn artifact_budgets_and_duplicate_or_unknown_keys_are_closed() {
    let valid = format_two();
    let policy = valid["registrations"][0]["artifacts"]["policy"].clone();
    for (key, value) in [
        ("maximum_bytes", json!(127)),
        ("maximum_bytes", json!(4_194_305)),
        ("maximum_bytes", json!("1024")),
        ("job_bytes", json!(1023)),
        ("job_bytes", json!(67_108_865)),
        ("instance_bytes", json!(4095)),
        ("instance_bytes", json!(1_073_741_825)),
        ("retention_seconds", json!(0)),
        ("retention_seconds", json!(604801)),
        ("retention_seconds", json!(1.5)),
        ("extra", json!(1)),
    ] {
        let mut invalid = valid.clone();
        invalid["registrations"][0]["artifacts"]["policy"][key] = value;
        assert!(parse(&invalid).is_err(), "预算字段 {key}");
    }
    for key in policy.as_object().unwrap().keys() {
        let mut missing = valid.clone();
        missing["registrations"][0]["artifacts"]["policy"]
            .as_object_mut()
            .unwrap()
            .remove(key);
        assert!(parse(&missing).is_err(), "预算缺字段 {key}");
    }

    let raw = serde_json::to_string(&valid).unwrap();
    for duplicate in [
        raw.replacen(
            "\"artifacts\":{",
            "\"artifacts\":{\"html\":\"chat_completions_v1\",",
            1,
        ),
        raw.replacen(
            "\"maximum_bytes\":1024",
            "\"maximum_bytes\":1024,\"maximum_bytes\":1024",
            1,
        ),
        raw.replacen("\"policy\":{", "\"policy\":{\"job_bytes\":4096,", 1),
    ] {
        assert!(parse_registrations(duplicate.as_bytes(), Utc::now()).is_err());
    }
}

#[test]
fn artifact_permission_does_not_relax_exact_binding_or_other_registration_fields() {
    let original = format_two();
    for (path, value) in [
        ("binding.line_id", json!("other")),
        ("binding.group_id", json!("other")),
        ("binding.request_model", json!("other")),
        ("binding.expected_model", json!("other")),
        ("binding.mapping_version", json!("other")),
        ("registration_version", json!(4)),
        ("credential_id", json!(10)),
        ("credential_version", json!(11)),
    ] {
        let mut changed = original.clone();
        let (parent, key) = path.split_once('.').unwrap_or(("", path));
        if parent.is_empty() {
            changed["registrations"][0][key] = value;
        } else {
            changed["registrations"][0][parent][key] = value;
        }
        // 每份仍须自身完整有效；不得用作品声明使错形/非精确输入通过。
        if path.starts_with("binding.") {
            let parsed = parse(&changed).unwrap();
            let expected = serde_json::from_value::<ModelBinding>(
                changed["registrations"][0]["binding"].clone(),
            )
            .unwrap();
            assert_eq!(parsed.bindings[0], expected);
        } else {
            assert!(parse(&changed).is_ok()); // 数据库当前版本仍由既有栅栏复核。
        }
    }
    for (path, value) in [
        ("binding.line_id", json!("")),
        ("binding.group_id", json!(" ")),
        ("binding.request_model", json!("alias\n")),
        ("binding.expected_model", json!("x".repeat(201))),
        ("binding.mapping_version", json!(null)),
    ] {
        let mut changed = original.clone();
        let (_, key) = path.split_once('.').unwrap();
        changed["registrations"][0]["binding"][key] = value;
        assert!(parse(&changed).is_err());
    }
}

#[test]
fn format_three_has_explicit_isolated_fingerprint_without_fallback() {
    let mut root = document();
    root["format"] = json!(3);
    root["registrations"][0]["fingerprint"] = format_three_fingerprint();
    let decoded = decode_document(&serde_json::to_vec(&root).unwrap()).unwrap();
    assert_eq!(decoded.format, 3);
    assert!(matches!(
        decoded.registrations[0].fingerprint,
        FingerprintField::Value(_)
    ));
    let binding = ModelBinding {
        line_id: "line".into(),
        group_id: "group".into(),
        request_model: "alias".into(),
        expected_model: "canonical".into(),
        mapping_version: "v1".into(),
    };
    let config = fingerprint_config(&format_three_fingerprint());
    let expiration = DateTime::parse_from_rfc3339("2099-01-01T00:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    assert_eq!(
        validate_fingerprint_config(
            &config,
            &binding,
            "plan",
            1,
            2,
            DateTime::parse_from_rfc3339("2100-01-01T00:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
            Utc::now()
        )
        .unwrap(),
        (
            expiration,
            PathBuf::from(config.workspace_path),
            PathBuf::from(config.reference_path)
        )
    );

    let mut missing = document();
    missing["format"] = json!(3);
    assert!(decode_document(&serde_json::to_vec(&missing).unwrap()).is_err());
    root["registrations"][0]["fingerprint"] = json!(null);
    assert!(decode_document(&serde_json::to_vec(&root).unwrap()).is_err());
    root["registrations"][0]["fingerprint"] = format_three_fingerprint();
    root["registrations"][0]["fingerprint"]["extra"] = json!(1);
    assert!(decode_document(&serde_json::to_vec(&root).unwrap()).is_err());
    let raw = serde_json::to_string(&root).unwrap();
    let clean = serde_json::to_string(&{
        let mut root = document();
        root["format"] = json!(3);
        root["registrations"][0]["fingerprint"] = format_three_fingerprint();
        root
    })
    .unwrap();
    for duplicate in [
        clean.replacen("\"format\":3", "\"format\":3,\"format\":3", 1),
        clean.replacen(
            "\"license_approved\":true",
            "\"license_approved\":true,\"license_approved\":true",
            1,
        ),
        clean.replacen(
            "\"bank_sha256\":",
            "\"bank_sha256\":\"a\",\"bank_sha256\":",
            1,
        ),
    ] {
        assert!(decode_document(duplicate.as_bytes()).is_err());
    }
    assert!(raw.contains("\"extra\""));
}

#[test]
fn fingerprint_permit_is_exact_bounded_and_expires_before_the_parent_registration() {
    let base = format_three_fingerprint();
    let binding = ModelBinding {
        line_id: "line".into(),
        group_id: "group".into(),
        request_model: "alias".into(),
        expected_model: "canonical".into(),
        mapping_version: "v1".into(),
    };
    let parent = DateTime::parse_from_rfc3339("2099-06-01T00:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let now = Utc::now();
    for (key, value) in [
        ("license_approved", json!(false)),
        ("reference_version", json!("")),
        ("bank_sha256", json!("A".repeat(64))),
        ("detector_sha256", json!("z".repeat(64))),
        ("plan_key", json!("other")),
        ("plan_version", json!(3)),
        ("plan_version", json!(0)),
        ("round", json!(0)),
        ("round", json!(21)),
        ("max_output_tokens", json!(1327)),
        ("max_output_tokens", json!(2049)),
        ("token_ceiling", json!(0)),
        ("cost_micros_cny", json!(0)),
        ("billing_version", json!("bad\nvalue")),
        ("workspace_path", json!("relative")),
        ("expires_at", json!("2099-01-01T00:00:00+00:00")),
        ("expires_at", json!("2000-01-01T00:00:00Z")),
        ("expires_at", json!("2099-07-01T00:00:00Z")),
    ] {
        let mut invalid = base.clone();
        invalid[key] = value;
        assert!(
            validate_fingerprint_config(
                &fingerprint_config(&invalid),
                &binding,
                "plan",
                1,
                2,
                parent,
                now
            )
            .is_err(),
            "invalid {key}"
        );
    }
    for key in [
        "line_id",
        "group_id",
        "request_model",
        "expected_model",
        "mapping_version",
    ] {
        let mut invalid = base.clone();
        invalid["binding"][key] = json!("mismatch");
        assert!(
            validate_fingerprint_config(
                &fingerprint_config(&invalid),
                &binding,
                "plan",
                1,
                2,
                parent,
                now
            )
            .is_err(),
            "binding mismatch {key}"
        );
    }
    let mut crossed = base.clone();
    crossed["workspace_path"] = crossed["reference_path"].clone();
    assert!(
        validate_fingerprint_config(
            &fingerprint_config(&crossed),
            &binding,
            "plan",
            1,
            2,
            parent,
            now
        )
        .is_err()
    );
    let mut crossed = base.clone();
    crossed["plan_version"] = json!(1);
    assert!(
        validate_fingerprint_config(
            &fingerprint_config(&crossed),
            &binding,
            "different-plan",
            1,
            2,
            parent,
            now
        )
        .is_err()
    );
}

#[test]
fn malformed_ambiguous_or_unapproved_input_is_closed() {
    let original = document();
    for key in original["registrations"][0].as_object().unwrap().keys() {
        let mut changed = original.clone();
        changed["registrations"][0]
            .as_object_mut()
            .unwrap()
            .remove(key);
        assert!(parse(&changed).is_err(), "缺少字段 {key}");
    }
    for (key, value) in [
        ("instance_id", json!(0)),
        ("upstream_target_id", json!(-1)),
        ("credential_id", json!(0)),
        ("credential_version", json!(0)),
        ("registration_version", json!(0)),
        ("actors", json!([])),
        ("actors", json!([11, 11])),
        ("actors", json!([0])),
        ("actors", json!(vec![11; 65])),
        ("plan_key", json!(" ")),
        ("plan_version_min", json!(0)),
        ("plan_version_max", json!(0)),
        ("allow_periodic", json!("true")),
        ("expires_at", json!("2099-01-01T00:00:00+00:00")),
        ("expires_at", json!("2000-01-01T00:00:00Z")),
        ("expires_at", json!("invalidZ")),
        ("source", json!("simulation")),
        ("purpose", json!("upstream_admin")),
        ("endpoint", json!("http://approved.invalid/v1")),
        ("endpoint", json!("https://127.0.0.1/v1")),
        ("endpoint", json!("https://[::1]/v1")),
        ("endpoint", json!("https://localhost/v1")),
        ("endpoint", json!("https://APPROVED.invalid/v1")),
        ("endpoint", json!("https://approved.invalid/a/../v1")),
        ("endpoint", json!("https:\\approved.invalid\\v1")),
        ("endpoint", json!("https://name:secret@approved.invalid/v1")),
        (
            "endpoint",
            json!("https://approved.invalid/v1?key=synthetic"),
        ),
    ] {
        let mut changed = original.clone();
        changed["registrations"][0][key] = value;
        assert!(parse(&changed).is_err(), "错误字段 {key}");
    }
    for key in [
        "line_id",
        "group_id",
        "request_model",
        "expected_model",
        "mapping_version",
        "extra",
    ] {
        let mut changed = original.clone();
        changed["registrations"][0]["binding"][key] = json!("");
        assert!(parse(&changed).is_err());
    }
    let mut duplicate = original.clone();
    duplicate["registrations"]
        .as_array_mut()
        .unwrap()
        .push(original["registrations"][0].clone());
    assert!(parse(&duplicate).is_err());
    duplicate["registrations"][1]["credential_version"] = json!(12);
    assert!(parse(&duplicate).is_err());
    let raw = serde_json::to_string(&original).unwrap();
    for changed in [
        raw.replacen("\"format\":1", "\"format\":1,\"format\":1", 1),
        raw.replacen(
            "\"credential_id\":9",
            "\"credential_id\":9,\"credential_id\":9",
            1,
        ),
        raw.replacen(
            "\"line_id\":\"line\"",
            "\"line_id\":\"line\",\"line_id\":\"line\"",
            1,
        ),
        format!("{raw}{{}}"),
    ] {
        assert!(parse_registrations(changed.as_bytes(), Utc::now()).is_err());
    }
}

#[tokio::test]
async fn real_assembly_seam_and_shared_shutdown_do_not_access_network() {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
        .unwrap();
    pool.close().await;
    let default = Installation(None).assemble(pool.clone()).unwrap();
    assert!(matches!(default, QualityWorker::Unconfigured(_)));
    default.run(std::future::ready(())).await;
    let file = SyntheticKeyFile::new();
    let mut expired = parse(&document()).unwrap();
    expired.earliest_expiration = Utc::now();
    assert!(
        Installation(Some(Prepared {
            approved: expired,
            keys: file.keys()
        }))
        .assemble(pool.clone())
        .is_err()
    );
    let other = file.0.with_file_name("synthetic-registrations");
    let installation =
        Installation::load(Some(other.as_os_str()), Some(file.0.as_os_str()), |r, k| {
            assert_eq!(r, other);
            assert_eq!(k, file.0);
            Ok(Prepared {
                approved: parse(&document())?,
                keys: file.keys(),
            })
        })
        .unwrap();
    let configured = installation.assemble(pool).unwrap();
    assert!(matches!(configured, QualityWorker::Trusted(_)));
    configured.run(std::future::ready(())).await;
}

#[tokio::test]
async fn internal_validator_refuses_every_purpose_without_io() {
    for purpose in [
        Purpose::ModelTest,
        Purpose::UpstreamAdmin,
        Purpose::DownstreamAdmin,
    ] {
        let result = DenyValidation
            .verify(
                Scope {
                    instance_id: 1,
                    upstream_target_id: Some(2),
                },
                purpose,
                &Secret::new("synthetic-candidate".into()),
            )
            .await;
        assert!(matches!(result.verdict, Verdict::Rejected));
        assert!(result.permit.is_none());
    }
}
