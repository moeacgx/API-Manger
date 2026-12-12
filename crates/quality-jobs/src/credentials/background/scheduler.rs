//! 宿主批准的登记模板只决定能否申请许可；当前数据库门禁仍决定能否发送。
use super::*;
use api_manger_quality::QualityExecutor;
use std::{collections::HashSet, ops::RangeInclusive};

/// 必须来自当前服务方的受保护批准记录，不能从 Claim 或用户输入推导。
/// 绝对期限不会随领取续期；计划版本范围和操作者名单均须显式给出。
pub struct SchedulePermission {
    pub actors: Vec<i64>,
    pub plan_key: String,
    pub plan_versions: RangeInclusive<i64>,
    pub expires_at: DateTime<Utc>,
    pub allow_periodic: bool,
}

/// 安装侧证据：精确端点登记、带版本的凭据引用以及服务方批准范围。
/// 不支持反序列化、环境加载或由队列自动生成；持有此构造器的宿主是信任边界。
pub struct ApprovedRegistration {
    endpoint: RegisteredEndpoint,
    reference: Reference,
    permission: SchedulePermission,
}
impl ApprovedRegistration {
    #[cfg(feature = "postgres-integration")]
    pub fn fixture_target(
        &self,
        binding: &ModelBinding,
        base: &str,
    ) -> Result<AuthorizedTarget, Reason> {
        if binding != &self.endpoint.binding {
            return Err(Reason::AuthorizationDenied);
        }
        self.endpoint
            .apply_adapters(AuthorizedTarget::protocol_fixture(
                binding.clone(),
                base,
                "registered-fixture".into(),
                self.endpoint.capabilities(),
            )?)
    }

    pub fn new(
        endpoint: RegisteredEndpoint,
        reference: Reference,
        permission: SchedulePermission,
    ) -> Result<Self, Error> {
        let unique: HashSet<_> = permission.actors.iter().collect();
        if endpoint.source != Source::AuthorizedTrial
            || reference.scope != endpoint.scope
            || reference.purpose != Purpose::ModelTest
            || reference.id <= 0
            || reference.version <= 0
            || permission.actors.is_empty()
            || permission.actors.iter().any(|actor| *actor <= 0)
            || unique.len() != permission.actors.len()
            || permission.plan_key.trim().is_empty()
            || *permission.plan_versions.start() <= 0
            || permission.plan_versions.is_empty()
        {
            return Err(Error::Invalid);
        }
        if let Some(fingerprint) = &endpoint.fingerprint {
            let plan_version = fingerprint.plan_version_number().ok_or(Error::Invalid)?;
            let approval_expires_ms = u64::try_from(permission.expires_at.timestamp_millis())
                .map_err(|_| Error::Invalid)?;
            if !fingerprint.matches_registered_binding(&endpoint.binding)
                || fingerprint.plan_key() != permission.plan_key
                || !permission.plan_versions.contains(&plan_version)
                || !(1..=20).contains(&fingerprint.round())
                || !fingerprint.within_approval_expiry(approval_expires_ms)
            {
                return Err(Error::Invalid);
            }
        }
        Ok(Self {
            endpoint,
            reference,
            permission,
        })
    }

    fn matches(&self, claim: &Claim, now: DateTime<Utc>) -> bool {
        self.endpoint.source == Source::AuthorizedTrial
            && self.endpoint.matches(&claim.snapshot)
            && reference_matches(self.reference, &claim.snapshot)
            && self.permission.actors.contains(&claim.actor)
            && self.permission.plan_key == claim.key
            && self.permission.plan_versions.contains(&claim.version)
            && self.permission.expires_at > now
            && claim.snapshot.expires_at > now
            && (!claim.periodic || self.permission.allow_periodic)
    }
}

/// 仅受信宿主装配。队列、安装器使用同一连接池，不向外返回可混接的委托或端口。
pub struct TrustedScheduler<S: CredentialStore, V: Validator> {
    pub(crate) jobs: QualityJobs,
    registrations: Vec<ApprovedRegistration>,
    credentials: Credentials<S, V>,
    executor: Arc<QualityExecutor>,
}
impl<S: CredentialStore, V: Validator> TrustedScheduler<S, V> {
    pub fn new(
        jobs: QualityJobs,
        registrations: Vec<ApprovedRegistration>,
        credentials: Credentials<S, V>,
        executor: QualityExecutor,
    ) -> Result<Self, Error> {
        if jobs.identity.is_some() || jobs.delegation.is_some() {
            return Err(Error::Forbidden);
        }
        validate_registrations(&registrations)?;
        Ok(Self {
            jobs,
            registrations,
            credentials,
            executor: Arc::new(executor),
        })
    }

