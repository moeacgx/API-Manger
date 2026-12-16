//! 受限作品存储：写入与发送意图共享栅栏，HTML 永不解析或渲染。
use crate::{
    Error, QualityJobs,
    domain::*,
    postgres::*,
    worker::{Claim, credential_authority, worker_authority},
};
use api_manger_access::Permission;
use api_manger_quality::{ArtifactStoreError, ArtifactSubmission, RestrictedArtifactStore};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, Row};
use zeroize::Zeroizing;

/// 仅服务端装配，浏览器计划与默认环境配置不能开启作品存储。
#[derive(Clone)]
pub struct ArtifactPolicy {
    maximum_bytes: i64,
    job_bytes: i64,
    instance_bytes: i64,
    retention_seconds: i64,
}
impl ArtifactPolicy {
    pub fn bounded(
        maximum_bytes: i64,
        job_bytes: i64,
        instance_bytes: i64,
        retention_seconds: i64,
    ) -> Result<Self, Error> {
        if !(128..=4 * 1024 * 1024).contains(&maximum_bytes)
            || !(maximum_bytes..=64 * 1024 * 1024).contains(&job_bytes)
            || !(job_bytes..=1024 * 1024 * 1024).contains(&instance_bytes)
            || !(1..=604800).contains(&retention_seconds)
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            maximum_bytes,
            job_bytes,
            instance_bytes,
            retention_seconds,
        })
    }

    /// 仅供受信委托摘要使用；数值策略不进入公开回执。
    #[cfg(feature = "trusted-model-test")]
    pub(crate) fn fingerprint(&self) -> [i64; 4] {
        [
            self.maximum_bytes,
            self.job_bytes,
            self.instance_bytes,
            self.retention_seconds,
        ]
    }
}
/// 内容不实现 Debug 或 Serialize，仅允许以不透明附件发送。
pub struct ArtifactDownload {
    pub content: Zeroizing<Vec<u8>>,
    pub png: bool,
}
pub struct ClaimStore<'a> {
    pub(crate) jobs: &'a QualityJobs,
    pub(crate) claim: &'a Claim,
}
impl RestrictedArtifactStore for ClaimStore<'_> {
    fn enabled(&self) -> bool {
        self.jobs.artifact_policy.is_some() && self.claim.snapshot.instance_id.is_some()
    }
    async fn persist(&self, artifact: ArtifactSubmission) -> Result<(), ArtifactStoreError> {
        self.save(artifact)
            .await
            .map_err(|_| ArtifactStoreError::Unavailable)
    }
}
pub(crate) fn artifact_sample(sample: &str) -> Option<&'static str> {
    if sample
        .strip_prefix("HtmlDrawing-")
        .is_some_and(valid_sample)
    {
        Some("text/html")
    } else if sample
        .strip_prefix("ImageGeneration-")
        .is_some_and(valid_sample)
    {
        Some("image/png")
    } else {
        None
    }
}
fn valid_sample(value: &str) -> bool {
    value
        .parse::<u32>()
        .is_ok_and(|n| (1..=32).contains(&n) && n.to_string() == value)
}

