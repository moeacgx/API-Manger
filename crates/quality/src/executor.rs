use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use tokio::sync::Semaphore;

use crate::{
    artifacts::{DisabledArtifactStore, HTML_PROMPT, SCENE_PROMPT, is_artifact},
    upstream, *,
};

pub const CANDY_BANK_VERSION: &str = "candy-integer-v1";
pub const EXECUTOR_VERSION: &str = "quality-http-artifacts-v2";

/// 每个调用是一条线路的一轮；排程方另行实施跨轮/跨线路的货币与令牌预算。
#[derive(Clone, Copy, Debug)]
pub struct RoundLimits {
    pub maximum_requests: u32,
    pub maximum_duration: Duration,
    pub request_timeout: Duration,
    pub maximum_response_bytes: usize,
}

impl RoundLimits {
    fn valid(self) -> bool {
        (1..=128).contains(&self.maximum_requests)
            && !self.maximum_duration.is_zero()
            && self.maximum_duration <= Duration::from_secs(55)
            && !self.request_timeout.is_zero()
            && self.request_timeout <= Duration::from_secs(10)
            && (128..=8 * 1024 * 1024).contains(&self.maximum_response_bytes)
    }
}

pub struct QualityExecutor {
    fingerprint: Option<Arc<FingerprintRegistration>>,
    client: reqwest::Client,
    permits: Arc<Semaphore>,
    pub(crate) resolver: Arc<dyn crate::egress::AddressResolver>,
}

impl QualityExecutor {
    /// 同一实例应被各线路共享，并发上限同时覆盖所有轮次及所有模型。
    pub fn new(maximum_concurrency: usize) -> Result<Self, Reason> {
        if !(1..=8).contains(&maximum_concurrency) {
            return Err(Reason::InvalidConfiguration);
        }
        Ok(Self {
            fingerprint: None,
            client: upstream::client()?,
            permits: Arc::new(Semaphore::new(maximum_concurrency)),
            resolver: Arc::new(crate::egress::SystemResolver),
        })
    }

    /// 显式安装绑定到单线路/计划版本/轮次的本地参考协议；默认不装配。
    pub fn with_fingerprint(mut self, registration: FingerprintRegistration) -> Self {
        self.fingerprint = Some(Arc::new(registration));
        self
    }
    /// 为一次受信登记创建隔离视图；客户端、解析器和同一并发闸门保持共享，
    /// 且不会继承调用者 executor 上为另一任务安装的指纹许可。
    pub fn scoped_registered_fingerprint(
        &self,
        registration: Option<Arc<FingerprintRegistration>>,
    ) -> Self {
        Self {
            fingerprint: registration,
            client: self.client.clone(),
            permits: self.permits.clone(),
            resolver: self.resolver.clone(),
        }
    }
    /// 只激活已显式登记且精确匹配的旧计划占位；不改变其它测项或默认配置。
    pub fn configure_registered_fingerprint(&self, binding: &ModelBinding, plan: &mut QualityPlan) {
        if let Some(reg) = &self.fingerprint {
            reg.configure(binding, plan);
        }
    }
    pub async fn run_round(
        &self,
        port: &impl AuthorizedTargetPort,
        binding: ModelBinding,
        plan: QualityPlan,
        limits: RoundLimits,
    ) -> Result<RoundEvidence, Reason> {
        self.run_round_with_artifacts(port, binding, plan, limits, &DisabledArtifactStore)
            .await
    }

