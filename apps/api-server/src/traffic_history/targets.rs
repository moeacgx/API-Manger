//! 仅发现已有受信登记；授权过滤发生在分页和游标生成之前。
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    after: String,
}
struct Query {
    limit: u16,
    cursor: Option<Cursor>,
}
fn query(raw: Option<&str>) -> Result<Query, Error> {
    let raw = raw.unwrap_or("");
    if raw.len() > 2048 {
        return Err(Error::Invalid);
    }
    let mut limit = None;
    let mut cursor = None;
    for (key, value) in url::form_urlencoded::parse(raw.as_bytes()) {
        match key.as_ref() {
            "limit" if limit.is_none() => {
                limit = Some(value.parse::<u16>().map_err(|_| Error::Invalid)?)
            }
            "cursor" if cursor.is_none() && value.len() <= 512 => {
                let parsed: Cursor =
                    serde_json::from_str(&value).map_err(|_| Error::InvalidCursor)?;
                Id::new(parsed.after.clone()).map_err(|_| Error::InvalidCursor)?;
                cursor = Some(parsed);
            }
            _ => return Err(Error::Invalid),
        }
    }
    let limit = limit.unwrap_or(20);
    if !(1..=50).contains(&limit) {
        return Err(Error::Invalid);
    }
    Ok(Query { limit, cursor })
}
#[derive(Serialize)]
struct Target {
    target: String,
    instance: Instance,
    group: String,
    requested_model: String,
}
#[derive(Serialize)]
struct Instance {
    id: String,
    label: String,
}
#[derive(Serialize)]
struct Page {
    items: Vec<Target>,
    next: Option<Cursor>,
}

pub(super) async fn list(
    State(state): State<HistoryState>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let result=async {
        state.auth.check_read_origin(&headers).map_err(|e|e.into_response())?;
        let token=state.auth.session(&headers).map_err(|e|e.into_response())?;
        let identity=RequestIdentity::from_cookie(&token).map_err(access_error)?;
        if !state.config.enabled {return Err(error_response(Error::Disabled));}
        let query=query(raw.as_deref()).map_err(error_response)?;
        let mut tx=state.pool.begin().await.map_err(|_|error_response(Error::Unavailable))?;
        sqlx::query("SET LOCAL statement_timeout='3s'").execute(&mut *tx).await.map_err(|_|error_response(Error::Unavailable))?;
        sqlx::query("SET LOCAL lock_timeout='1s'").execute(&mut *tx).await.map_err(|_|error_response(Error::Unavailable))?;
        // 复用用户→会话→按ID排序实例→当前授权锁；不调用 activity 或账本入口。
        let instances=identity.instances(&mut tx,Permission::Read).await.map_err(access_error)?;
        let after=query.cursor.map(|c|c.after).unwrap_or_default();
        if !after.is_empty() {
            // 游标只是已授权位置；不可使用隐藏、禁用、撤权或不存在的目标作为锚点。
            let anchor:Option<String>=sqlx::query_scalar("SELECT t.target_key FROM traffic_history_targets t JOIN access_instance_targets a ON a.stable_key=t.target_key AND a.instance_id=t.instance_id WHERE t.target_key=$1 AND t.instance_id=ANY($2) AND t.enabled FOR SHARE OF t,a")
                .bind(&after).bind(&instances).fetch_optional(&mut *tx).await.map_err(|_|error_response(Error::Unavailable))?;
            if anchor.is_none(){return Err(error_response(Error::InvalidCursor));}
        }
        let mut rows=sqlx::query("SELECT t.target_key,t.instance_id,left(i.display_name,256) AS label,t.group_code,t.requested_model FROM traffic_history_targets t JOIN access_instance_targets a ON a.stable_key=t.target_key AND a.instance_id=t.instance_id JOIN access_instances i ON i.id=t.instance_id WHERE t.enabled AND i.enabled AND t.instance_id=ANY($1) AND t.target_key>$2 ORDER BY t.target_key LIMIT $3 FOR SHARE OF t,a")
            .bind(&instances).bind(&after).bind(i64::from(query.limit)+1).fetch_all(&mut *tx).await.map_err(|_|error_response(Error::Unavailable))?;
        let more=rows.len()>usize::from(query.limit);
        rows.truncate(usize::from(query.limit));
        let items=rows.into_iter().map(|row|->Result<Target,sqlx::Error>{Ok(Target {target:row.try_get("target_key")?,instance:Instance {id:row.try_get::<i64,_>("instance_id")?.to_string(),label:row.try_get("label")?},group:row.try_get("group_code")?,requested_model:row.try_get("requested_model")?})}).collect::<Result<Vec<_>,_>>().map_err(|_|error_response(Error::Unavailable))?;
        // 只使用已经返回的末项，不将 lookahead（即使获准）或隐藏候选键写入游标。
        let next=if more {items.last().map(|item|Cursor {after:item.target.clone()})}else{None};
        // 锚点或页查询可能等待登记锁；提交前复核同一会话的自然期限，不续期。
        identity.lock(&mut tx).await.map_err(access_error)?;
        tx.commit().await.map_err(|_|error_response(Error::Unavailable))?;
        Ok(Json(Page {items,next}).into_response())
    }.await;
    let mut response = result.unwrap_or_else(|e| e);
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::VARY,
        HeaderValue::from_static("Cookie, Origin, Sec-Fetch-Site"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selector_query_is_bounded_and_accepts_no_scope_claims() {
        for raw in [
            "limit=0",
            "limit=51",
            "limit=1&limit=2",
            "instance=1",
            "enabled=true",
            "proof=true",
            "cursor=null",
            "cursor={}",
            "cursor=%7B%22after%22%3A%22%22%7D",
        ] {
            assert!(query(Some(raw)).is_err());
        }
        assert!(query(Some(&"x".repeat(2049))).is_err());
        assert_eq!(query(None).unwrap().limit, 20);
    }
}