    /// 与 run_trusted 相同的单次派发入口，适用于宿主已有领取循环的情况。
    /// Claim 必须来自此队列；模板匹配后还须 issue/gate 核对持久租约及所有版本。
    pub async fn execute_claim(&self, claim: &Claim) -> Result<(), Error> {
        self.dispatch(claim, Dispatch::Execute).await
    }

    /// 仅 PG 回归的精确意图 seam：不解密、不解析主机、不调用 HTTP 或夹具端口。
    /// 提交后按未知结果结束，保留计费；与正式入口共用匹配、issue、finish 和撤销。
    #[cfg(feature = "postgres-integration")]
    pub async fn reserve_sample_for_test(&self, claim: &Claim, sample: &str) -> Result<(), Error> {
        self.dispatch(claim, Dispatch::Reserve(sample.to_owned()))
            .await
    }

    async fn dispatch(&self, claim: &Claim, dispatch: Dispatch) -> Result<(), Error> {
        // 宿主时钟只做提前拒绝；issue 和每个发送意图使用数据库 clock_timestamp。
        let registration = match select(&self.registrations, claim, Utc::now()) {
            Ok(registration) => registration,
            Err(reason) => return self.jobs.finish(claim, Err(reason)).await,
        };
        let installation = TrustedInstallation::new(self.jobs.pool.clone());
        // 不把批准模板的有效期滚动延长；同时收紧到当前目录快照和单次许可一小时上限。
        let expires = registration
            .permission
            .expires_at
            .min(claim.snapshot.expires_at)
            .min(Utc::now() + chrono::Duration::minutes(59));
        let (jobs, authority) = match installation
            .issue(
                claim,
                registration.reference,
                registration.endpoint.clone(),
                expires,
                registration.permission.allow_periodic,
            )
            .await
        {
            Ok(issued) => issued,
            // 发放存储失败/提交回执未知不能降级、试走其它端口或记为完成。
            Err(Error::Unavailable) => return Err(Error::Unavailable),
            Err(_) => {
                return self
                    .jobs
                    .finish(claim, Err(Reason::AuthorizationDenied))
                    .await;
            }
        };
        let trial = jobs.background_trial(claim, &self.credentials);
        let outcome = match dispatch {
            Dispatch::Execute => trial.execute(&self.executor).await,
            #[cfg(feature = "postgres-integration")]
            Dispatch::Reserve(sample) => {
                let result = trial.reserve_sample(&claim.snapshot.binding, &sample).await;
                jobs.finish(claim, Err(result.err().unwrap_or(Reason::Timeout)))
                    .await
            }
        };
        // 正常返回释放许可而不删除墓碑。取消任务时无法异步释放，绝对期限和租约继续封闭它。
        let revoked = installation.revoke(authority).await;
        outcome.and(revoked)
    }
}

enum Dispatch {
    Execute,
    #[cfg(feature = "postgres-integration")]
    Reserve(String),
}

fn validate_registrations(registrations: &[ApprovedRegistration]) -> Result<(), Error> {
    let mut seen = HashSet::new();
    for registration in registrations {
        // 同计划同线路只接受一份当前登记，不按顺序挑选过期版本或含糊的许可。
        if !seen.insert((
            &registration.permission.plan_key,
            &registration.endpoint.binding.line_id,
        )) {
            return Err(Error::Invalid);
        }
    }
    Ok(())
}

fn select<'a>(
    registrations: &'a [ApprovedRegistration],
    claim: &Claim,
    now: DateTime<Utc>,
) -> Result<&'a ApprovedRegistration, Reason> {
    let mut candidates = registrations.iter().filter(|registration| {
        registration.permission.plan_key == claim.key
            && registration.endpoint.binding.line_id == claim.snapshot.binding.line_id
    });
    let registration = candidates.next().ok_or(Reason::CheckNotConfigured)?;
    if candidates.next().is_some() || !registration.matches(claim, now) {
        return Err(Reason::AuthorizationDenied);
    }
    Ok(registration)
}

#[cfg(test)]
mod tests {
    use super::super::runtime_tests::{claim, reference};
    use super::*;

    fn approved() -> ApprovedRegistration {
        let c = claim();
        ApprovedRegistration::new(
            RegisteredEndpoint::trusted(
                reference().scope,
                c.snapshot.binding,
                1,
                Source::AuthorizedTrial,
                "https://approved.invalid/v1".into(),
            )
            .unwrap(),
            reference(),
            SchedulePermission {
                actors: vec![11],
                plan_key: "plan".into(),
                plan_versions: 1..=2,
                expires_at: Utc::now() + chrono::Duration::minutes(5),
                allow_periodic: false,
            },
        )
        .unwrap()
    }

