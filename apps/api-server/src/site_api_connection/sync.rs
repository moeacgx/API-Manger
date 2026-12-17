use super::*;
use api_manger_discovery::account_sync::{self, Resource};
use serde_json::Value;
use std::time::Duration;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Retry {
    account_id: String,
    connection_version: i64,
    grant_generation: String,
    resources: Vec<Resource>,
}

// 账号连接与读取范围来自同一事务。重新保存或重发许可时不能继承旧账号身份的快照。
pub(super) async fn enqueue(
    tx: &mut Transaction<'_, Postgres>,
    site: &str,
    account: &str,
    actor: i64,
    request: Option<&Retry>,
) -> Result<(), Failure> {
    let allowed: Vec<(Resource, i64, i64)> = sqlx::query_as(
        "SELECT resource,connection_version,grant_generation FROM catalog_account_read_scope
         WHERE site_id=$1 AND account_id=$2 AND (owner_id IS NULL OR owner_id=$3)
         ORDER BY resource",
    )
    .bind(site)
    .bind(account)
    .bind(actor)
    .fetch_all(&mut **tx)
    .await?;
    if let Some(input) = request {
        if input.resources.is_empty()
            || input.resources.len() > 2
            || (input.resources.len() == 2 && input.resources[0] == input.resources[1])
        {
            return Err(Failure::Invalid);
        }
        if !input.resources.iter().all(|kind| {
            allowed.iter().any(|(resource, version, generation)| {
                resource == kind
                    && input.connection_version == *version
                    && input.grant_generation == generation.to_string()
            })
        }) {
            return Err(Failure::VersionConflict);
        }
    }
    for (kind, version, generation) in allowed {
        if request.is_some_and(|input| !input.resources.contains(&kind)) {
            continue;
        }
        sqlx::query(r#"
            INSERT INTO catalog_account_sync AS job
                (site_id,account_id,resource,actor_id,connection_version,grant_generation)
            VALUES ($1,$2,$3,$4,$5,$6)
            ON CONFLICT (site_id,account_id,resource) DO UPDATE SET
                actor_id=$4,connection_version=$5,grant_generation=$6,
                requested_at=clock_timestamp(),revision=EXCLUDED.revision,
                phase='queued',failure=NULL,lease_until=NULL,attempted_at=NULL,
                items=CASE WHEN (job.connection_version,job.grant_generation)=($5,$6) THEN job.items END,
                snapshot_id=CASE WHEN (job.connection_version,job.grant_generation)=($5,$6) THEN job.snapshot_id END,
                success_at=CASE WHEN (job.connection_version,job.grant_generation)=($5,$6) THEN job.success_at END
            WHERE job.phase NOT IN ('queued','running')
               OR (job.connection_version,job.grant_generation)<>($5,$6)
               OR NOT EXISTS (SELECT FROM access_users WHERE id=job.actor_id AND enabled AND role='administrator')
        "#).bind(site).bind(account).bind(kind).bind(actor).bind(version).bind(generation)
            .execute(&mut **tx).await?;
    }
    Ok(())
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub(super) struct Options {
    #[serde(default)]
    tokens: bool,
}

pub(super) async fn status(
    State(service): State<Service>,
    Extension(session): Extension<Arc<Session>>,
    Path((site, account)): Path<(String, String)>,
    Query(options): Query<Options>,
) -> Result<Json<Value>, Failure> {
    let mut tx = store::begin(&service.pool).await?;
    let actor = administrator(&session.identity, &mut tx).await?;
    store::site(&mut tx, &site, false).await?;
    store::verify_visible_account(&mut tx, &site, &account, actor.id).await?;
    let data: Value = sqlx::query_scalar(include_str!("sync_status.sql"))
        .bind(&site)
        .bind(&account)
        .bind(service.keys.is_some())
        .bind(options.tokens)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(data))
}

pub(super) async fn retry(
    State(service): State<Service>,
    Extension(session): Extension<Arc<Session>>,
    Path((site, account)): Path<(String, String)>,
    body: Result<Json<Retry>, JsonRejection>,
) -> Result<StatusCode, Failure> {
    let Json(input) = body.map_err(|_| Failure::Invalid)?;
    if input.account_id != account {
        return Err(Failure::Invalid);
    }
    if service.keys.is_none() {
        return Err(Failure::Unavailable);
    }
    let mut tx = store::begin(&service.pool).await?;
    let actor = administrator(&session.identity, &mut tx).await?;
    store::site(&mut tx, &site, true).await?;
    store::verify_visible_account(&mut tx, &site, &account, actor.id).await?;
    enqueue(&mut tx, &site, &account, actor.id, Some(&input)).await?;
    session.identity.activity(&mut tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(sqlx::FromRow)]
struct Job {
    site_id: String,
    account_id: String,
    resource: Resource,
    revision: i64,
    connection_version: i64,
    api_base_url: String,
    expected_user_id: i64,
    sealed: Vec<u8>,
}

async fn claim(pool: &PgPool, resource: Resource) -> Result<Option<Job>, Failure> {
    let job = sqlx::query_as(r#"
        WITH candidate AS (
            SELECT j.site_id,j.account_id,j.resource,j.revision,s.api_base_url,s.expected_user_id,c.sealed
            FROM catalog_account_sync j
            JOIN catalog_current_account_sync s USING(site_id,account_id,resource,revision)
            JOIN catalog_site_api_connections c USING(site_id,account_id)
            WHERE j.resource=$1 AND (j.phase='queued' OR (j.phase='running' AND j.lease_until<=clock_timestamp()))
            ORDER BY j.requested_at,j.revision LIMIT 1 FOR UPDATE OF j SKIP LOCKED
        )
        UPDATE catalog_account_sync j SET phase='running',attempted_at=clock_timestamp(),
            lease_until=clock_timestamp()+interval '150 seconds',revision=nextval('catalog_account_sync_revision')
        FROM candidate x WHERE (j.site_id,j.account_id,j.resource,j.revision)=(x.site_id,x.account_id,x.resource,x.revision)
        RETURNING j.site_id,j.account_id,j.resource,j.revision,j.connection_version,
            x.api_base_url,x.expected_user_id,x.sealed
    "#).bind(resource).fetch_optional(pool).await?;
    Ok(job)
}

fn take_field<'a>(payload: &mut &'a [u8]) -> Option<&'a str> {
    let (size, rest) = payload.split_at_checked(8)?;
    let length = usize::try_from(u64::from_be_bytes(size.try_into().ok()?)).ok()?;
    let (value, rest) = rest.split_at_checked(length)?;
    *payload = rest;
    std::str::from_utf8(value).ok()
}

async fn read_job(pool: &PgPool, keys: &KeyRing, job: &Job) -> Result<Value, &'static str> {
    let url = normalize_base(&job.api_base_url).ok_or("unavailable")?;
    let aad = connection_aad(
        &job.site_id,
        &job.account_id,
        &url,
        MethodKind::Authorized,
        job.connection_version,
    );
    let data = keys
        .open_site_connection(&aad, &job.sealed)
        .map_err(|_| "unavailable")?;
    let mut payload = data.as_slice();
    let user = take_field(&mut payload).ok_or("unavailable")?;
    let access = take_field(&mut payload).ok_or("unavailable")?;
    if user != job.expected_user_id.to_string() || !payload.is_empty() {
        return Err("rejected");
    }
    let secret = Secret::new(access.to_owned());
    let current = || async {
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT FROM catalog_current_account_sync
            WHERE site_id=$1 AND account_id=$2 AND resource=$3 AND revision=$4
              AND phase='running' AND lease_until>clock_timestamp())",
        )
        .bind(&job.site_id)
        .bind(&job.account_id)
        .bind(job.resource)
        .bind(job.revision)
        .fetch_one(pool)
        .await
        .unwrap_or(false)
    };
    account_sync::read(&url, job.expected_user_id, &secret, job.resource, current).await
}

