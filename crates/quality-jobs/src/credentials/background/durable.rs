//! 持久授权是安装动作；普通 Worker 和 HTTP DTO 没有自动激活路径。
use super::*;
use sha2::{Digest, Sha256};
use sqlx::PgPool;

/// 仅为安装侧撤销定位；不是授权凭证，不提供按 ID 恢复执行句柄的入口。
#[derive(Clone, Copy)]
pub struct AuthorityId(i64);
impl AuthorityId {
    pub fn value(self) -> i64 {
        self.0
    }
    pub fn for_revocation(value: i64) -> Result<Self, Error> {
        if value <= 0 {
            return Err(Error::Invalid);
        }
        Ok(Self(value))
    }
}

/// 必须由受信安装组合显式创建，不能接入浏览器授权或任务 DTO。
/// 持有数据库连接的安装方是信任边界，不接受 HTTP actor、URL 或会话。
/// 不自动加载历史授权：进程重启后的 Worker 仍然未配置。
pub struct TrustedInstallation {
    pool: PgPool,
}
impl TrustedInstallation {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// 每个精确任务/轮次/租约只发放一次，撤销/过期/重授都不能覆盖墓碑。
    /// endpoint 必须取自安装方登记；claim 必须已由排程器领取。
    pub async fn issue(
        &self,
        claim: &Claim,
        reference: Reference,
        endpoint: RegisteredEndpoint,
        expires: DateTime<Utc>,
        allow_periodic: bool,
    ) -> Result<(QualityJobs, AuthorityId), Error> {
        if !source_allowed(endpoint.source)
            || !endpoint.matches(&claim.snapshot)
            || !reference_matches(reference, &claim.snapshot)
            || (claim.periodic && !allow_periodic)
            || expires > claim.snapshot.expires_at
        {
            return Err(Error::Forbidden);
        }
        let mut tx = transaction(&self.pool).await?;
        let bounded: bool = sqlx::query_scalar(
            "SELECT $1>clock_timestamp() AND $1<=clock_timestamp()+interval '1 hour'",
        )
        .bind(expires)
        .fetch_one(&mut *tx)
        .await?;
        if !bounded || !model_test_authority(&mut tx, claim, reference).await? {
            return Err(Error::Forbidden);
        }
        let stamp = stamp(&mut tx, claim, reference.scope).await?;
        let mut delegation = Delegation {
            endpoint,
            reference,
            claim: claim.clone(),
            stamp,
            expires,
            allow_periodic,
            #[cfg(feature = "postgres-integration")]
            active: Arc::new(RwLock::new(true)),
            durable_id: None,
        };
        let artifact_policy = delegation
            .endpoint
            .artifacts
            .as_ref()
            .map(|registered| registered.policy.clone());
        // 先占用授权行，再锁计划/任务/预算；重复发放绝不更新旧行。
        let id: Option<i64> = sqlx::query_scalar(
            "INSERT INTO quality_model_test_authorities
             (job_id,round,fence,actor_id,instance_id,target_id,credential_id,credential_version,
              management_version,instance_version,target_version,plan_key,plan_version,line_id,
              registration_version,claim_digest,endpoint_digest,expires_at,allow_periodic)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19)
             ON CONFLICT (job_id,round,fence) DO NOTHING RETURNING id",
        )
        .bind(&claim.id)
        .bind(claim.round as i32)
        .bind(claim.fence)
        .bind(claim.actor)
        .bind(reference.scope.instance_id)
        .bind(reference.scope.upstream_target_id)
        .bind(reference.id)
        .bind(reference.version)
        .bind(stamp.0)
        .bind(stamp.1)
        .bind(stamp.2)
        .bind(&claim.key)
        .bind(claim.version)
        .bind(&claim.snapshot.binding.line_id)
        .bind(claim.snapshot.registration_version)
        .bind(delegation.claim_digest()?)
        .bind(delegation.endpoint_digest())
        .bind(expires)
        .bind(allow_periodic)
        .fetch_optional(&mut *tx)
        .await?;
        let id = id.ok_or(Error::Forbidden)?;
        delegation.durable_id = Some(id);
        let mut jobs = QualityJobs::worker(self.pool.clone());
        jobs.artifact_policy = artifact_policy;
        jobs.delegation = Some(Arc::new(delegation));
        if !jobs.gate_on(&mut tx, claim, None).await? {
            return Err(Error::Forbidden);
        }
        tx.commit().await?;
        Ok((jobs, AuthorityId(id)))
    }

    /// 可由另一进程/连接池调用。只锁这一授权行，不倒序获取用户/计划锁。
    /// 返回时所有先持 FOR SHARE 的短事务已提交或回滚，之后的新访问必拒绝。
    /// 释放与撤销同义，不删除墓碑；已提交意图仍保守计费。
    pub async fn revoke(&self, id: AuthorityId) -> Result<(), Error> {
        let mut tx = transaction(&self.pool).await?;
        let changed = sqlx::query(
            "UPDATE quality_model_test_authorities SET revoked_at=coalesce(revoked_at,clock_timestamp()) WHERE id=$1"
        ).bind(id.0).execute(&mut *tx).await?;
        if changed.rows_affected() != 1 {
            return Err(Error::Forbidden);
        }
        tx.commit().await?;
        Ok(())
    }
}
impl Delegation {
    pub(super) fn endpoint_digest(&self) -> Vec<u8> {
        let mut hash = Sha256::new();
        hash.update(b"quality-model-test-endpoint-v2\0");
        hash.update(self.endpoint.base.as_bytes());
        if let Some(artifacts) = &self.endpoint.artifacts {
            hash.update(b"registered-artifacts\0");
            hash.update(match artifacts.adapters.html {
                None => b"html:none\0".as_slice(),
                Some(HtmlAdapter::ChatCompletionsV1) => b"html:chat-completions-v1\0".as_slice(),
            });
            hash.update(match artifacts.adapters.image {
                None => b"image:none\0".as_slice(),
                Some(ImageAdapter::ImagesGenerateBase64PngV1) => {
                    b"image:generate-base64-png-v1\0".as_slice()
                }
                Some(ImageAdapter::ImagesGenerateBase64PngStreamV1) => {
                    b"image:generate-base64-png-stream-v1\0".as_slice()
                }
            });
            for value in artifacts.policy.fingerprint() {
                hash.update(value.to_be_bytes());
            }
        } else {
            hash.update(b"no-artifact-registration\0");
        }
        if let Some((request_usage, logprobs)) = self.endpoint.chat_streaming {
            hash.update(b"chat-completions-stream-v1\0");
            hash.update([u8::from(request_usage), u8::from(logprobs)]);
        }
        // 保持无指纹登记时旧摘要逐字节不变；有指纹时追加独立域和定长承诺。
        if let Some(fingerprint) = &self.endpoint.fingerprint {
            append_fingerprint_commitment(&mut hash, Some(fingerprint.authority_digest()));
        }
        hash.finalize().to_vec()
    }
    fn claim_digest(&self) -> Result<Vec<u8>, Error> {
        // 完整结构的定序编码涵盖所有线路/模型、快照和预算版本，不能用显示名代替。
        let encoded = serde_json::to_vec(&(
            "quality-model-test-claim-v1",
            self.claim.actor,
            &self.claim.id,
            &self.claim.key,
            self.claim.version,
            self.claim.round,
            self.claim.fence,
            self.claim.periodic,
            &self.claim.spec,
            &self.claim.snapshot,
            self.reference.id,
            self.reference.version,
            self.stamp,
            self.expires,
            self.allow_periodic,
        ))
        .map_err(|_| Error::Invalid)?;
        Ok(Sha256::digest(encoded).to_vec())
    }
    pub(super) async fn durable_current(
        &self,
        conn: &mut PgConnection,
        id: i64,
    ) -> Result<bool, Error> {
        // 调用方先持 actor/instance/target/grant/credential 共享锁。
        // 此行共享锁一直持有到解密事务或样本意图与预算事务提交。
        let found: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM quality_model_test_authorities
             WHERE id=$1 AND job_id=$2 AND round=$3 AND fence=$4
             AND claim_digest=$5 AND endpoint_digest=$6
             AND expires_at=$7 AND allow_periodic=$8 AND revoked_at IS NULL
             AND expires_at>clock_timestamp() FOR SHARE",
        )
        .bind(id)
        .bind(&self.claim.id)
        .bind(self.claim.round as i32)
        .bind(self.claim.fence)
        .bind(self.claim_digest()?)
        .bind(self.endpoint_digest())
        .bind(self.expires)
        .bind(self.allow_periodic)
        .fetch_optional(conn)
        .await?;
        Ok(found.is_some())
    }
}

