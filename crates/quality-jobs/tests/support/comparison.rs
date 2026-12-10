//! 仅隔离 PostgreSQL 的授权、精确登记和分页合同测试；没有执行器或 HTTP 出站。
use super::*;
use api_manger_quality_jobs::comparison::ComparisonQuery;

fn comparison_query() -> ComparisonQuery {
    serde_json::from_value(json!({
        "plan_version":1,"model":"canonical-compare","check_kind":"availability",
        "source":"protocol_fixture","from":Utc::now()-chrono::Duration::minutes(1),
        "until":Utc::now()+chrono::Duration::minutes(1),"timezone":"UTC",
        "executor_version":"fixture-v1","check_version":"1","sample_bank_version":"bank-v1",
        "mapping_version":"mapping-v1","channel_id":"site","limit":1
    }))
    .unwrap()
}

#[tokio::test]
async fn bounded_comparison_rechecks_permissions_even_for_empty_page_and_wrong_channel() {
    let f = Fixture::new().await;
    let snapshot = f.line("compare").await;
    let operation = f.enqueue("comparison", one(&["compare"])).await;
    let job = job_id(&operation, 0);
    let mut ids = Vec::new();
    for round in 1..=3 {
        let mut evidence = json!({"binding":snapshot.binding,"source":"protocol_fixture",
            "executor_version":"fixture-v1","plan_key":"comparison","plan_version":"1","round":round,
            "debug":"never-expose","checks":[{"kind":"availability","check_version":"1",
                "sample_bank_version":if round==3 {"incompatible"} else {"bank-v1"},
                "outcome":if round==1 {"passed"} else {"failed"},"reason":"measured",
                "statistics":{"attempted":1},"samples":[{"sample_id":format!("sample-{round}"),
                    "request_attempted":true,"outcome":if round==1 {"passed"} else {"failed"},
                    "request_started_at_ms":100,"request_ended_at_ms":100,"latency_ms":0,"http_status":200}]}]});
        if round == 1 {
            evidence["checks"][0]["samples"][0]["output_performance"] = json!({
                "version":1,"mode":"text_stream","output_token_source":"completion_tokens",
                "output_tokens":4,"request_duration_ms":50,"first_text_ms":0,"last_text_ms":40,
                "first_preview_ms":null,"final_image_ms":null,
                "post_first_output_tokens":2,"unexpected_response":"never-expose"
            });
        }
        let id: i64 = sqlx::query_scalar("INSERT INTO quality_rounds(job_id,round,fence,source,outcome,evidence,snapshot) VALUES($1,$2,1,'protocol_fixture','passed',$3,$4) RETURNING id")
            .bind(&job).bind(round).bind(evidence).bind(json!(snapshot)).fetch_one(&f.pool).await.unwrap();
        ids.push(id);
    }
    // 未登记的伪造快照不能借相同模型/显示名进入任何统计。
    let mut forged = snapshot.clone();
    forged.site_id = "forged".into();
    history_round(&f, &job, 4, &forged).await;
    let mut q = comparison_query();
    let first = f
        .admin
        .channel_comparison("comparison", q.clone())
        .await
        .unwrap();
    assert_public_projection(&first);
    assert!(!first.to_string().contains("never-expose"));
    assert_eq!(first["coverage"]["candidate_rounds"], 4);
    assert_eq!(first["coverage"]["excluded"]["invalid_identity"], 1);
    assert_eq!(first["coverage"]["excluded"]["other_version"], 1);
    assert_eq!(first["channels"][0]["summary"]["completed"], 2);
    assert_eq!(first["channels"][0]["summary"]["pass_rate"], 0.5);
    let summary = &first["channels"][0]["summary"]["output_speed"];
    assert_eq!(
        summary["buckets"][0]["request"],
        json!({"samples":1,"tokens":4,"duration_ms":50})
    );
    assert_eq!(summary["excluded"]["failed"], 1);
    let stored_sample = &first["evidence"]["items"][0]["evidence"]["checks"][0]["samples"][0];
    assert_eq!(stored_sample["sample_id"], "sample-1");
    assert_eq!(stored_sample["output_performance"]["first_text_ms"], 0);
    assert_eq!(
        stored_sample["output_performance"]["post_first_output_tokens"],
        2
    );
    assert_eq!(first["evidence"]["next_after"], ids[0]);
    q.after = Some(ids[0]);
    let second = f
        .admin
        .channel_comparison("comparison", q.clone())
        .await
        .unwrap();
    assert_eq!(second["channels"], first["channels"]);
    assert_eq!(second["groups"], first["groups"]);
    assert_eq!(second["evidence"]["items"][0]["id"], ids[1]);
    assert_eq!(second["evidence"]["has_more"], false);
    // 已授权证据的目录归属漂移只能归入未知，不挂到同名的新分组。
    sqlx::raw_sql("INSERT INTO catalog_groups(id,site_id,upstream_key,name) VALUES('moved','site','moved','合成分组'); UPDATE catalog_lines SET group_id='moved' WHERE id='compare'")
        .execute(&f.pool).await.unwrap();
    q.channel_id = None;
    q.unknown_channel = true;
    q.after = None;
    let unknown = f
        .admin
        .channel_comparison("comparison", q.clone())
        .await
        .unwrap();
    assert!(unknown["channels"][0]["channel_id"].is_null());
    assert!(unknown["groups"][0]["group_id"].is_null());
    assert_eq!(unknown["evidence"]["total"], 2);
    sqlx::query(
        "DELETE FROM access_grants WHERE actor_id=$1 AND instance_id=$2 AND permission='read'",
    )
    .bind(f.actor)
    .bind(f.instance)
    .execute(&f.pool)
    .await
    .unwrap();
    for channel in ["site", "nonexistent", "合成站点"] {
        q.channel_id = Some(channel.into());
        q.unknown_channel = false;
        q.after = Some(i64::MAX);
        q.source = Source::Simulation;
        assert_eq!(
            f.admin.channel_comparison("comparison", q.clone()).await,
            Err(Error::Forbidden)
        );
    }
    f.cleanup().await;
}