/// 调用方先锁用户、实例、授权、计划和任务，最后锁实例预算。
pub(crate) async fn reserve(
    conn: &mut PgConnection,
    policy: Option<&ArtifactPolicy>,
    claim: &Claim,
    sample: &str,
) -> Result<bool, Error> {
    let (Some(policy), Some(instance)) = (policy, claim.snapshot.instance_id) else {
        return Ok(false);
    };
    let media = artifact_sample(sample).ok_or(Error::Invalid)?;
    let bytes = policy
        .maximum_bytes
        .min(if media == "text/html" { 65536 } else { 4194304 });
    sqlx::query(
        "INSERT INTO quality_artifact_instances(instance_id) VALUES($1) ON CONFLICT DO NOTHING",
    )
    .bind(instance)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "SELECT instance_id FROM quality_artifact_instances WHERE instance_id=$1 FOR UPDATE",
    )
    .bind(instance)
    .fetch_one(&mut *conn)
    .await?;
    let row=sqlx::query("SELECT COALESCE(sum(reserved_bytes),0)::bigint bytes,count(*) count FROM quality_artifacts WHERE job_id=$1").bind(&claim.id).fetch_one(&mut *conn).await?;
    if row.try_get::<i64, _>("count")? >= 128
        || row.try_get::<i64, _>("bytes")? + bytes > policy.job_bytes
    {
        return Ok(false);
    }
    let row=sqlx::query("SELECT COALESCE(sum(reserved_bytes),0)::bigint bytes,count(*) count FROM quality_artifacts WHERE instance_id=$1 AND expires_at>clock_timestamp()").bind(instance).fetch_one(&mut *conn).await?;
    if row.try_get::<i64, _>("count")? >= 4096
        || row.try_get::<i64, _>("bytes")? + bytes > policy.instance_bytes
    {
        return Ok(false);
    }
    let r=sqlx::query("INSERT INTO quality_artifacts(job_id,round,sample_key,instance_id,plan_key,plan_version,line_id,binding,fence,reserved_bytes,state,expires_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,'reserved',clock_timestamp()+make_interval(secs=>$11::bigint::double precision)) ON CONFLICT DO NOTHING")
        .bind(&claim.id).bind(claim.round as i32).bind(sample).bind(instance).bind(&claim.key).bind(claim.version).bind(&claim.snapshot.binding.line_id).bind(encode(&claim.snapshot.binding)?).bind(claim.fence).bind(bytes).bind(policy.retention_seconds).execute(conn).await?;
    Ok(r.rows_affected() == 1)
}
impl ClaimStore<'_> {
    async fn save(&self, artifact: ArtifactSubmission) -> Result<(), Error> {
        let policy = self.jobs.artifact_policy.as_ref().ok_or(Error::Forbidden)?;
        let e = artifact.evidence();
        let claim = self.claim;
        let instance = claim.snapshot.instance_id.ok_or(Error::Forbidden)?;
        if e.binding != claim.snapshot.binding
            || e.plan_key != claim.key
            || e.plan_version != claim.version.to_string()
            || e.round != claim.round
            || artifact_sample(&e.sample_id) != Some(e.media_type.as_str())
            || artifact.content().is_empty()
            || artifact.content().len() as i64 > policy.maximum_bytes
            || e.sha256 != format!("{:x}", Sha256::digest(artifact.content()))
            || encode(&e.source)? != encode(&claim.snapshot.source)?
        {
            return Err(Error::Invalid);
        }
        let mut tx = transaction(&self.jobs.pool).await?;
        if !worker_authority(&mut tx, claim.actor, Some(instance)).await?
            || !credential_authority(&mut tx, claim.actor, &claim.snapshot).await?
        {
            return Err(Error::Forbidden);
        }
        #[cfg(feature = "trusted-model-test")]
        if let Some(delegation) = &self.jobs.delegation {
            // 锁顺序遵循 worker/credential 后、计划及任务/预算前；共享锁一直持有到提交。
            if !delegation.artifact_allows(&e.media_type)
                || !delegation.artifact_current(&mut tx, claim).await?
                || !delegation.artifact_policy_matches(policy)
            {
                return Err(Error::Forbidden);
            }
        }
        let (version, spec) = lock_plan(&mut tx, &claim.key).await?;
        let job = sqlx::query(
            "SELECT j.*,o.actor_id,o.periodic,lease_until>clock_timestamp() live FROM quality_jobs j JOIN quality_operations o ON o.id=j.operation_id WHERE j.id=$1 FOR UPDATE OF j",
        )
        .bind(&claim.id)
        .fetch_one(&mut *tx)
        .await?;
        let expected = spec.executor_plan(
            &claim.key,
            version,
            &claim.snapshot.binding.line_id,
            claim.round,
        )?;
        let valid_check = expected.checks.iter().any(|check| {
            check.kind == e.check
                && check.version == e.check_version
                && check.sample_bank_version == e.sample_bank_version
                && (1..=check.samples)
                    .any(|index| e.sample_id == format!("{:?}-{index}", check.kind))
        });
        if !valid_check
            || e.rule_version != api_manger_quality::ARTIFACT_RULE_VERSION
            || job.try_get::<i64, _>("actor_id")? != claim.actor
            || job.try_get::<bool, _>("periodic")? != claim.periodic
            || version != claim.version
            || !spec.enabled
            || job.try_get::<i64, _>("fence")? != claim.fence
            || job.try_get::<&str, _>("status")? != "running"
            || job.try_get::<Option<bool>, _>("live")? != Some(true)
            || job.try_get::<i32, _>("round")? != claim.round as i32
            || job.try_get::<&str, _>("plan_key")? != claim.key
            || job.try_get::<i64, _>("plan_version")? != claim.version
            || job.try_get::<Value, _>("snapshot")? != encode(&claim.snapshot)?
            || !snapshot_in_scope(
                &mut tx,
                &claim.key,
                claim.version,
                &claim.snapshot.binding.line_id,
                &claim.snapshot,
            )
            .await?
            || unresolved_on(
                &mut tx,
                &claim.key,
                &claim.snapshot.binding.line_id,
                &claim.id,
            )
            .await?
            || current_target(&mut tx, &claim.snapshot, claim.periodic)
                .await?
                .is_some()
        {
            return Err(Error::Forbidden);
        }
        let row=sqlx::query("SELECT a.*,a.expires_at>clock_timestamp() live FROM quality_artifacts a JOIN quality_requests r USING(job_id,round) WHERE a.job_id=$1 AND a.round=$2 AND a.sample_key=$3 AND r.sample_key=a.sample_key AND r.fence=a.fence FOR UPDATE OF a")
            .bind(&claim.id).bind(claim.round as i32).bind(&e.sample_id).fetch_optional(&mut *tx).await?.ok_or(Error::Forbidden)?;
        if !row.try_get::<bool, _>("live")?
            || row.try_get::<i64, _>("fence")? != claim.fence
            || row.try_get::<i64, _>("instance_id")? != instance
            || row.try_get::<Value, _>("binding")? != encode(&e.binding)?
            || artifact.content().len() as i64 > row.try_get::<i64, _>("reserved_bytes")?
        {
            return Err(Error::Forbidden);
        }
        #[cfg(feature = "trusted-model-test")]
        if let Some(delegation) = &self.jobs.delegation {
            // 等待计划/任务/存储槽锁可能跨越许可期限；写元数据前重新按数据库时钟核验。
            if !delegation.artifact_current(&mut tx, claim).await? {
                return Err(Error::Forbidden);
            }
        }
        let metadata = encode(e)?;
        if row.try_get::<&str, _>("state")? == "stored" {
            if row.try_get::<Option<String>, _>("reference")?.as_deref()
                != Some(&e.restricted_reference)
                || row.try_get::<Option<String>, _>("sha256")?.as_deref() != Some(&e.sha256)
                || row.try_get::<Option<Value>, _>("metadata")?.as_ref() != Some(&metadata)
            {
                return Err(Error::Conflict);
            }
        } else {
            #[cfg(feature = "trusted-model-test")]
            let authority_expires = self
                .jobs
                .delegation
                .as_ref()
                .map(|delegation| delegation.expires_at());
            #[cfg(not(feature = "trusted-model-test"))]
            let authority_expires: Option<DateTime<Utc>> = None;
            let updated=sqlx::query("UPDATE quality_artifacts SET state='stored',reference=$4,sha256=$5,media_type=$6,content=$7,metadata=$8 WHERE job_id=$1 AND round=$2 AND sample_key=$3 AND state='reserved' AND expires_at>clock_timestamp() AND ($9::timestamptz IS NULL OR clock_timestamp()<$9)")
                .bind(&claim.id).bind(claim.round as i32).bind(&e.sample_id).bind(&e.restricted_reference).bind(&e.sha256).bind(&e.media_type).bind(artifact.content()).bind(metadata).bind(authority_expires).execute(&mut *tx).await?;
            if updated.rows_affected() != 1 {
                return Err(Error::Conflict);
            }
        }
        #[cfg(feature = "trusted-model-test")]
        if let Some(delegation) = &self.jobs.delegation
            && !delegation.artifact_current(&mut tx, claim).await?
        {
            return Err(Error::Forbidden);
        }
        tx.commit().await?;
        Ok(())
    }
}
impl QualityJobs {
    /// 受信服务端端口；每次写入仍重验任务租约及当前授权，不向浏览器暴露。
    pub fn artifact_store<'a>(&'a self, claim: &'a Claim) -> ClaimStore<'a> {
        ClaimStore { jobs: self, claim }
    }
    pub fn with_artifact_storage(mut self, policy: ArtifactPolicy) -> Self {
        #[cfg(feature = "trusted-model-test")]
        if self.delegation.is_some() {
            // 已发放委托的能力和策略固定在 endpoint_digest 内，不可借通用装配器升级/替换。
            return self;
        }
        self.artifact_policy = Some(policy);
        self
    }
    /// 每批最多擦除 64 份过期正文，保留安全短状态与摘要。
    pub async fn purge_expired_artifacts(&self) -> Result<(), Error> {
        sqlx::query("WITH expired AS (SELECT job_id,round,sample_key FROM quality_artifacts WHERE expires_at<=clock_timestamp() AND state<>'expired' ORDER BY expires_at LIMIT 64 FOR UPDATE SKIP LOCKED) UPDATE quality_artifacts a SET content=NULL,state='expired' FROM expired e WHERE (a.job_id,a.round,a.sample_key)=(e.job_id,e.round,e.sample_key)").execute(&self.pool).await?;
        Ok(())
    }
    async fn artifact_read_scope(
        &self,
        conn: &mut PgConnection,
        job: &str,
    ) -> Result<TargetSnapshot, Error> {
        self.actor(conn, false).await?;
        let row = sqlx::query(
            "SELECT j.plan_key,j.plan_version,j.line_id,j.snapshot,j.status,o.actor_id FROM quality_jobs j JOIN quality_operations o ON o.id=j.operation_id WHERE j.id=$1",
        )
        .bind(job)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or(Error::NotFound)?;
        let snapshot: TargetSnapshot = decode(row.try_get("snapshot")?)?;
        let instance = snapshot.instance_id.ok_or(Error::Forbidden)?;
        self.identity
            .as_ref()
            .ok_or(Error::Unauthenticated)?
            .instance(conn, instance, Permission::Read)
            .await?;
        let key: &str = row.try_get("plan_key")?;
        let version: i64 = row.try_get("plan_version")?;
        let actor: i64 = row.try_get("actor_id")?;
        if !worker_authority(conn, actor, Some(instance)).await?
            || !credential_authority(conn, actor, &snapshot).await?
        {
            return Err(Error::Forbidden);
        }
        let (current, spec) = lock_plan(conn, key).await?;
        // 计划锁取得后重新读取任务状态，避免取消与下载并发时读取旧状态。
        let status: String =
            sqlx::query_scalar("SELECT status FROM quality_jobs WHERE id=$1 FOR SHARE")
                .bind(job)
                .fetch_one(&mut *conn)
                .await?;
        if current != version
            || !spec.enabled
            || !matches!(
                status.as_str(),
                "running" | "completed" | "queued" | "budget_exhausted" | "unknown"
            )
            || !snapshot_in_scope(conn, key, version, row.try_get("line_id")?, &snapshot).await?
            || current_target(conn, &snapshot, false).await?.is_some()
        {
            return Err(Error::Forbidden);
        }
        Ok(snapshot)
    }
    /// 近提交复查正式会话期限；读取权限不刷新活动，初始锁仍保留撤权串行化。
    async fn revalidate_artifact_read_session(&self, conn: &mut PgConnection) -> Result<(), Error> {
        let actor = self
            .identity
            .as_ref()
            .ok_or(Error::Unauthenticated)?
            .lock(conn)
            .await?;
        if !actor.role.allows(Permission::Read) {
            return Err(Error::Forbidden);
        }
        Ok(())
    }
    /// 每次读取重验会话、当前实例与精确登记版本，引用不能代替授权。
    pub async fn artifacts(&self, job: &str) -> Result<Value, Error> {
        let mut tx = transaction(&self.pool).await?;
        let snapshot = self.artifact_read_scope(&mut tx, job).await?;
        let rows=sqlx::query("SELECT round,sample_key,reference,sha256,media_type,metadata,expires_at,state,expires_at>clock_timestamp() live FROM quality_artifacts WHERE job_id=$1 AND instance_id=$2 AND binding=$3 ORDER BY round,sample_key LIMIT 128")
            .bind(job).bind(snapshot.instance_id).bind(encode(&snapshot.binding)?).fetch_all(&mut *tx).await?;
        let mut items = Vec::new();
        for row in rows {
            let live =
                row.try_get::<bool, _>("live")? && row.try_get::<&str, _>("state")? == "stored";
            let mut item = json!({"job_id":job,"round":row.try_get::<i32,_>("round")?,"sample_id":row.try_get::<String,_>("sample_key")?,"state":if live {"manual_review_required"} else if row.try_get::<bool,_>("live")? {"unavailable"} else {"expired"},"expires_at":row.try_get::<DateTime<Utc>,_>("expires_at")?,"qualifies_for_intake":false});
            if live {
                item["reference"] = json!(row.try_get::<String, _>("reference")?);
                item["sha256"] = json!(row.try_get::<String, _>("sha256")?);
                item["media_type"] = json!(row.try_get::<String, _>("media_type")?);
                // 使用固定白名单，不透传任意历史元数据。
                let metadata: Value = row.try_get("metadata")?;
                for key in [
                    "width",
                    "height",
                    "rule_version",
                    "sample_bank_version",
                    "check_version",
                ] {
                    item[key] = metadata[key].clone();
                }
            }
            items.push(item);
        }
        self.revalidate_artifact_read_session(&mut tx).await?;
        tx.commit().await?;
        Ok(json!({"items":items}))
    }
    pub async fn download_artifact(
        &self,
        job: &str,
        reference: &str,
    ) -> Result<ArtifactDownload, Error> {
        if reference.len() != 67
            || !reference.starts_with("qa-")
            || !reference[3..].bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(Error::Invalid);
        }
        let mut tx = transaction(&self.pool).await?;
        let snapshot = self.artifact_read_scope(&mut tx, job).await?;
        let row=sqlx::query("SELECT content,media_type FROM quality_artifacts WHERE job_id=$1 AND reference=$2 AND instance_id=$3 AND binding=$4 AND state='stored' AND expires_at>clock_timestamp()")
            .bind(job).bind(reference).bind(snapshot.instance_id).bind(encode(&snapshot.binding)?).fetch_optional(&mut *tx).await?.ok_or(Error::NotFound)?;
        let result = ArtifactDownload {
            content: Zeroizing::new(row.try_get("content")?),
            png: row.try_get::<&str, _>("media_type")? == "image/png",
        };
        self.revalidate_artifact_read_session(&mut tx).await?;
        tx.commit().await?;
        Ok(result)
    }

    /// Read one exact, unexpired PNG sample using the current job and target
    /// authority. The preview endpoint never accepts artifact URLs or HTML.
    pub async fn drawing_preview(
        &self,
        job: &str,
        round: i32,
        sample_id: &str,
    ) -> Result<ArtifactDownload, Error> {
        if !(1..=20).contains(&round) || sample_id.is_empty() || sample_id.len() > 128 {
            return Err(Error::Invalid);
        }
        let mut tx = transaction(&self.pool).await?;
        let snapshot = self.artifact_read_scope(&mut tx, job).await?;
        let row = sqlx::query("SELECT content FROM quality_artifacts WHERE job_id=$1 AND round=$2 AND sample_key=$3 AND instance_id=$4 AND binding=$5 AND state='stored' AND expires_at>clock_timestamp() AND media_type='image/png'")
            .bind(job).bind(round).bind(sample_id).bind(snapshot.instance_id).bind(encode(&snapshot.binding)?)
            .fetch_optional(&mut *tx).await?.ok_or(Error::NotFound)?;
        let result = ArtifactDownload {
            content: Zeroizing::new(row.try_get("content")?),
            png: true,
        };
        self.revalidate_artifact_read_session(&mut tx).await?;
        tx.commit().await?;
        Ok(result)
    }
}
