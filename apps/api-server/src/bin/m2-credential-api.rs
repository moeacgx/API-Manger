//! 仅编译门禁隔离服务；正式主程序不包含或切换到此验证器。
mod credential_fixture;

use api_manger_access::{
    Secret,
    credentials::{KeyRing, Purpose, Scope, Validator, Verdict},
};
use api_manger_runtime::{Shutdown, close_pool};
use credential_fixture::{FAILURE, Fixture, Gate, Result};

const ADDRESS: &str = "127.0.0.1:18086";
const ORIGIN: &str = "http://127.0.0.1:18086";

struct Candidates {
    first: Secret,
    second: Secret,
    keys: KeyRing,
}
impl Candidates {
    fn from_env() -> Result<Self> {
        Self::read(|key| std::env::var(key).ok())
    }
    fn read(mut read: impl FnMut(&str) -> Option<String>) -> Result<Self> {
        let first = Secret::new(read("M2_CREDENTIAL_CANDIDATE_V1").ok_or(FAILURE)?);
        let second = Secret::new(read("M2_CREDENTIAL_CANDIDATE_V2").ok_or(FAILURE)?);
        let key = Secret::new(read("M2_CREDENTIAL_KEY_HEX").ok_or(FAILURE)?);
        if ![&first, &second, &key]
            .into_iter()
            .all(|value| hex64(value))
            || first == second
            || key == first
            || key == second
        {
            return Err(FAILURE);
        }
        let keys = KeyRing::from_test_config(Secret::new(format!("1;1:{}", key.as_str())))
            .map_err(|_| FAILURE)?;
        Ok(Self {
            first,
            second,
            keys,
        })
    }
}
fn hex64(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

struct FixtureValidator {
    scope: Scope,
    first: Secret,
    second: Secret,
}
impl FixtureValidator {
    fn new(fixture: Fixture, first: Secret, second: Secret) -> Result<Self> {
        if fixture.instance_id <= 0 || fixture.target_id <= 0 {
            return Err(FAILURE);
        }
        Ok(Self {
            scope: Scope {
                instance_id: fixture.instance_id,
                upstream_target_id: Some(fixture.target_id),
            },
            first,
            second,
        })
    }
}
impl Validator for FixtureValidator {
    async fn validate(&self, scope: Scope, purpose: Purpose, candidate: &Secret) -> Verdict {
        if scope == self.scope
            && purpose == Purpose::ModelTest
            && (candidate == &self.first || candidate == &self.second)
        {
            Verdict::Approved
        } else {
            Verdict::Rejected
        }
    }
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    std::panic::set_hook(Box::new(|_| eprintln!("{FAILURE}")));
    if run().await.is_err() {
        eprintln!("{FAILURE}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
async fn run() -> Result<()> {
    let gate = Gate::from_env()?;
    if std::env::args_os().len() != 1 {
        return Err(FAILURE);
    }
    let candidates = Candidates::from_env()?;
    let root = std::env::var_os("ADMIN_WEB_ROOT").ok_or(FAILURE)?;
    let addr = ADDRESS.parse().map_err(|_| FAILURE)?;
    let auth = api_server::auth::AuthConfig::parse(ORIGIN, true, addr).map_err(|_| FAILURE)?;
    let shutdown = Shutdown::install().map_err(|_| FAILURE)?;
    let pool = gate.pool()?;
    let result = async {
        let mut tx = credential_fixture::transaction(&pool, true).await?;
        let [main, _] = credential_fixture::fixtures(&mut tx).await?;
        tx.commit().await.map_err(|_| FAILURE)?;
        let validator = FixtureValidator::new(main, candidates.first, candidates.second)?;
        let mut validators = api_server::credential_commands::TrustedValidators::default();
        validators
            .register(Purpose::ModelTest, validator)
            .map_err(|_| FAILURE)?;
        let app = api_server::router_with_trusted_credentials(
            pool.clone(),
            auth,
            candidates.keys,
            validators,
        )
        .map_err(|_| FAILURE)?;
        let app = api_server::static_assets::mount(app, std::path::Path::new(&root))
            .map_err(|_| FAILURE)?;
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .map_err(|_| FAILURE)?;
        axum::serve(listener, app)
            .with_graceful_shutdown(shutdown.wait())
            .await
            .map_err(|_| FAILURE)
    }
    .await;
    close_pool(&pool).await.map_err(|_| FAILURE)?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidates(values: [Option<String>; 3]) -> Result<Candidates> {
        Candidates::read(|key| match key {
            "M2_CREDENTIAL_CANDIDATE_V1" => values[0].clone(),
            "M2_CREDENTIAL_CANDIDATE_V2" => values[1].clone(),
            "M2_CREDENTIAL_KEY_HEX" => values[2].clone(),
            _ => None,
        })
    }
    fn valid() -> [Option<String>; 3] {
        [
            Some("a".repeat(64)),
            Some("b".repeat(64)),
            Some("c".repeat(64)),
        ]
    }
    #[test]
    fn missing_invalid_or_equal_candidates_and_keys_are_rejected() {
        assert!(candidates(valid()).is_ok(), "合成配置应有效");
        for index in 0..3 {
            for invalid in [
                None,
                Some(String::new()),
                Some("A".repeat(64)),
                Some("g".repeat(64)),
                Some("a".repeat(63)),
                Some("a".repeat(65)),
                Some("中".repeat(64)),
            ] {
                let mut values = valid();
                values[index] = invalid;
                assert!(candidates(values).is_err(), "应拒绝无效秘密配置");
            }
        }
        for (from, to) in [(0, 1), (0, 2), (1, 2)] {
            let mut values = valid();
            values[to] = values[from].clone();
            assert!(candidates(values).is_err(), "秘密不得重复");
        }
    }
    #[test]
    fn invalid_fixture_identity_is_rejected() {
        for (instance_id, target_id) in [(0, 1), (1, 0), (-1, 1), (1, -1)] {
            assert!(
                FixtureValidator::new(
                    Fixture {
                        instance_id,
                        target_id
                    },
                    Secret::new("a".repeat(64)),
                    Secret::new("b".repeat(64))
                )
                .is_err(),
                "应拒绝无效目标"
            );
        }
    }
    #[tokio::test]
    async fn only_exact_model_test_scope_and_candidates_are_accepted() {
        let validator = FixtureValidator::new(
            Fixture {
                instance_id: 11,
                target_id: 13,
            },
            Secret::new("a".repeat(64)),
            Secret::new("b".repeat(64)),
        )
        .unwrap_or_else(|_| panic!("合成目标应有效"));
        for candidate in ["a".repeat(64), "b".repeat(64)] {
            assert!(
                matches!(
                    validator
                        .validate(validator.scope, Purpose::ModelTest, &Secret::new(candidate))
                        .await,
                    Verdict::Approved
                ),
                "合成候选应通过"
            );
        }
        for scope in [
            Scope {
                instance_id: 12,
                upstream_target_id: Some(13),
            },
            Scope {
                instance_id: 11,
                upstream_target_id: Some(14),
            },
            Scope {
                instance_id: 11,
                upstream_target_id: None,
            },
        ] {
            assert!(
                matches!(
                    validator
                        .validate(scope, Purpose::ModelTest, &validator.first)
                        .await,
                    Verdict::Rejected
                ),
                "越界目标应拒绝"
            );
        }
        for purpose in [Purpose::UpstreamAdmin, Purpose::DownstreamAdmin] {
            assert!(
                matches!(
                    validator
                        .validate(validator.scope, purpose, &validator.first)
                        .await,
                    Verdict::Rejected
                ),
                "其他用途应拒绝"
            );
        }
        assert!(
            matches!(
                validator
                    .validate(
                        validator.scope,
                        Purpose::ModelTest,
                        &Secret::new("d".repeat(64))
                    )
                    .await,
                Verdict::Rejected
            ),
            "错误候选应拒绝"
        );
    }
}