    /// 与普通测项共享同一授权快照、轮次请求预算、截止时间和实例并发闸门。
    /// 存储端口只允许服务端注入；本轮没有自动评分或实际渲染实现。
    pub async fn run_round_with_artifacts(
        &self,
        port: &impl AuthorizedTargetPort,
        binding: ModelBinding,
        plan: QualityPlan,
        limits: RoundLimits,
        store: &impl RestrictedArtifactStore,
    ) -> Result<RoundEvidence, Reason> {
        if !binding.valid() {
            return Err(Reason::InvalidBinding);
        }
        if !limits.valid() || !valid_plan(&plan, limits) {
            return Err(Reason::InvalidConfiguration);
        }
        let started_at_ms = now_ms();
        let round_started = Instant::now();
        let deadline = round_started + limits.maximum_duration;
        // 授权端口及排队等待也占用本轮时限，不能无限等待凭据或并发许可。
        let target = tokio::time::timeout_at(deadline.into(), port.authorize(&binding))
            .await
            .map_err(|_| Reason::Timeout)??;
        if target.binding != binding {
            return Err(Reason::InvalidBinding);
        }
        let mut budget = Budget {
            used: 0,
            rate_limited: false,
            stopped: None,
            deadline,
            limits,
        };
        let mut checks = Vec::with_capacity(plan.checks.len());
        for spec in &plan.checks {
            let mut evidence = CheckEvidence {
                kind: spec.kind,
                check_version: spec.version.clone(),
                sample_bank_version: spec.sample_bank_version.clone(),
                required: spec.required,
                outcome: Outcome::InsufficientEvidence,
                reason: Reason::SamplesInsufficient,
                samples: Vec::new(),
                statistics: SampleStatistics::default(),
            };
            if !spec.configured || spec.kind == CheckKind::Veridrop {
                evidence.outcome = Outcome::NotConfigured;
                evidence.reason = Reason::CheckNotConfigured;
            } else if capability_absent(spec.kind, &target) {
                evidence.outcome = if spec.kind == CheckKind::ModelAuthenticity {
                    Outcome::NotConfigured
                } else {
                    Outcome::NotApplicable
                };
                evidence.reason = Reason::CapabilityAbsent;
            } else if is_artifact(spec.kind)
                && (!store.enabled()
                    || match spec.kind {
                        CheckKind::HtmlDrawing => target.adapters.html.is_none(),
                        CheckKind::ImageGeneration => target.adapters.image.is_none(),
                        _ => false,
                    })
            {
                evidence.outcome = Outcome::NotConfigured;
                evidence.reason = Reason::CheckNotConfigured;
            } else if spec.kind == CheckKind::ModelAuthenticity {
                match self
                    .fingerprint
                    .as_ref()
                    .ok_or(Reason::CheckNotConfigured)
                    .and_then(|reg| {
                        reg.start(
                            &target,
                            &plan,
                            spec,
                            port.fingerprint_budget(&binding),
                            limits.maximum_requests.saturating_sub(budget.used),
                            limits.maximum_response_bytes,
                        )
                    }) {
                    Err(reason) => {
                        evidence.outcome = Outcome::NotConfigured;
                        evidence.reason = reason;
                    }
                    Ok(mut fingerprint) => {
                        let check_started = Instant::now();
                        for index in 0..3 {
                            let scheduled = check_started
                                + Duration::from_millis(
                                    plan.minimum_observation_ms * index as u64 / 2,
                                );
                            if scheduled >= budget.deadline {
                                evidence.reason = Reason::BudgetLimit;
                                break;
                            }
                            tokio::time::sleep_until(scheduled.into()).await;
                            let sample = self
                                .measure(
                                    port,
                                    &target,
                                    spec,
                                    index,
                                    &mut budget,
                                    store,
                                    &plan,
                                    Some(&mut fingerprint),
                                )
                                .await;
                            let accepted = sample.outcome == Outcome::Passed;
                            evidence.samples.push(sample);
                            if !accepted || budget.stopped.is_some() {
                                break;
                            }
                        }
                        summarize(&mut evidence, spec, &plan);
                        let analysis = if Instant::now() >= budget.deadline {
                            Err(Reason::Timeout)
                        } else {
                            fingerprint.finish()
                        };
                        evidence.outcome = Outcome::InsufficientEvidence;
                        match analysis {
                            Ok(result) if Instant::now() < budget.deadline => {
                                evidence.reason = Reason::RankedCandidatesOnly;
                                evidence.statistics.fingerprint = Some(result);
                            }
                            Ok(_) => evidence.reason = Reason::Timeout,
                            Err(reason) => {
                                if evidence
                                    .samples
                                    .iter()
                                    .all(|s| s.outcome == Outcome::Passed)
                                {
                                    evidence.reason = reason;
                                }
                            }
                        }
                    }
                }
            } else if !matches!(
                spec.kind,
                CheckKind::Availability
                    | CheckKind::Candy
                    | CheckKind::CacheStability
                    | CheckKind::HtmlDrawing
                    | CheckKind::ImageGeneration
            ) {
                // 独立离线验真接口见 LocalFingerprintDetector；其它能力没有虚假回执。
                evidence.reason = Reason::AdapterPending;
            } else if spec.kind == CheckKind::CacheStability && plan.cache_policy.is_none() {
                evidence.outcome = Outcome::NotConfigured;
                evidence.reason = Reason::CheckNotConfigured;
            } else {
                let check_started = Instant::now();
                for index in 0..spec.samples {
                    if spec.samples > 1 && plan.minimum_observation_ms > 0 {
                        let offset = plan.minimum_observation_ms.saturating_mul(index as u64)
                            / (spec.samples - 1) as u64;
                        let scheduled = check_started + Duration::from_millis(offset);
                        if scheduled > budget.deadline {
                            evidence.samples.push(SampleEvidence {
                                sample_id: format!("{:?}-{}", spec.kind, index + 1),
                                concurrency_wait_ms: 0,
                                started_at_ms: now_ms(),
                                ended_at_ms: now_ms(),
                                latency_ms: None,
                                request_attempted: false,
                                request_started_at_ms: None,
                                request_ended_at_ms: None,
                                outcome: Outcome::BudgetExhausted,
                                reason: budget.limit_reason(),
                                http_status: None,
                                response_sha256: None,
                                cached_tokens: None,
                                prompt_tokens: None,
                                score: None,
                                output_performance: None,
                                artifact: None,
                            });
                            break;
                        }
                        tokio::time::sleep_until(scheduled.into()).await;
                    }
                    evidence.samples.push(
                        self.measure(port, &target, spec, index, &mut budget, store, &plan, None)
                            .await,
                    );
                    if budget.stopped.is_some() {
                        break;
                    }
                }
                summarize(&mut evidence, spec, &plan);
            }
            checks.push(evidence);
        }
        let outcome = round_outcome(&checks);
        Ok(RoundEvidence {
            binding,
            source: target.source,
            executor_version: EXECUTOR_VERSION.into(),
            plan_key: plan.key,
            plan_version: plan.version,
            round: plan.round,
            started_at_ms,
            ended_at_ms: now_ms(),
            duration_ms: round_started.elapsed().as_millis() as u64,
            maximum_duration_ms: limits.maximum_duration.as_millis() as u64,
            outcome,
            checks,
            requests_used: budget.used,
            qualifies_for_intake: false,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn measure(
        &self,
        port: &impl AuthorizedTargetPort,
        target: &AuthorizedTarget,
        spec: &CheckSpec,
        index: u32,
        budget: &mut Budget,
        store: &impl RestrictedArtifactStore,
        plan: &QualityPlan,
        mut fingerprint: Option<&mut crate::fingerprint::FingerprintRound>,
    ) -> SampleEvidence {
        let started_at_ms = now_ms();
        let mut sample = SampleEvidence {
            sample_id: fingerprint.as_ref().map_or_else(
                || format!("{:?}-{}", spec.kind, index + 1),
                |f| f.challenges[index as usize].id.clone(),
            ),
            concurrency_wait_ms: 0,
            started_at_ms,
            ended_at_ms: started_at_ms,
            latency_ms: None,
            request_attempted: false,
            request_started_at_ms: None,
            request_ended_at_ms: None,
            outcome: Outcome::InsufficientEvidence,
            reason: Reason::SamplesInsufficient,
            http_status: None,
            response_sha256: None,
            cached_tokens: None,
            prompt_tokens: None,
            score: None,
            output_performance: None,
            artifact: None,
        };
        let queue_started = Instant::now();
        let permit =
            match tokio::time::timeout_at(budget.deadline.into(), self.permits.acquire()).await {
                Ok(Ok(permit)) => Some(permit),
                _ => None,
            };
        sample.concurrency_wait_ms = queue_started.elapsed().as_millis() as u64;
        if budget.used >= budget.limits.maximum_requests
            || Instant::now() >= budget.deadline
            || permit.is_none()
        {
            sample.outcome = Outcome::BudgetExhausted;
            sample.reason = budget.limit_reason();
        } else if let Some(reason) = budget.stopped {
            sample.outcome = if reason == Reason::RateLimited {
                Outcome::BudgetExhausted
            } else {
                Outcome::Failed
            };
            sample.reason = if reason == Reason::RateLimited {
                Reason::BudgetAfterRateLimit
            } else {
                reason
            };
        } else if let Some(permit) = permit {
            // 单请求时限包括重新授权、DNS审核、客户端准备及意图提交，不能各自重置。
            let sample_deadline = budget
                .deadline
                .min(Instant::now() + budget.limits.request_timeout);
            // 排队结束后重新取得目的限定凭据，先核对登记基址再准备固定解析。
            let authorization = async {
                let fresh = port.authorize(&target.binding).await?;
                if fresh.binding != target.binding
                    || fresh.source != target.source
                    || fresh.registered_base != target.registered_base
                {
                    return Err(Reason::AuthorizationDenied);
                }
                if is_artifact(spec.kind)
                    && match spec.kind {
                        CheckKind::HtmlDrawing => {
                            fresh.adapters.html.is_none()
                                || !fresh.html_capable
                                || !fresh.text_capable
                        }
                        _ => fresh.adapters.image.is_none() || !fresh.image_capable,
                    }
                {
                    return Err(Reason::AuthorizationDenied);
                }
                if let Some(f) = &fingerprint {
                    f.registration.preflight(
                        &fresh,
                        plan,
                        spec,
                        port.fingerprint_budget(&target.binding),
                    )?;
                }
                let client =
                    crate::egress::prepare(&fresh, &*self.resolver, &self.client, sample_deadline)
                        .await?;
                if Instant::now() >= sample_deadline {
                    return Err(Reason::Timeout);
                }
                if let Some(f) = &fingerprint {
                    f.registration.preflight(
                        &fresh,
                        plan,
                        spec,
                        port.fingerprint_budget(&target.binding),
                    )?;
                }
                port.before_request(&target.binding, &sample.sample_id)
                    .await?;
                Ok((fresh, client))
            };
            let (fresh, client) =
                match tokio::time::timeout_at(sample_deadline.into(), authorization).await {
                    Ok(Ok(fresh)) => fresh,
                    result => {
                        let reason = match result {
                            Ok(Err(reason)) => reason,
                            _ => Reason::Timeout,
                        };
                        budget.stopped = Some(reason);
                        sample.outcome = Outcome::Failed;
                        sample.reason = reason;
                        sample.ended_at_ms = now_ms();
                        return sample;
                    }
                };
            let (ordinary_prompt, answer) = prompt(spec.kind, index);
            let prompt = fingerprint.as_ref().map_or(ordinary_prompt.as_str(), |f| {
                f.challenges[index as usize].prompt.as_str()
            });
            let output_tokens = fingerprint.as_ref().map(|f| f.max_output_tokens());
            let mut request_started = None;
            let result = upstream::request(
                &client,
                &fresh,
                spec.kind,
                prompt,
                sample_deadline,
                budget.limits.maximum_response_bytes.min(
                    if spec.kind == CheckKind::ImageGeneration {
                        8 * 1024 * 1024
                    } else {
                        65_536
                    },
                ),
                output_tokens,
                || {
                    budget.used += 1;
                    sample.request_attempted = true;
                    sample.request_started_at_ms = Some(now_ms());
                    request_started = Some(Instant::now());
                },
            )
            .await;
            if sample.request_attempted {
                sample.request_ended_at_ms = Some(now_ms());
            }
            if let Ok(reply) = &result {
                sample.latency_ms =
                    request_started.map(|started| started.elapsed().as_millis() as u64);
                sample.http_status = Some(reply.status);
            }
            match result {
                Ok(reply) => {
                    sample.outcome = Outcome::Passed;
                    sample.reason = Reason::Measured;
                    sample.response_sha256 = Some(reply.digest);
                    sample.cached_tokens = reply.cached_tokens;
                    sample.prompt_tokens = reply.prompt_tokens;
                    sample.output_performance = reply.output_performance;
                    if let Some(f) = &mut fingerprint
                        && let Err(reason) = f.accept(index as usize, &reply.text, reply.incomplete)
                    {
                        sample.outcome = Outcome::InsufficientEvidence;
                        sample.reason = reason;
                        budget.stopped = Some(reason);
                    }
                    if is_artifact(spec.kind) {
                        let (bytes, media_type, width, height) = match reply.image {
                            Some(image) => (
                                image.bytes,
                                "image/png",
                                Some(image.width),
                                Some(image.height),
                            ),
                            None => (
                                zeroize::Zeroizing::new(reply.text.as_bytes().to_vec()),
                                "text/html",
                                None,
                                None,
                            ),
                        };
                        let sha256 = digest(&bytes);
                        // 引用绑定精确路线、计划、轮次、题项、来源和内容，避免同组作品串线。
                        let identity = serde_json::to_vec(&(
                            &target.binding,
                            &plan.key,
                            &plan.version,
                            plan.round,
                            spec.kind,
                            &spec.version,
                            &spec.sample_bank_version,
                            &sample.sample_id,
                            target.source,
                            &sha256,
                        ))
                        .expect("固定证据字段可序列化");
                        let artifact = RestrictedArtifactEvidence {
                            binding: target.binding.clone(),
                            check: spec.kind,
                            sample_id: sample.sample_id.clone(),
                            sha256,
                            restricted_reference: format!("qa-{}", digest(&identity)),
                            media_type: media_type.into(),
                            rule_version: ARTIFACT_RULE_VERSION.into(),
                            check_version: spec.version.clone(),
                            sample_bank_version: spec.sample_bank_version.clone(),
                            plan_key: plan.key.clone(),
                            plan_version: plan.version.clone(),
                            round: plan.round,
                            source: target.source,
                            width,
                            height,
                            review: ArtifactReviewRequirement::default(),
                        };
                        let stored = tokio::time::timeout_at(
                            budget.deadline.into(),
                            store.persist(ArtifactSubmission {
                                evidence: artifact.clone(),
                                bytes,
                            }),
                        )
                        .await;
                        sample.outcome = Outcome::InsufficientEvidence;
                        match stored {
                            Ok(Ok(())) => {
                                sample.reason = Reason::ManualReviewRequired;
                                sample.artifact = Some(artifact);
                            }
                            Ok(Err(_)) => {
                                sample.reason = Reason::ArtifactStoreUnavailable;
                                budget.stopped = Some(Reason::ArtifactStoreUnavailable);
                            }
                            Err(_) => {
                                sample.reason = Reason::Timeout;
                                budget.stopped = Some(Reason::Timeout);
                            }
                        }
                        if reply.incomplete {
                            sample.outcome = Outcome::Failed;
                            sample.reason = Reason::IncompleteResponse;
                        }
                    }
                    if let Some(expected) = answer {
                        // 只接受唯一、规范十进制整数，长文、前后解释、多答案全部失败。
                        let correct = reply.text.trim() == expected.to_string();
                        sample.score = Some(if correct { 100 } else { 0 });
                        if !correct {
                            sample.outcome = Outcome::Failed;
                            sample.reason = Reason::CandyIncorrect;
                        }
                    }
                }
                Err(failure) => {
                    sample.outcome = Outcome::Failed;
                    sample.reason = failure.reason;
                    sample.http_status = failure.status;
                    // 未知计费结果和失败均不在本轮重发；后续轮由持久排程器裁决。
                    budget.stopped = Some(failure.reason);
                    budget.rate_limited |= failure.reason == Reason::RateLimited;
                }
            }
            drop(permit);
        }
        sample.ended_at_ms = now_ms();
        // 失败和未知保留时间戳，不伪造为零延迟样本。
        if sample.outcome != Outcome::Passed {
            sample.latency_ms = None;
            if sample.reason != Reason::ManualReviewRequired {
                sample.output_performance = None;
            }
        }
        sample
    }
}

struct Budget {
    used: u32,
    rate_limited: bool,
    stopped: Option<Reason>,
    deadline: Instant,
    limits: RoundLimits,
}

impl Budget {
    fn limit_reason(&self) -> Reason {
        if self.rate_limited {
            Reason::BudgetAfterRateLimit
        } else {
            Reason::BudgetLimit
        }
    }
}

fn valid_plan(plan: &QualityPlan, limits: RoundLimits) -> bool {
    let text_valid = |s: &str| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control);
    text_valid(&plan.key)
        && text_valid(&plan.version)
        && plan.round > 0
        && plan.round <= 20
        && !plan.checks.is_empty()
        && plan.checks.len() <= 7
        && plan.minimum_observation_ms <= limits.maximum_duration.as_millis() as u64
        && plan.checks.iter().enumerate().all(|(index, spec)| {
            text_valid(&spec.version)
                && text_valid(&spec.sample_bank_version)
                && (1..=32).contains(&spec.samples)
                && (1..=32).contains(&spec.minimum_samples)
                && !plan.checks[..index]
                    .iter()
                    .any(|other| other.kind == spec.kind)
                && (spec.kind != CheckKind::Candy
                    || !spec.configured
                    || spec.sample_bank_version == CANDY_BANK_VERSION)
                && (!is_artifact(spec.kind)
                    || !spec.configured
                    || spec.sample_bank_version
                        == match spec.kind {
                            CheckKind::HtmlDrawing => HTML_DRAWING_BANK_VERSION,
                            _ => IMAGE_GENERATION_BANK_VERSION,
                        })
        })
        && plan
            .cache_policy
            .as_ref()
            .is_none_or(|policy| policy.minimum_hits > 0 && policy.maximum_latency_ms > 0)
}

fn capability_absent(kind: CheckKind, target: &AuthorizedTarget) -> bool {
    match kind {
        CheckKind::HtmlDrawing => !target.html_capable || !target.text_capable,
        CheckKind::ImageGeneration => !target.image_capable,
        _ => !target.text_capable,
    }
}

fn prompt(kind: CheckKind, index: u32) -> (String, Option<u32>) {
    match kind {
        CheckKind::Candy => {
            let initial = 23 + index * 7;
            let given = 5 + index;
            let received = 9 + index * 2;
            (
                format!(
                    "有{initial}颗糖果，送出{given}颗，又收到{received}颗。现在有几颗？只输出一个十进制整数，不要解释。"
                ),
                Some(initial - given + received),
            )
        }
        CheckKind::CacheStability => ("缓存采样固定提示 v1：请只输出 OK。".into(), None),
        CheckKind::HtmlDrawing => (HTML_PROMPT.into(), None),
        CheckKind::ImageGeneration => (SCENE_PROMPT.into(), None),
        _ => ("可用性检查 v1：请只输出 OK。".into(), None),
    }
}

fn summarize(evidence: &mut CheckEvidence, spec: &CheckSpec, plan: &QualityPlan) {
    let samples = &evidence.samples;
    evidence.statistics = SampleStatistics {
        fingerprint: None,
        attempted: samples.iter().filter(|s| s.request_attempted).count() as u32,
        successful: samples
            .iter()
            .filter(|s| s.outcome == Outcome::Passed)
            .count() as u32,
        cache_fields_present: samples.iter().filter(|s| s.cached_tokens.is_some()).count() as u32,
        cache_hits: samples
            .iter()
            .filter(|s| s.cached_tokens.is_some_and(|n| n > 0))
            .count() as u32,
        minimum_latency_ms: samples
            .iter()
            .filter(|s| s.outcome == Outcome::Passed)
            .filter_map(|s| s.latency_ms)
            .min(),
        maximum_latency_ms: samples
            .iter()
            .filter(|s| s.outcome == Outcome::Passed)
            .filter_map(|s| s.latency_ms)
            .max(),
        observation_ms: samples
            .last()
            .zip(samples.first())
            .map_or(0, |(last, first)| {
                last.ended_at_ms.saturating_sub(first.started_at_ms)
            }),
    };
    if let Some(failed) = samples
        .iter()
        .find(|s| matches!(s.outcome, Outcome::Failed | Outcome::BudgetExhausted))
    {
        evidence.outcome = failed.outcome;
        evidence.reason = failed.reason;
    } else if is_artifact(spec.kind) {
        evidence.outcome = Outcome::InsufficientEvidence;
        evidence.reason = samples
            .iter()
            .find(|sample| sample.artifact.is_none())
            .map_or(Reason::ManualReviewRequired, |sample| sample.reason);
    } else if evidence.statistics.successful < spec.minimum_samples {
        evidence.reason = Reason::SamplesInsufficient;
    } else if spec.kind == CheckKind::CacheStability
        && evidence.statistics.cache_fields_present < spec.minimum_samples
    {
        evidence.reason = Reason::CacheFieldsUnknown;
    } else if spec.kind == CheckKind::CacheStability && evidence.statistics.successful < 3 {
        evidence.reason = Reason::SamplesInsufficient;
    } else if evidence.statistics.observation_ms < plan.minimum_observation_ms {
        evidence.reason = Reason::ObservationTooShort;
    } else if spec.kind == CheckKind::CacheStability
        && plan.cache_policy.as_ref().is_some_and(|policy| {
            evidence.statistics.cache_hits < policy.minimum_hits
                || evidence
                    .statistics
                    .maximum_latency_ms
                    .is_none_or(|latency| latency > policy.maximum_latency_ms)
        })
    {
        evidence.outcome = Outcome::Failed;
        evidence.reason = Reason::CachePolicyFailed;
    } else {
        evidence.outcome = Outcome::Passed;
        evidence.reason = Reason::Measured;
    }
}

fn round_outcome(checks: &[CheckEvidence]) -> Outcome {
    if checks.iter().any(|c| c.outcome == Outcome::Failed) {
        return Outcome::Failed;
    }
    let required: Vec<_> = checks.iter().filter(|c| c.required).collect();
    for outcome in [
        Outcome::BudgetExhausted,
        Outcome::NotConfigured,
        Outcome::InsufficientEvidence,
    ] {
        if required.iter().any(|c| c.outcome == outcome) {
            return outcome;
        }
    }
    if required.is_empty() || required.iter().all(|c| c.outcome == Outcome::NotApplicable) {
        Outcome::NotApplicable
    } else {
        Outcome::Passed
    }
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
