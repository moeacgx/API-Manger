//! 精确资料路由独立 Cookie 门禁，不经过测试 Bearer 或提前活动续期分支。
mod manual_create;
use super::*;
use api_manger_catalog::{MetadataIcon, MetadataKind};
use axum::{
    extract::rejection::JsonRejection,
    http::{Method, header},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    expected_version: i64,
    display_name: String,
    #[serde(default, deserialize_with = "present_icon")]
    icon: Option<IconInput>,
}

fn present_icon<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<IconInput>, D::Error> {
    IconInput::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
enum IconInput {
    Automatic {},
    Custom {
        media_type: String,
        content_base64: String,
    },
}

pub(super) fn routes(state: AppState) -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/catalog/sites/{id}/metadata",
            get(read_site).put(write_site),
        )
        .route(
            "/api/v1/catalog/groups/{id}/metadata",
            get(read_group).put(write_group),
        )
        .route(
            "/api/v1/catalog/lines/{id}/metadata",
            get(read_line).put(write_line),
        )
        .layer(DefaultBodyLimit::max(393_216))
        .merge(manual_create::routes())
        .route_layer(middleware::from_fn_with_state(
            state,
            require_metadata_admin,
        ))
}

async fn require_metadata_admin(
    State(mut state): State<AppState>,
    headers: HeaderMap,
    mut request: axum::extract::Request,
    next: Next,
) -> Response {
    let read = matches!(*request.method(), Method::GET | Method::HEAD);
    let result: Result<_, Error> = async {
        let token = state.auth.session(&headers).map_err(|e| Error::from(e.0))?;
        let identity = api_manger_access::authorization::RequestIdentity::from_cookie(&token)?;
        if read {
            state.auth.check_read_origin(&headers)
        } else {
            state
                .auth
                .check_origin(&headers)
                .and_then(|()| state.auth.check_read_origin(&headers))
        }
        .map_err(|e| Error::from(e.0))?;
        // 即使处理器解析失败，也不允许门禁先行续期。
        let mut tx = state.pool.begin().await?;
        sqlx::query("SET LOCAL lock_timeout='2s'")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL statement_timeout='5s'")
            .execute(&mut *tx)
            .await?;
        if identity.lock(&mut tx).await?.role != api_manger_access::Role::Administrator {
            return Err(Error::Forbidden);
        }
        tx.commit().await?;
        Ok(identity)
    }
    .await;
    let mut response = match result {
        Err(error) => HttpError(error).into_response(),
        Ok(identity) => {
            state.catalog = Catalog::authorized(state.pool.clone(), identity);
            request.extensions_mut().insert(state);
            next.run(request).await
        }
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

async fn write(
    state: AppState,
    id: String,
    kind: MetadataKind,
    body: Result<Json<Input>, JsonRejection>,
) -> Result<Json<api_manger_catalog::Metadata>, HttpError> {
    let Json(input) = body.map_err(|_| HttpError(Error::Invalid))?;
    if kind != MetadataKind::Site && input.icon.is_some() {
        return Err(Error::Invalid.into());
    }
    api_manger_catalog::metadata_name(&input.display_name)?;
    if !(1..=api_manger_catalog::MAX_METADATA_VERSION).contains(&input.expected_version) {
        return Err(Error::Invalid.into());
    }
    let icon = match input.icon {
        None => MetadataIcon::Preserve,
        Some(IconInput::Automatic {}) => MetadataIcon::Automatic,
        Some(IconInput::Custom {
            media_type,
            content_base64,
        }) => {
            let (bytes, width, height) =
                api_manger_discovery::fetch::decode_uploaded_icon(&content_base64, &media_type)
                    .map_err(|_| HttpError(Error::Invalid))?;
            MetadataIcon::Custom {
                bytes,
                width,
                height,
            }
        }
    };
    Ok(Json(
        state
            .catalog
            .update_metadata(kind, &id, input.expected_version, &input.display_name, icon)
            .await?,
    ))
}

macro_rules! handlers {
    ($read:ident,$write:ident,$kind:ident) => {
        async fn $read(
            Extension(state): Extension<AppState>,
            Path(id): Path<String>,
        ) -> Result<Json<api_manger_catalog::Metadata>, HttpError> {
            Ok(Json(
                state.catalog.metadata(MetadataKind::$kind, &id).await?,
            ))
        }
        async fn $write(
            Extension(state): Extension<AppState>,
            Path(id): Path<String>,
            body: Result<Json<Input>, JsonRejection>,
        ) -> Result<Json<api_manger_catalog::Metadata>, HttpError> {
            write(state, id, MetadataKind::$kind, body).await
        }
    };
}
handlers!(read_site, write_site, Site);
handlers!(read_group, write_group, Group);
handlers!(read_line, write_line, Line);

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::to_bytes, http::Request};
    use tower::ServiceExt;

    #[tokio::test]
    async fn metadata_bearer_fixture_cannot_bypass_cookie() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy_with(sqlx::postgres::PgConnectOptions::new());
        let app = router_with_admin(pool, Some("fixture-only".into()));
        for kind in ["sites", "groups", "lines"] {
            for method in ["GET", "PUT"] {
                let response = app
                    .clone()
                    .oneshot(
                        Request::builder()
                            .method(method)
                            .uri(format!("/api/v1/catalog/{kind}/stable/metadata"))
                            .header("authorization", "Bearer fixture-only")
                            .header("origin", "https://localhost")
                            .header("content-type", "application/json")
                            .body(Body::from(
                                r#"{"expected_version":1,"display_name":"无权"}"#,
                            ))
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
                let value: serde_json::Value =
                    serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap())
                        .unwrap();
                assert_eq!(value["error"]["code"], "unauthenticated");
            }
        }
    }
    #[tokio::test]
    async fn manual_create_bearer_fixture_cannot_bypass_cookie() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy_with(sqlx::postgres::PgConnectOptions::new());
        let app = router_with_admin(pool, Some("fixture-only".into()));
        for path in [
            "/api/v1/catalog/sites/stable/groups/manual",
            "/api/v1/catalog/groups/stable/lines/manual",
        ] {
            let response = app.clone().oneshot(Request::builder().method("POST").uri(path)
                .header("authorization", "Bearer fixture-only")
                .header("origin", "https://localhost")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"expected_parent_version":1,"stable_key":"vendor/model-v2","display_name":"model"}"#)).unwrap()).await.unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            assert_eq!(response.headers()["cache-control"], "no-store");
        }
    }
    #[test]
    fn metadata_dto_rejects_unknown_fields_null_and_invalid_icon_shapes() {
        for body in [
            r#"{"expected_version":1,"display_name":"站","other":true}"#,
            r#"{"expected_version":1,"display_name":"站","icon":null}"#,
            r#"{"expected_version":1,"display_name":"站","icon":{"mode":"automatic","url":"https://example.invalid"}}"#,
            r#"{"expected_version":1,"display_name":"站","icon":{"mode":"custom","media_type":"image/png","content_base64":"AA==","extra":0}}"#,
            r#"{"expected_version":1.5,"display_name":"站"}"#,
        ] {
            assert!(serde_json::from_str::<Input>(body).is_err(), "{body}");
        }
        assert!(
            serde_json::from_str::<Input>(r#"{"expected_version":1,"display_name":"站"}"#).is_ok()
        );
    }
}
