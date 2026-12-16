//! 目录状态与发布证明分离。端口只供服务端装配，没有 HTTP 写路由或预装生产来源。
pub mod signed;
use crate::{Catalog, Error};
use api_manger_access::authorization::RequestIdentity;
use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};
use sqlx::{PgConnection, Row};

#[derive(Clone, Debug)]
pub struct SourceScope {
    pub site_id: String,
    pub group_id: String,
    pub namespace: String,
    pub authority_digest: String,
}
#[derive(Clone, Debug)]
pub struct PublicationClaim {
    pub event_id: String,
    pub source_version: i64,
    pub operation_digest: String,
    pub evidence_digest: String,
    pub occurred_at: DateTime<Utc>,
    /// 验真实现须证明从发布者起源开始无缺口，不能由本地创建时间推断。
    pub complete_from_origin: bool,
}
#[derive(Debug)]
pub struct PublicationFact {
    pub site_id: String,
    pub group_id: String,
    pub event_id: String,
    pub group_version: i64,
    pub generation: i64,
    pub before_listed: bool,
    pub after_listed: bool,
    pub predecessor_kind: String,
    pub predecessor: Option<String>,
    pub recorded_at: DateTime<Utc>,
}
/// 信任边界：实现者必须核验确切事件、转换、来源身份及完整历史，不能回显客户端声明。
/// 方法同步且默认拒绝，不在持锁期间调用提供者；无反序列化端口。
pub trait PublicationAuthority: Send + Sync {
    fn authorize_source(&self, _scope: &SourceScope) -> bool {
        false
    }
    /// 将要提交的来源代数；旧受信端口维持原合同，签名实现必须覆盖本回调。
    fn authorize_source_version(&self, scope: &SourceScope, _next_version: i64) -> bool {
        self.authorize_source(scope)
    }
    fn verify(
        &self,
        _scope: &SourceScope,
        _fact: &PublicationFact,
        _claim: &PublicationClaim,
    ) -> bool {
        false
    }
}
pub struct DenyPublicationAuthority;
impl PublicationAuthority for DenyPublicationAuthority {}

fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn key(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
}
fn validate_scope(s: &SourceScope) -> Result<(), Error> {
    if !key(&s.site_id)
        || !key(&s.group_id)
        || !crate::domain::valid_key(&s.namespace)
        || !digest(&s.authority_digest)
    {
        return Err(Error::Invalid);
    }
    Ok(())
}
fn classification(complete: bool, previous_kind: &str, generation: i64) -> &'static str {
    if complete && previous_kind == "tracking_started" && generation == 1 {
        "first_publication"
    } else if previous_kind == "unlisted" && generation > 1 {
        "relist"
    } else {
        "verified_publication"
    }
}
async fn lock_group(conn: &mut PgConnection, scope: &SourceScope) -> Result<(), Error> {
    sqlx::query("SELECT id FROM catalog_sites WHERE id=$1 FOR SHARE")
        .bind(&scope.site_id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or(Error::NotFound)?;
    sqlx::query("SELECT id FROM catalog_groups WHERE id=$1 AND site_id=$2 FOR UPDATE")
        .bind(&scope.group_id)
        .bind(&scope.site_id)
        .fetch_optional(conn)
        .await?
        .ok_or(Error::NotFound)?;
    Ok(())
}
impl Catalog {
    /// 当前管理员 + 独立服务端来源验真；无身份 Catalog::new 不得调用。
    /// expected=0 仅创建；每次变更递增代数，撤权后再授权不会复活旧证明。
    pub async fn publication_source(
        &self,
        scope: &SourceScope,
        expected: i64,
        authorized: bool,
        authority: &dyn PublicationAuthority,
    ) -> Result<i64, Error> {
        let identity = self.identity.as_ref().ok_or(Error::Unauthenticated)?;
        validate_scope(scope)?;
        if expected < 0 {
            return Err(Error::Invalid);
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL lock_timeout='2s'")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL statement_timeout='4s'")
            .execute(&mut *tx)
            .await?;
        let actor = identity.installation(&mut tx, true).await?;
        lock_group(&mut tx, scope).await?;
        let next = expected.checked_add(1).ok_or(Error::Invalid)?;
        if authorized && !authority.authorize_source_version(scope, next) {
            return Err(Error::Forbidden);
        }
        if expected == 0 {
            sqlx::query("INSERT INTO catalog_publication_sources(group_id,site_id,source_namespace,version,authorized,authority_digest) VALUES($1,$2,$3,1,$4,$5)")
                .bind(&scope.group_id).bind(&scope.site_id).bind(&scope.namespace).bind(authorized).bind(&scope.authority_digest).execute(&mut *tx).await?;
        } else {
            let changed=sqlx::query("UPDATE catalog_publication_sources SET version=$4,authorized=$5,updated_at=clock_timestamp() WHERE group_id=$1 AND site_id=$2 AND source_namespace=$3 AND version=$6 AND authority_digest=$7")
                .bind(&scope.group_id).bind(&scope.site_id).bind(&scope.namespace).bind(next).bind(authorized).bind(expected).bind(&scope.authority_digest).execute(&mut *tx).await?;
            if changed.rows_affected() != 1 {
                return Err(Error::Conflict);
            }
        }
        sqlx::query("INSERT INTO catalog_publication_source_history(group_id,site_id,source_namespace,version,authorized,authority_digest,actor_id) VALUES($1,$2,$3,$4,$5,$6,$7)")
            .bind(&scope.group_id).bind(&scope.site_id).bind(&scope.namespace).bind(next).bind(authorized).bind(&scope.authority_digest).bind(actor.id).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(next)
    }
    pub async fn attest_publication(
        &self,
        scope: &SourceScope,
        claim: &PublicationClaim,
        authority: &dyn PublicationAuthority,
    ) -> Result<String, Error> {
        let identity = self.identity.as_ref().ok_or(Error::Unauthenticated)?;
        validate_scope(scope)?;
        if !key(&claim.event_id)
            || !digest(&claim.operation_digest)
            || !digest(&claim.evidence_digest)
            || !claim
                .occurred_at
                .timestamp_subsec_nanos()
                .is_multiple_of(1000)
            || claim.source_version < 1
        {
            return Err(Error::Invalid);
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL lock_timeout='2s'")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL statement_timeout='4s'")
            .execute(&mut *tx)
            .await?;
        let actor = identity.installation(&mut tx, true).await?;
        lock_group(&mut tx, scope).await?;
        let permitted:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM catalog_publication_sources WHERE group_id=$1 AND site_id=$2 AND source_namespace=$3 AND version=$4 AND authorized AND authority_digest=$5)")
            .bind(&scope.group_id).bind(&scope.site_id).bind(&scope.namespace).bind(claim.source_version).bind(&scope.authority_digest).fetch_one(&mut *tx).await?;
        if !permitted {
            return Err(Error::Forbidden);
        }
        // 同一分组栅栏串行来源撤销、验真和重复事件；不读取响应或凭据。
        let e=sqlx::query("SELECT e.*,p.kind previous_kind FROM catalog_publication_events e JOIN catalog_publication_events p ON p.id=e.predecessor WHERE e.id=$1 AND e.site_id=$2 AND e.group_id=$3 AND e.kind='listed' AND NOT EXISTS(SELECT 1 FROM catalog_publication_events reset WHERE reset.group_id=e.group_id AND reset.sequence>e.sequence AND reset.kind='legacy_state')")
            .bind(&claim.event_id).bind(&scope.site_id).bind(&scope.group_id).fetch_optional(&mut *tx).await?.ok_or(Error::Conflict)?;
        let fact = PublicationFact {
            site_id: scope.site_id.clone(),
            group_id: scope.group_id.clone(),
            event_id: claim.event_id.clone(),
            group_version: e.try_get("group_version")?,
            generation: e.try_get("generation")?,
            before_listed: e.try_get("before_listed")?,
            after_listed: e.try_get("after_listed")?,
            predecessor_kind: e.try_get("previous_kind")?,
            predecessor: e.try_get("predecessor")?,
            recorded_at: e.try_get("recorded_at")?,
        };
        let now: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(&mut *tx)
            .await?;
        // 发布者时间来自验真证明，可早于本地记录；不得是未来时间。
        if claim.occurred_at > now || !authority.verify(scope, &fact, claim) {
            return Err(Error::Forbidden);
        }
        let kind = classification(
            claim.complete_from_origin,
            e.get("previous_kind"),
            fact.generation,
        );
        let inserted=sqlx::query("INSERT INTO catalog_publication_proofs(event_id,site_id,group_id,source_namespace,source_version,operation_digest,evidence_digest,occurred_at,complete_from_origin,classification,actor_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11) ON CONFLICT DO NOTHING")
            .bind(&claim.event_id).bind(&scope.site_id).bind(&scope.group_id).bind(&scope.namespace).bind(claim.source_version).bind(&claim.operation_digest).bind(&claim.evidence_digest).bind(claim.occurred_at).bind(claim.complete_from_origin).bind(kind).bind(actor.id).execute(&mut *tx).await?;
        if inserted.rows_affected() == 0 {
            let same:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM catalog_publication_proofs WHERE event_id=$1 AND site_id=$2 AND group_id=$3 AND source_namespace=$4 AND source_version=$5 AND operation_digest=$6 AND evidence_digest=$7 AND occurred_at=$8 AND complete_from_origin=$9 AND classification=$10)")
                .bind(&claim.event_id).bind(&scope.site_id).bind(&scope.group_id).bind(&scope.namespace).bind(claim.source_version).bind(&claim.operation_digest).bind(&claim.evidence_digest).bind(claim.occurred_at).bind(claim.complete_from_origin).bind(kind).fetch_one(&mut *tx).await?;
            if !same {
                return Err(Error::Conflict);
            }
        }
        tx.commit().await?;
        Ok(kind.into())
    }
}

