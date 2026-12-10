use super::*;

const MAX_INSTALLATION_DAYS: i64 = 31;

type AvailableGrantRow = (
    String,
    MethodKind,
    i64,
    Platform,
    DateTime<Utc>,
    Option<i64>,
    Option<i64>,
);
type GrantStatusRow = (i64, Platform, DateTime<Utc>, Option<i64>, Option<i64>, bool);

pub struct InstallGrant {
    pub site_id: String,
    pub api_base_url: String,
    pub platform: Platform,
    pub method: MethodKind,
    pub expected_user_id: Option<i64>,
    pub proof_token_id: Option<i64>,
    pub permission_reference: String,
    pub expires_at: DateTime<Utc>,
}

pub async fn install_grant(pool: &PgPool, input: InstallGrant) -> Result<(), &'static str> {
    const INVALID: &str = "站点 API 连接许可不可用";
    let base = normalize_url(&input.api_base_url).map_err(|_| INVALID)?;
    let grant = Grant {
        generation: 0,
        platform: input.platform,
        expires_at: input.expires_at,
        expected_user_id: input.expected_user_id,
        proof_token_id: input.proof_token_id,
    };
    if grant.protocol(&base, input.method).is_none()
        || input.permission_reference.trim().is_empty()
        || input.permission_reference.len() > 128
        || input.permission_reference.chars().any(char::is_control)
    {
        return Err(INVALID);
    }
    let mut tx = begin(pool).await.map_err(|_| INVALID)?;
    site(&mut tx, &input.site_id, true)
        .await
        .map_err(|_| INVALID)?;
    let time = now(&mut tx).await.map_err(|_| INVALID)?;
    if !(time + 1..=time + MAX_INSTALLATION_DAYS * 86400).contains(&input.expires_at.timestamp()) {
        return Err(INVALID);
    }
    let allowed: bool = sqlx::query_scalar("SELECT NOT EXISTS(SELECT 1 FROM catalog_site_api_grants WHERE site_id=$1 AND enabled AND expires_at>clock_timestamp() AND platform<>$2)")
        .bind(&input.site_id).bind(input.platform).fetch_one(&mut *tx).await.map_err(|_| INVALID)?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM catalog_site_api_grants WHERE site_id=$1 AND (api_base_url<>$2 OR method<>$3)")
        .bind(&input.site_id).bind(base.as_str()).bind(input.method).fetch_one(&mut *tx).await.map_err(|_| INVALID)?;
    if !allowed || count >= 32 {
        return Err(INVALID);
    }
    sqlx::query("INSERT INTO catalog_site_api_grants(site_id,api_base_url,platform,method,expected_user_id,proof_token_id,permission_reference,expires_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT(site_id,api_base_url,method) DO UPDATE SET platform=EXCLUDED.platform,expected_user_id=EXCLUDED.expected_user_id,proof_token_id=EXCLUDED.proof_token_id,permission_reference=EXCLUDED.permission_reference,expires_at=EXCLUDED.expires_at,enabled=true,generation=EXCLUDED.generation")
        .bind(input.site_id).bind(base.as_str()).bind(input.platform).bind(input.method).bind(input.expected_user_id)
        .bind(input.proof_token_id).bind(input.permission_reference).bind(input.expires_at).execute(&mut *tx).await.map_err(|_| INVALID)?;
    tx.commit().await.map_err(|_| INVALID)
}

pub async fn revoke_grant(
    pool: &PgPool,
    site_id: &str,
    api_base_url: &str,
    method: MethodKind,
) -> Result<(), &'static str> {
    const INVALID: &str = "站点 API 连接许可不可用";
    let base = normalize_url(api_base_url).map_err(|_| INVALID)?;
    let mut tx = begin(pool).await.map_err(|_| INVALID)?;
    site(&mut tx, site_id, true).await.map_err(|_| INVALID)?;
    sqlx::query("UPDATE catalog_site_api_grants SET enabled=false,generation=nextval('catalog_site_api_grant_generation') WHERE site_id=$1 AND api_base_url=$2 AND method=$3 AND enabled")
        .bind(site_id).bind(base.as_str()).bind(method).execute(&mut *tx).await.map_err(|_| INVALID)?;
    tx.commit().await.map_err(|_| INVALID)
}

pub(super) async fn begin(pool: &PgPool) -> Result<Transaction<'_, Postgres>, Failure> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL lock_timeout='2s'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL statement_timeout='5s'")
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

