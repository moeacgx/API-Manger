use super::*;
use projection::Projection;
use sqlx::{Connection, PgConnection};

fn db(_: sqlx::Error) -> &'static str {
    "database_or_constraint"
}
fn digest(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn proof(mode: &str, batch: &str, owner: (i64, i64), state: &Value) -> String {
    hash(
        json!(["apw.catalog.v1", mode, batch, owner, state])
            .to_string()
            .as_bytes(),
    )
}
pub async fn run(args: &[String], bytes: &[u8]) -> Result<Value> {
    let (undo, batch, approval) = match args {
        [cmd] if cmd == "preview" => (false, hash(bytes), None),
        [cmd, p] if cmd == "apply" && digest(p) => (false, hash(bytes), Some(p)),
        [cmd, b] if cmd == "rollback-preview" && digest(b) => (true, b.clone(), None),
        [cmd, b, p] if cmd == "rollback" && digest(b) && digest(p) => (true, b.clone(), Some(p)),
        _ => {
            return Err(
                "usage: preview | apply PLAN | rollback-preview BATCH | rollback BATCH PLAN",
            );
        }
    };
    let snapshot = if undo { None } else { Some(parse(bytes)?) };
    let mut conn = PgConnection::connect(
        &std::env::var("DATABASE_URL").map_err(|_| "database_configuration")?,
    )
    .await
    .map_err(db)?;
    let mut tx = conn.begin().await.map_err(db)?;
    if approval.is_none() {
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *tx)
            .await
            .map_err(db)?;
    }
    sqlx::raw_sql("SET LOCAL lock_timeout='3s'; SET LOCAL statement_timeout='45s'; SET LOCAL TIME ZONE 'UTC'; SET LOCAL search_path=pg_catalog,public;").execute(&mut *tx).await.map_err(db)?;
    if approval.is_some() {
        sqlx::raw_sql("LOCK TABLE access_users, access_instances, access_instance_targets, access_grants, access_personal_installation IN SHARE MODE;
          LOCK TABLE catalog_apw_batches,catalog_apw_facts,catalog_apw_receipts,catalog_apw_created,catalog_apw_rollbacks IN SHARE ROW EXCLUSIVE MODE;
          LOCK TABLE catalog_categories,catalog_tags IN SHARE MODE;
          LOCK TABLE catalog_sites,catalog_identities,catalog_groups,catalog_lines,catalog_quotes,catalog_group_tags IN SHARE ROW EXCLUSIVE MODE;").execute(&mut *tx).await.map_err(db)?;
    }
    let owner = scope(&mut tx).await?;
    let result = if let Some(s) = snapshot {
        import(&mut tx, owner, &batch, &s, approval).await?
    } else {
        rollback(&mut tx, owner, &batch, approval).await?
    };
    tx.commit()
        .await
        .map_err(|_| "commit_unknown_check_batch")?;
    Ok(result)
}

async fn scope(conn: &mut PgConnection) -> Result<(i64, i64)> {
    let owners: Vec<(i64, i64)> =
        sqlx::query_as("SELECT actor_id,instance_id FROM access_personal_scope LIMIT 2")
            .fetch_all(conn)
            .await
            .map_err(db)?;
    match owners.as_slice() {
        [owner] => Ok(*owner),
        _ => Err("personal_scope"),
    }
}

async fn import(
    conn: &mut PgConnection,
    owner: (i64, i64),
    batch: &str,
    s: &Snapshot,
    approval: Option<&String>,
) -> Result<Value> {
    // Snapshot IDs are immutable idempotency keys. New snapshots append membership facts;
    // omissions never delete previously imported groups or model links.
    let prior:Vec<(String,String,bool,i64,i64)>=sqlx::query_as("SELECT b.batch,b.plan,r.batch IS NOT NULL,b.actor_id,b.instance_id FROM catalog_apw_batches b LEFT JOIN catalog_apw_rollbacks r USING(batch) WHERE b.source_instance=$1 AND b.snapshot_id=$2")
        .bind(&s.source_instance).bind(&s.snapshot_id).fetch_all(&mut *conn).await.map_err(db)?;
    if !prior.is_empty() {
        let [(id, plan, false, a, i)] = prior.as_slice() else {
            return Err("snapshot_conflict");
        };
        check(
            id == batch && owner == (*a, *i) && approval.is_none_or(|p| p == plan),
            "snapshot_conflict",
        )?;
        verify(conn, batch).await?;
        return Ok(json!({"status":"already_applied","batch":batch,"counts":s.counts}));
    }
    let urls: Vec<_> = s.entries()?.into_values().collect();
    let identities:Vec<(String,String,i64)>=sqlx::query_as("SELECT i.entry_url,s.id,s.version FROM catalog_identities i JOIN catalog_sites s ON s.id=i.site_id WHERE i.entry_url=ANY($1) ORDER BY i.entry_url COLLATE \"C\"")
        .bind(urls).fetch_all(&mut *conn).await.map_err(db)?;
    let existing = identities
        .iter()
        .map(|(u, id, _)| (u.clone(), id.clone()))
        .collect();
    let existing_group_rows:Vec<(String,String,String)>=sqlx::query_as(
        "SELECT a.channel_id,g.upstream_key,g.group_id FROM catalog_account_directory a JOIN catalog_account_groups g ON g.account_id=a.id WHERE a.source_instance=$1 AND (a.actor_id IS NULL OR a.actor_id=$2) ORDER BY a.channel_id,g.upstream_key COLLATE \"C\"",
    ).bind(&s.source_instance).bind(owner.0).fetch_all(&mut *conn).await.map_err(db)?;
    let existing_groups: BTreeMap<(String, String), String> = existing_group_rows
        .iter()
        .map(|(channel, key, group)| (channel.clone(), key.clone(), group.clone()))
        .map(|(c, k, g)| ((c, k), g))
        .collect();
    let existing_line_rows:Vec<(String,String,String,String)>=sqlx::query_as(
        "SELECT a.channel_id,ag.upstream_key,l.model_key,l.id FROM catalog_account_directory a JOIN catalog_account_groups ag ON ag.account_id=a.id JOIN catalog_lines l ON l.group_id=ag.group_id WHERE a.source_instance=$1 AND (a.actor_id IS NULL OR a.actor_id=$2) ORDER BY a.channel_id,ag.upstream_key COLLATE \"C\",l.model_key COLLATE \"C\"",
    ).bind(&s.source_instance).bind(owner.0).fetch_all(&mut *conn).await.map_err(db)?;
    let existing_lines: BTreeMap<(String, String, String), String> = existing_line_rows
        .iter()
        .map(|(channel, group, model, line)| {
            (
                (channel.clone(), group.clone(), model.clone()),
                line.clone(),
            )
        })
        .collect();
    let now: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&mut *conn)
        .await
        .map_err(db)?;
    let p = s.project(batch, &existing, &existing_groups, &existing_lines, now)?;
    let collision: bool = sqlx::query_scalar("WITH planned AS (SELECT * FROM jsonb_to_recordset($1) x(id text,site_id text,upstream_key text)) SELECT EXISTS(SELECT FROM catalog_groups g JOIN planned p ON p.site_id=g.site_id AND p.upstream_key=g.upstream_key WHERE g.id<>p.id)")
        .bind(sqlx::types::Json(&p.groups)).fetch_one(&mut *conn).await.map_err(db)?;
    check(!collision, "group_conflict")?;
    let categories: Vec<_> = s
        .group_confirmations
        .iter()
        .map(|c| &c.category_key)
        .collect();
    let tags: Vec<_> = s
        .group_confirmations
        .iter()
        .flat_map(|c| &c.target_tag_keys)
        .collect();
    let cats: Vec<(String, i64)> = sqlx::query_as(
        "SELECT key,version FROM catalog_categories WHERE key=ANY($1) AND active ORDER BY key",
    )
    .bind(categories)
    .fetch_all(&mut *conn)
    .await
    .map_err(db)?;
    let defs:Vec<(String,String,i64)>=sqlx::query_as("SELECT key,category_key,version FROM catalog_tags WHERE key=ANY($1) AND active ORDER BY key").bind(tags).fetch_all(&mut *conn).await.map_err(db)?;
    for c in &s.group_confirmations {
        check(
            cats.iter().any(|(k, _)| *k == c.category_key)
                && c.target_tag_keys.iter().all(|t| {
                    defs.iter()
                        .any(|(k, cat, _)| k == t && *cat == c.category_key)
                }),
            "taxonomy_conflict",
        )?;
    }
    let plan = proof(
        "apply",
        batch,
        owner,
        &json!([
            identities,
            cats,
            defs,
            hash(
                json!([p.sites, p.groups, p.lines, p.quotes])
                    .to_string()
                    .as_bytes()
            )
        ]),
    );
    if let Some(expected) = approval {
        check(*expected == plan, "stale_plan")?;
        sqlx::query("INSERT INTO catalog_apw_batches(batch,actor_id,instance_id,source_instance,snapshot_id,source_revision,exported_at,counts,plan) VALUES($1,$2,$3,$4,$5,$6,$7::text::timestamptz,$8,$9)")
            .bind(batch).bind(owner.0).bind(owner.1).bind(&s.source_instance).bind(&s.snapshot_id).bind(&s.source_revision).bind(&s.exported_at).bind(json!(s.counts)).bind(&plan).execute(&mut *conn).await.map_err(db)?;
        insert(conn, batch, &p).await?;
        verify(conn, batch).await?;
    }
    Ok(
        json!({"status":if approval.is_some(){"applied"}else{"preview"},"batch":batch,"plan":plan,"counts":s.counts,"projection":p.summary()}),
    )
}