/// 最近 30 天、收藏站点内单一用途/模型；最多 200 个分组、每组最近一份证明、输出 20 条。
/// 只陈述这个有界选择的覆盖，不把无证明目录当作首发或完整发布清单。
pub async fn recent_on(
    conn: &mut PgConnection,
    identity: &RequestIdentity,
    category: &str,
    model: &str,
    as_of: DateTime<Utc>,
) -> Result<Value, Error> {
    if !crate::domain::valid_key(category) || !key(model) {
        return Err(Error::Invalid);
    }
    let actor = identity.installation(conn, false).await?;
    let start = as_of - Duration::days(30);
    let rows=sqlx::query(&format!("WITH viewer AS (SELECT $1::bigint actor_id), {}
        SELECT s.id site_id,g.id group_id,d.collected,s.review_required,s.authorization_state,g.listed group_listed,l.listed line_listed FROM catalog_favorites f JOIN catalog_sites s ON s.id=f.site_id JOIN directory_sites d ON d.id=s.id JOIN catalog_groups g ON g.site_id=s.id JOIN catalog_categories c ON c.key=g.category_key JOIN catalog_lines l ON l.group_id=g.id WHERE f.actor_id=$1 AND c.key=$2 AND c.active AND l.model_key=$3 AND octet_length(g.id)<=256 AND octet_length(s.id)<=256 ORDER BY s.id COLLATE \"C\",g.id COLLATE \"C\" LIMIT 201 FOR SHARE OF f,s,g,c,l", crate::postgres::SITE_COLLECTION))
        .bind(actor.id).bind(category).bind(model).fetch_all(&mut *conn).await?;
    let truncated = rows.len() > 200;
    let scanned = rows.len().min(200);
    let mut sources = 0;
    let mut unverified = 0;
    let mut items: Vec<Value> = vec![];
    for row in rows.into_iter().take(200) {
        let group: String = row.try_get("group_id")?;
        let site: String = row.try_get("site_id")?;
        let source=sqlx::query("SELECT source_namespace,version FROM catalog_publication_sources WHERE group_id=$1 AND site_id=$2 AND authorized FOR SHARE")
            .bind(&group).bind(&site).fetch_optional(&mut *conn).await?;
        let Some(source) = source else {
            unverified += 1;
            continue;
        };
        sources += 1;
        let proof=sqlx::query("SELECT p.event_id,p.occurred_at,p.recorded_at,p.classification,p.evidence_digest,e.generation,e.predecessor FROM catalog_publication_proofs p JOIN catalog_publication_events e ON e.id=p.event_id WHERE p.group_id=$1 AND p.site_id=$2 AND p.source_namespace=$3 AND p.source_version=$4 AND p.occurred_at>=$5 AND p.occurred_at<=$6 AND NOT EXISTS(SELECT 1 FROM catalog_publication_events reset WHERE reset.group_id=e.group_id AND reset.sequence>e.sequence AND reset.kind='legacy_state') ORDER BY p.occurred_at DESC,p.event_id COLLATE \"C\" LIMIT 1")
            .bind(&group).bind(&site).bind(source.get::<String,_>("source_namespace")).bind(source.get::<i64,_>("version")).bind(start).bind(as_of).fetch_optional(&mut *conn).await?;
        let Some(proof) = proof else {
            unverified += 1;
            continue;
        };
        let available = row.get::<bool, _>("collected")
            && !row.get::<bool, _>("review_required")
            && row.get::<String, _>("authorization_state") == "authorized"
            && row.get::<bool, _>("group_listed")
            && row.get::<bool, _>("line_listed");
        items.push(json!({"site_id":site,"group_id":group,"event_id":proof.try_get::<String,_>("event_id")?,"source":source.try_get::<String,_>("source_namespace")?,"classification":proof.try_get::<String,_>("classification")?,"occurred_at":proof.try_get::<DateTime<Utc>,_>("occurred_at")?,"recorded_at":proof.try_get::<DateTime<Utc>,_>("recorded_at")?,"generation":proof.try_get::<i64,_>("generation")?,"predecessor":proof.try_get::<Option<String>,_>("predecessor")?,"evidence_digest":proof.try_get::<String,_>("evidence_digest")?,"currently_available":available}));
    }
    items.sort_by(|a, b| {
        let timestamp = |v: &Value| {
            v["occurred_at"]
                .as_str()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        };
        timestamp(b)
            .cmp(&timestamp(a))
            .then(a["event_id"].as_str().cmp(&b["event_id"].as_str()))
    });
    let output_truncated = items.len() > 20;
    items.truncate(20);
    let missing = sources == 0;
    Ok(
        json!({"state":if missing {"unavailable"} else {"available"},"reason":if missing {Some("verified_first_publication_source_missing")}else{None},"provenance":if missing {"catalog_listing_state_only"} else {"verified_publication_ledger"},"historic_coverage":"unknown","selection":"groups_under_saved_sites","category_key":category,"model_key":model,"window_start":start,"window_end":as_of,"as_of":as_of,"limit":20,"scope_limit":200,"scanned":scanned,"authorized_sources":sources,"without_window_proof":unverified,"scope_complete":!truncated,"truncated":truncated||output_truncated,"items":items}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_publication_requires_origin_and_start_evidence() {
        assert_eq!(
            classification(true, "tracking_started", 1),
            "first_publication"
        );
        assert_eq!(
            classification(false, "tracking_started", 1),
            "verified_publication"
        );
        assert_eq!(
            classification(true, "legacy_state", 1),
            "verified_publication"
        );
        assert_eq!(classification(true, "unlisted", 2), "relist");
        assert_eq!(
            classification(true, "legacy_state", 2),
            "verified_publication"
        );
        assert!(!digest("raw evidence"));
    }
}