pub(super) async fn site(
    tx: &mut Transaction<'_, Postgres>,
    site_id: &str,
    write: bool,
) -> Result<(), Failure> {
    let query = if write {
        "SELECT id FROM catalog_sites WHERE id=$1 FOR NO KEY UPDATE"
    } else {
        "SELECT id FROM catalog_sites WHERE id=$1 FOR SHARE"
    };
    sqlx::query_scalar::<_, String>(query)
        .bind(site_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(Failure::NotFound)?;
    Ok(())
}

pub(super) async fn now(tx: &mut Transaction<'_, Postgres>) -> Result<i64, Failure> {
    Ok(
        sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint")
            .fetch_one(&mut **tx)
            .await?,
    )
}

#[derive(sqlx::FromRow)]
struct Stored {
    version: i64,
    #[sqlx(flatten)]
    connection: Connection,
}

pub(super) async fn view(
    tx: &mut Transaction<'_, Postgres>,
    site_id: String,
    enabled: bool,
) -> Result<View, Failure> {
    let stored = sqlx::query_as::<_, Stored>("SELECT version,api_base_url,method,verified_at FROM catalog_site_api_connections WHERE site_id=$1")
        .bind(&site_id).fetch_optional(&mut **tx).await?;
    let mut methods = Vec::<Capability>::new();
    let mut platform = None;
    if enabled {
        let rows: Vec<AvailableGrantRow> = sqlx::query_as("SELECT api_base_url,method,generation,platform,expires_at,expected_user_id,proof_token_id FROM catalog_site_api_grants WHERE site_id=$1 AND enabled AND expires_at>date_trunc('second', clock_timestamp())+interval '1 second' ORDER BY method,api_base_url")
            .bind(&site_id).fetch_all(&mut **tx).await?;
        for (
            address,
            method,
            generation,
            candidate,
            expires_at,
            expected_user_id,
            proof_token_id,
        ) in rows
        {
            let grant = Grant {
                generation,
                platform: candidate,
                expires_at,
                expected_user_id,
                proof_token_id,
            };
            if normalize_base(&address).is_none_or(|base| {
                base.as_str() != address || grant.protocol(&base, method).is_none()
            }) {
                continue;
            }
            if platform.is_some_and(|previous| previous != candidate) {
                return Err(Failure::Unavailable);
            }
            platform = Some(candidate);
            if !methods.iter().any(|value| value.kind == method) {
                methods.push(Capability {
                    kind: method,
                    account_field: method.account_field(),
                });
            }
        }
    }
    Ok(View {
        site_id,
        version: stored.as_ref().map_or(0, |value| value.version),
        platform,
        availability: if methods.is_empty() {
            "unconfigured"
        } else {
            "available"
        },
        methods,
        connection: stored.map(|value| value.connection),
    })
}

pub(super) async fn check(
    tx: &mut Transaction<'_, Postgres>,
    site_id: &str,
    base: &Url,
    draft: &Draft,
) -> Result<Grant, Failure> {
    check_inner(tx, site_id, base, draft, Failure::Invalid).await
}

pub(super) async fn check_for_save(
    tx: &mut Transaction<'_, Postgres>,
    site_id: &str,
    base: &Url,
    draft: &Draft,
) -> Result<Grant, Failure> {
    check_inner(tx, site_id, base, draft, Failure::TestRequired).await
}

async fn check_inner(
    tx: &mut Transaction<'_, Postgres>,
    site_id: &str,
    base: &Url,
    draft: &Draft,
    mismatch: Failure,
) -> Result<Grant, Failure> {
    let version: Option<i64> =
        sqlx::query_scalar("SELECT version FROM catalog_site_api_connections WHERE site_id=$1")
            .bind(site_id)
            .fetch_optional(&mut **tx)
            .await?;
    let present: Option<GrantStatusRow> = sqlx::query_as("SELECT generation,platform,expires_at,expected_user_id,proof_token_id,enabled AND expires_at>date_trunc('second', clock_timestamp())+interval '1 second' FROM catalog_site_api_grants WHERE site_id=$1 AND api_base_url=$2 AND method=$3 FOR SHARE")
        .bind(site_id).bind(base.as_str()).bind(draft.method).fetch_optional(&mut **tx).await?;
    let grant = match present {
        Some((generation, platform, expires_at, expected_user_id, proof_token_id, true)) => Grant {
            generation,
            platform,
            expires_at,
            expected_user_id,
            proof_token_id,
        },
        Some(_) => return Err(Failure::Unavailable),
        None => {
            let available: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM catalog_site_api_grants WHERE site_id=$1 AND enabled AND expires_at>date_trunc('second', clock_timestamp())+interval '1 second')")
                .bind(site_id).fetch_one(&mut **tx).await?;
            return Err(if available {
                mismatch
            } else {
                Failure::Unavailable
            });
        }
    };
    grant
        .protocol(base, draft.method)
        .ok_or(Failure::Unavailable)?;
    if version.unwrap_or(0) != draft.expected_version {
        return Err(Failure::VersionConflict);
    }
    Ok(grant)
}

pub(super) async fn write(
    tx: &mut Transaction<'_, Postgres>,
    site_id: &str,
    old_version: i64,
    value: Connection,
    sealed: &[u8],
) -> Result<(), Failure> {
    let result = if old_version == 0 {
        sqlx::query("INSERT INTO catalog_site_api_connections(site_id,version,api_base_url,method,verified_at,sealed) VALUES($1,1,$2,$3,$4,$5) ON CONFLICT(site_id) DO NOTHING")
            .bind(site_id).bind(value.api_base_url).bind(value.method).bind(value.verified_at).bind(sealed).execute(&mut **tx).await?
    } else {
        sqlx::query("UPDATE catalog_site_api_connections SET version=version+1,api_base_url=$2,method=$3,verified_at=$4,sealed=$5 WHERE site_id=$1 AND version=$6")
            .bind(site_id).bind(value.api_base_url).bind(value.method).bind(value.verified_at).bind(sealed).bind(old_version).execute(&mut **tx).await?
    };
    if result.rows_affected() != 1 {
        return Err(Failure::VersionConflict);
    }
    Ok(())
}

pub(super) async fn audit(
    tx: &mut Transaction<'_, Postgres>,
    actor_id: i64,
    site_id: &str,
    operation: &'static str,
    result: &'static str,
    version: i64,
) -> Result<(), Failure> {
    sqlx::query("INSERT INTO catalog_site_api_audit(actor_id,site_id,operation,result,connection_version) VALUES($1,$2,$3,$4,$5)")
        .bind(actor_id).bind(site_id).bind(operation).bind(result).bind(version).execute(&mut **tx).await?;
    Ok(())
}