async fn insert(conn: &mut PgConnection, batch: &str, p: &Projection) -> Result<()> {
    for (statement, rows) in [
        (
            "INSERT INTO catalog_sites(id,name,entry_url,collected) SELECT id,name,entry_url,true FROM jsonb_to_recordset($1) x(id text,name text,entry_url text)",
            &p.sites,
        ),
        (
            "INSERT INTO catalog_identities(entry_url,site_id,confirmed_by) SELECT entry_url,id,'entry' FROM jsonb_to_recordset($1) x(id text,entry_url text)",
            &p.sites,
        ),
        (
            "INSERT INTO catalog_groups(id,site_id,upstream_key,name,category_key) SELECT id,site_id,upstream_key,name,category_key FROM jsonb_to_recordset($1) x(id text,site_id text,upstream_key text,name text,category_key text)",
            &p.groups,
        ),
        (
            "INSERT INTO catalog_lines(id,group_id,model_key,model_name) SELECT id,group_id,model_key,model_key FROM jsonb_to_recordset($1) x(id text,group_id text,model_key text)",
            &p.lines,
        ),
        (
            "INSERT INTO catalog_quotes(id,line_id,nominal_multiplier,paid_cny,credited_usd,already_effective,currency,billing_unit,checked_at,valid_until,rank_multiplier,rank_ready) SELECT x.*,true FROM jsonb_to_recordset($1) x(id text,line_id text,nominal_multiplier numeric,paid_cny numeric,credited_usd numeric,already_effective boolean,currency text,billing_unit text,checked_at timestamptz,valid_until timestamptz,rank_multiplier numeric)",
            &p.quotes,
        ),
        (
            "UPDATE catalog_lines l SET current_quote_id=x.id FROM jsonb_to_recordset($1) x(id text,line_id text) WHERE l.id=x.line_id",
            &p.quotes,
        ),
    ] {
        let n = sqlx::query(statement)
            .bind(sqlx::types::Json(rows))
            .execute(&mut *conn)
            .await
            .map_err(db)?
            .rows_affected();
        check(n == rows.len() as u64, "write_count")?;
    }
    sqlx::query("INSERT INTO catalog_group_tags(group_id,tag_key) SELECT id,jsonb_array_elements_text(tags) FROM jsonb_to_recordset($1) x(id text,tags jsonb)").bind(sqlx::types::Json(&p.groups)).execute(&mut *conn).await.map_err(db)?;
    for chunk in p.facts.chunks(500) {
        let n=sqlx::query("WITH input AS MATERIALIZED (SELECT * FROM jsonb_to_recordset($2) x(kind text,ordinal int,data jsonb,target_id text,disposition text)), receipts AS (INSERT INTO catalog_apw_receipts SELECT $1,kind,ordinal,encode(sha256(convert_to(data::text,'UTF8')),'hex'),target_id,disposition FROM input RETURNING batch,kind,ordinal) INSERT INTO catalog_apw_facts SELECT batch,kind,ordinal,data FROM receipts JOIN input USING(kind,ordinal)")
            .bind(batch).bind(sqlx::types::Json(chunk)).execute(&mut *conn).await.map_err(db)?.rows_affected();
        check(n == chunk.len() as u64, "receipt_count")?;
    }
    sqlx::query("SELECT catalog_register_apw_accounts($1)")
        .bind(batch)
        .execute(&mut *conn)
        .await
        .map_err(db)?;
    let n = sqlx::query(&format!("INSERT INTO catalog_apw_created {IMAGES}"))
        .bind(batch)
        .execute(conn)
        .await
        .map_err(db)?
        .rows_affected();
    check(
        n as usize == p.sites.len() + p.groups.len() + p.lines.len() + p.quotes.len(),
        "image_count",
    )
}