pub(super) fn append_fingerprint_commitment(hash: &mut Sha256, commitment: Option<[u8; 32]>) {
    if let Some(commitment) = commitment {
        hash.update(b"fingerprint-registration-v1\0");
        hash.update(commitment);
    }
}

#[cfg(all(test, feature = "postgres-integration"))]
mod tests {
    use super::*;
    #[test]
    fn streaming_and_both_chat_options_are_bound_to_endpoint_authority() {
        let mut delegation = super::super::tests::delegation();
        let legacy = delegation.endpoint_digest();
        let mut digests = vec![legacy.clone()];
        for usage in [false, true] {
            for logprobs in [false, true] {
                delegation.endpoint.chat_streaming = Some((usage, logprobs));
                let digest = delegation.endpoint_digest();
                assert!(!digests.contains(&digest));
                digests.push(digest);
            }
        }
        delegation.endpoint.chat_streaming = None;
        assert_eq!(delegation.endpoint_digest(), legacy);
    }
    #[test]
    fn durable_fingerprints_bind_endpoint_and_complete_claim_without_raw_data() {
        let mut d = super::super::tests::delegation();
        let original = d.claim_digest().unwrap();
        let endpoint = d.endpoint_digest();
        assert_eq!(original.len(), 32);
        assert_eq!(endpoint.len(), 32);
        assert_ne!(original, endpoint);
        d.endpoint.base = "http://127.0.0.1:2/v1".into();
        assert_ne!(endpoint, d.endpoint_digest());
        assert_eq!(original, d.claim_digest().unwrap());
        for field in 0..11 {
            let mut d = super::super::tests::delegation();
            // 比较同一对象修改前后，避免把时钟变化误当成版本隔离证据。
            let before = d.claim_digest().unwrap();
            match field {
                0 => d.stamp.0 += 1,
                1 => d.stamp.1 += 1,
                2 => d.stamp.2 += 1,
                3 => d.claim.snapshot.binding.mapping_version.push('x'),
                4 => d.claim.snapshot.registration_version += 1,
                5 => d.reference.version += 1,
                6 => d.allow_periodic = !d.allow_periodic,
                7 => d.expires += chrono::Duration::seconds(1),
                8 => d.claim.fence += 1,
                9 => d.claim.version += 1,
                _ => d.claim.spec.round_requests += 1,
            }
            assert_ne!(before, d.claim_digest().unwrap(), "{field}");
        }
        assert!(AuthorityId::for_revocation(0).is_err());
        assert!(AuthorityId::for_revocation(-1).is_err());
        assert_eq!(AuthorityId::for_revocation(1).unwrap().value(), 1);
    }
    #[test]
    fn artifact_adapter_and_every_storage_policy_bound_are_in_endpoint_digest() {
        let digest = |adapters, values: [i64; 4]| {
            let mut changed = super::super::tests::delegation();
            changed.endpoint.artifacts = Some(RegisteredArtifacts {
                adapters,
                policy: crate::artifacts::ArtifactPolicy::bounded(
                    values[0], values[1], values[2], values[3],
                )
                .unwrap(),
            });
            changed.endpoint_digest()
        };
        let none = super::super::tests::delegation().endpoint_digest();
        let html = api_manger_quality::ArtifactAdapters {
            html: Some(api_manger_quality::HtmlAdapter::ChatCompletionsV1),
            image: None,
        };
        let image = api_manger_quality::ArtifactAdapters {
            html: None,
            image: Some(api_manger_quality::ImageAdapter::ImagesGenerateBase64PngV1),
        };
        let both = api_manger_quality::ArtifactAdapters {
            html: html.html,
            image: image.image,
        };
        let base = [65536, 65536, 65536, 60];
        let html_digest = digest(html, base);
        assert_ne!(none, html_digest);
        assert_ne!(html_digest, digest(image, base));
        assert_ne!(html_digest, digest(both, base));
        for (baseline, changed) in [
            ([65536, 131072, 131072, 60], [131072, 131072, 131072, 60]),
            ([65536, 65536, 131072, 60], [65536, 131072, 131072, 60]),
            ([65536, 65536, 65536, 60], [65536, 65536, 131072, 60]),
            ([65536, 65536, 65536, 60], [65536, 65536, 65536, 61]),
        ] {
            assert_ne!(digest(html, baseline), digest(html, changed));
        }
    }

    #[tokio::test]
    async fn memory_fixture_path_cannot_issue_trial_authority_even_without_database() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
            .unwrap();
        pool.close().await;
        let jobs = QualityJobs::worker(pool);
        let d = super::super::tests::delegation();
        let mut c = d.claim;
        c.snapshot.source = Source::AuthorizedTrial;
        let endpoint = RegisteredEndpoint::trusted(
            d.reference.scope,
            c.snapshot.binding.clone(),
            c.snapshot.registration_version,
            Source::AuthorizedTrial,
            "https://fixture.invalid/v1".into(),
        )
        .unwrap();
        assert!(matches!(
            jobs.delegate_background_trial(&c, d.reference, endpoint, d.expires, false)
                .await,
            Err(Error::Forbidden)
        ));
    }
}