    #[test]
    fn precise_host_registration_and_clock_boundary_are_required_without_io() {
        let registrations = vec![approved()];
        let now = Utc::now();
        let c = claim();
        assert!(select(&registrations, &c, now).is_ok());
        assert!(matches!(
            select(&[], &c, now),
            Err(Reason::CheckNotConfigured)
        ));
        for field in 0..15 {
            let mut changed = c.clone();
            match field {
                0 => changed.snapshot.binding.line_id.push('x'),
                1 => changed.snapshot.binding.group_id.push('x'),
                2 => changed.snapshot.binding.request_model.push('x'),
                3 => changed.snapshot.binding.expected_model.push('x'),
                4 => changed.snapshot.binding.mapping_version.push('x'),
                5 => changed.snapshot.instance_id = Some(70),
                6 => changed.snapshot.upstream_target_id = Some(80),
                7 => changed.snapshot.registration_version += 1,
                8 => changed.snapshot.credential_id = Some(90),
                9 => changed.snapshot.credential_version = Some(100),
                10 => changed.actor += 1,
                11 => changed.key.push('x'),
                12 => changed.version = 3,
                13 => changed.periodic = true,
                _ => changed.snapshot.source = Source::ProtocolFixture,
            }
            assert!(
                select(&registrations, &changed, now).is_err(),
                "field={field}"
            );
        }
        let expires = registrations[0].permission.expires_at;
        assert!(
            select(
                &registrations,
                &c,
                expires - chrono::Duration::nanoseconds(1)
            )
            .is_ok()
        );
        assert!(select(&registrations, &c, expires).is_err());
        assert!(select(&registrations, &c, expires + chrono::Duration::seconds(1)).is_err());
        let mut c = c;
        c.snapshot.expires_at = now;
        assert!(select(&registrations, &c, now).is_err());
    }

    #[test]
    fn duplicate_or_ambiguous_registration_never_selects_the_first_candidate() {
        let mut second = approved();
        second.endpoint.registration_version = 2;
        let registrations = vec![approved(), second];
        assert_eq!(validate_registrations(&registrations), Err(Error::Invalid));
        assert!(matches!(
            select(&registrations, &claim(), Utc::now()),
            Err(Reason::AuthorizationDenied)
        ));
        let duplicate = vec![approved(), approved()];
        assert_eq!(validate_registrations(&duplicate), Err(Error::Invalid));
    }

    #[test]
    fn explicit_periodic_and_plan_range_are_bounded() {
        let mut approved = approved();
        approved.permission.allow_periodic = true;
        let registrations = vec![approved];
        let mut c = claim();
        c.periodic = true;
        c.version = 2;
        assert!(select(&registrations, &c, Utc::now()).is_ok());
        c.version = 0;
        assert!(select(&registrations, &c, Utc::now()).is_err());
    }

    #[test]
    fn missing_or_duplicate_actor_and_nonformal_source_are_rejected() {
        for actors in [vec![], vec![11, 11], vec![0]] {
            let mut registration = approved();
            registration.permission.actors = actors;
            assert!(
                ApprovedRegistration::new(
                    registration.endpoint,
                    registration.reference,
                    registration.permission
                )
                .is_err()
            );
        }
        let mut registration = approved();
        registration.endpoint.source = Source::ProtocolFixture;
        assert!(
            ApprovedRegistration::new(
                registration.endpoint,
                registration.reference,
                registration.permission
            )
            .is_err()
        );
    }

    #[cfg(feature = "postgres-integration")]
    #[tokio::test]
    async fn actual_dispatch_storage_failure_never_succeeds_or_uses_a_fallback() {
        use api_manger_access::{
            Secret,
            credentials::{KeyRing, Verdict},
            postgres::PostgresStore,
        };
        struct NeverValidate;
        impl Validator for NeverValidate {
            async fn validate(&self, _: Scope, _: Purpose, _: &Secret) -> Verdict {
                panic!("排程不得回退到凭据验证或其它出站端口")
            }
        }
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
            .unwrap();
        pool.close().await;
        for registrations in [vec![], vec![approved()]] {
            let credentials = Credentials::new(
                PostgresStore::new(pool.clone()),
                KeyRing::from_test_config(Secret::new(format!("1;1:{}", "ab".repeat(32)))).unwrap(),
                NeverValidate,
                std::time::Duration::from_secs(1),
            )
            .unwrap();
            let scheduler = TrustedScheduler::new(
                QualityJobs::worker(pool.clone()),
                registrations,
                credentials,
                QualityExecutor::new(1).unwrap(),
            )
            .unwrap();
            assert_eq!(
                scheduler.execute_claim(&claim()).await,
                Err(Error::Unavailable)
            );
            crate::worker::run_trusted(scheduler, std::future::ready(())).await;
        }
    }
}