const IMAGES: &str = include_str!("images.sql");
async fn verify(conn: &mut PgConnection, batch: &str) -> Result<()> {
    let mismatch:bool=sqlx::query_scalar(&format!("WITH current_images AS ({IMAGES}) SELECT EXISTS(SELECT * FROM catalog_apw_created WHERE batch=$1 EXCEPT SELECT * FROM current_images) OR EXISTS(SELECT FROM catalog_apw_receipts r LEFT JOIN catalog_apw_facts f USING(batch,kind,ordinal) WHERE r.batch=$1 AND r.digest IS DISTINCT FROM encode(sha256(convert_to(f.data::text,'UTF8')),'hex')) OR EXISTS(SELECT FROM catalog_apw_batches b CROSS JOIN LATERAL jsonb_each_text(b.counts) c WHERE b.batch=$1 AND c.value::bigint<>(SELECT count(*) FROM catalog_apw_receipts r WHERE r.batch=b.batch AND r.kind=c.key))"))
        .bind(batch).fetch_one(conn).await.map_err(db)?;
    check(!mismatch, "changed_after_import")
}

async fn rollback(
    conn: &mut PgConnection,
    owner: (i64, i64),
    batch: &str,
    approval: Option<&String>,
) -> Result<Value> {
    let counts:Value=sqlx::query_scalar("SELECT counts FROM catalog_apw_batches b WHERE batch=$1 AND actor_id=$2 AND instance_id=$3 AND NOT EXISTS(SELECT FROM catalog_apw_rollbacks WHERE batch=b.batch)")
        .bind(batch).bind(owner.0).bind(owner.1).fetch_optional(&mut *conn).await.map_err(db)?.ok_or("batch_not_active")?;
    if approval.is_some() {
        sqlx::raw_sql("LOCK TABLE catalog_site_icons,catalog_publication_sources,catalog_publication_source_history,intake_execution_items,intake_executions,quality_model_test_authorities,ops_knowledge_agent_authorities,ops_knowledge_entries,ops_knowledge_grants IN SHARE MODE").execute(&mut *conn).await.map_err(db)?;
    }
    verify(conn, batch).await?;
    let used: bool = sqlx::query_scalar(include_str!("used.sql"))
        .bind(batch)
        .fetch_one(&mut *conn)
        .await
        .map_err(db)?;
    check(!used, "batch_in_use")?;
    let plan = proof("rollback", batch, owner, &counts);
    if let Some(expected) = approval {
        check(*expected == plan, "stale_plan")?;
        for statement in [
            "DELETE FROM catalog_account_groups WHERE account_id IN (SELECT id FROM catalog_upstream_accounts WHERE apw_batch=$1) AND group_id IN (SELECT target_id FROM catalog_apw_created WHERE batch=$1 AND kind='grp')",
            "DELETE FROM catalog_upstream_accounts WHERE apw_batch=$1 AND version=1",
            "UPDATE catalog_lines SET current_quote_id=NULL WHERE current_quote_id IN (SELECT target_id FROM catalog_apw_created WHERE batch=$1 AND kind='quote') AND id IN (SELECT target_id FROM catalog_apw_created WHERE batch=$1 AND kind='line')",
            "DELETE FROM catalog_quotes WHERE id IN (SELECT target_id FROM catalog_apw_created WHERE batch=$1 AND kind='quote')",
            "DELETE FROM catalog_lines WHERE id IN (SELECT target_id FROM catalog_apw_created WHERE batch=$1 AND kind='line')",
            "DELETE FROM catalog_group_tags WHERE group_id IN (SELECT target_id FROM catalog_apw_created WHERE batch=$1 AND kind='grp')",
            "DELETE FROM catalog_groups WHERE id IN (SELECT target_id FROM catalog_apw_created WHERE batch=$1 AND kind='grp')",
            "DELETE FROM catalog_identities WHERE site_id IN (SELECT target_id FROM catalog_apw_created WHERE batch=$1 AND kind='site')",
            "DELETE FROM catalog_sites WHERE id IN (SELECT target_id FROM catalog_apw_created WHERE batch=$1 AND kind='site')",
            "DELETE FROM catalog_apw_facts WHERE batch=$1",
        ] {
            sqlx::query(statement)
                .bind(batch)
                .execute(&mut *conn)
                .await
                .map_err(db)?;
        }
        sqlx::query("INSERT INTO catalog_apw_rollbacks(batch,actor_id,instance_id,plan) VALUES($1,$2,$3,$4)").bind(batch).bind(owner.0).bind(owner.1).bind(&plan).execute(conn).await.map_err(db)?;
    }
    Ok(
        json!({"status":if approval.is_some(){"rolled_back"}else{"rollback_preview"},"batch":batch,"plan":plan,"counts":counts}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn approval_is_bound_to_action_scope_snapshot_and_target() {
        let initial = proof("apply", "a", (1, 2), &json!(1));
        for other in [
            proof("rollback", "a", (1, 2), &json!(1)),
            proof("apply", "b", (1, 2), &json!(1)),
            proof("apply", "a", (1, 3), &json!(1)),
            proof("apply", "a", (1, 2), &json!(2)),
        ] {
            assert_ne!(initial, other);
        }
    }

    #[cfg(feature = "postgres-integration")]
    #[sqlx::test(migrations = "../../migrations")]
    async fn atomic_import_replay_and_edited_rollback(pool: sqlx::PgPool) {
        let mut conn = pool.acquire().await.unwrap();
        // Dedicated test database. The personal-scope migration is delivered separately.
        sqlx::raw_sql("CREATE TEMP TABLE access_personal_scope(actor_id bigint,instance_id bigint);
            INSERT INTO access_users(login,password_hash,role) VALUES('apw_test','disabled','administrator');
            INSERT INTO access_instances(display_name) VALUES('test');").execute(&mut *conn).await.unwrap();
        assert_eq!(scope(&mut conn).await, Err("personal_scope"));
        sqlx::raw_sql("INSERT INTO access_personal_scope SELECT u.id,i.id FROM access_users u CROSS JOIN access_instances i;").execute(&mut *conn).await.unwrap();
        let owner = scope(&mut conn).await.unwrap();
        let bytes = super::super::tests::sample().to_string();
        let batch = hash(bytes.as_bytes());
        let s = parse(bytes.as_bytes()).unwrap();
        let preview = import(&mut conn, owner, &batch, &s, None).await.unwrap();
        let plan = preview["plan"].as_str().unwrap().to_string();
        let mut tx = conn.begin().await.unwrap();
        assert_eq!(
            import(&mut tx, owner, &batch, &s, Some(&plan))
                .await
                .unwrap()["status"],
            "applied"
        );
        tx.rollback().await.unwrap();
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM catalog_apw_facts")
                .fetch_one(&mut *conn)
                .await
                .unwrap(),
            0
        );
        let mut tx = conn.begin().await.unwrap();
        import(&mut tx, owner, &batch, &s, Some(&plan))
            .await
            .unwrap();
        assert_eq!(
            import(&mut tx, owner, &batch, &s, Some(&plan))
                .await
                .unwrap()["status"],
            "already_applied"
        );
        let undo = rollback(&mut tx, owner, &batch, None).await.unwrap()["plan"]
            .as_str()
            .unwrap()
            .to_string();
        let mut edit = tx.begin().await.unwrap();
        sqlx::query("UPDATE catalog_groups SET name='manual'")
            .execute(&mut *edit)
            .await
            .unwrap();
        assert_eq!(
            rollback(&mut edit, owner, &batch, Some(&undo)).await,
            Err("changed_after_import")
        );
        edit.rollback().await.unwrap();
        rollback(&mut tx, owner, &batch, Some(&undo)).await.unwrap();
        assert_eq!(
            import(&mut tx, owner, &batch, &s, Some(&plan)).await,
            Err("snapshot_conflict")
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM catalog_sites")
                .fetch_one(&mut *tx)
                .await
                .unwrap(),
            0
        );
        sqlx::query("INSERT INTO access_personal_scope SELECT * FROM access_personal_scope")
            .execute(&mut *tx)
            .await
            .unwrap();
        assert_eq!(scope(&mut tx).await, Err("personal_scope"));
        tx.rollback().await.unwrap();
    }
}