async fn process(pool: &PgPool, keys: &KeyRing, kind: Resource) -> Result<bool, Failure> {
    let Some(job) = claim(pool, kind).await? else {
        return Ok(false);
    };
    let outcome = tokio::time::timeout(Duration::from_secs(120), read_job(pool, keys, &job))
        .await
        .unwrap_or(Err("timeout"));
    let (items, failure) = match outcome {
        Ok(items) => (Some(items), None),
        Err(code) => (None, Some(code)),
    };
    // 网络期间不持有数据库锁。提交前与连接替换、撤权互斥并复核任务代次。
    let mut tx = store::begin(pool).await?;
    store::site(&mut tx, &job.site_id, false).await?;
    sqlx::query(r#"
        UPDATE catalog_account_sync j SET
            phase=CASE WHEN $5::jsonb IS NULL THEN 'failed' ELSE 'ready' END,
            revision=nextval('catalog_account_sync_revision'),
            failure=$6,lease_until=NULL,items=coalesce($5,j.items),
            success_at=CASE WHEN $5 IS NULL THEN j.success_at ELSE clock_timestamp() END,
            snapshot_id=CASE WHEN $5 IS NULL THEN j.snapshot_id ELSE j.revision END
        FROM catalog_current_account_sync s
        WHERE j.site_id=$1 AND j.account_id=$2 AND j.resource=$3 AND j.revision=$4
          AND (s.site_id,s.account_id,s.resource,s.revision)=(j.site_id,j.account_id,j.resource,j.revision)
          AND j.phase='running' AND j.lease_until>clock_timestamp()
    "#).bind(&job.site_id).bind(&job.account_id).bind(kind).bind(job.revision).bind(items).bind(failure)
        .execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(true)
}

async fn consume(pool: &PgPool, keys: &KeyRing, kind: Resource) {
    loop {
        let pause = match process(pool, keys, kind).await {
            Ok(true) => continue,
            Ok(false) => 2,
            Err(_) => 10,
        };
        tokio::time::sleep(Duration::from_secs(pause)).await;
    }
}

pub async fn run_account_sync(pool: &PgPool) {
    let Some(keys) = installed_keys() else {
        return std::future::pending().await;
    };
    tokio::join!(
        consume(pool, &keys, Resource::Catalog),
        consume(pool, &keys, Resource::Tokens)
    );
}
