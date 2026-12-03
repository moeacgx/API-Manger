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
