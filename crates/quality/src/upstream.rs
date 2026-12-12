use std::{future::Future, net::IpAddr, time::Duration};

use reqwest::{Client, StatusCode, header};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;
use zeroize::Zeroizing;

use crate::{
    ArtifactAdapters, CheckKind, EvidenceSource, ImageAdapter, ModelBinding, OutputMode,
    OutputPerformance, Reason,
    artifacts::{StaticRaster, decode_raster},
    digest,
    output_stream::{Events, StreamOutput, Usage, elapsed_ms, performance, upstream_error},
};

/// 由已授权注册表与后续目的限定密钥端口实现；不能直接暴露为浏览器 DTO。
/// 实现须先结束数据库事务，再返回这份短生命周期授权快照。
pub trait AuthorizedTargetPort: Sync {
    fn authorize(
        &self,
        binding: &ModelBinding,
    ) -> impl Future<Output = Result<AuthorizedTarget, Reason>> + Send;

    /// 当前受信登记的指纹费用口径；默认缺失，不得从用户DTO推导。
    fn fingerprint_budget(
        &self,
        _binding: &ModelBinding,
    ) -> Option<crate::FingerprintRequestBudget> {
        None
    }

    /// 持久排程器在发送前提交操作键和预算；拒绝后不得发请求。
    fn before_request(
        &self,
        _binding: &ModelBinding,
        _sample_key: &str,
    ) -> impl Future<Output = Result<(), Reason>> + Send {
        async { Ok(()) }
    }
}

/// 故意不实现 Debug / Serialize / Clone，避免凭据进入日志和证据。
pub struct AuthorizedTarget {
    pub(crate) binding: ModelBinding,
    pub(crate) registered_base: Url,
    endpoint: Url,
    image_endpoint: Url,
    key: Zeroizing<String>,
    pub(crate) text_capable: bool,
    pub(crate) html_capable: bool,
    pub(crate) image_capable: bool,
    pub(crate) source: EvidenceSource,
    pub(crate) adapters: ArtifactAdapters,
    chat_stream_usage: Option<bool>,
    chat_stream_logprobs: bool,
}

impl AuthorizedTarget {
    pub fn source(&self) -> EvidenceSource {
        self.source
    }
    /// 只能由授权端口在精确映射快照上启用已登记的协议适配器。
    pub fn with_artifact_adapters(mut self, adapters: ArtifactAdapters) -> Result<Self, Reason> {
        if (adapters.html.is_some() && (!self.text_capable || !self.html_capable))
            || (adapters.image.is_some() && !self.image_capable)
        {
            return Err(Reason::InvalidConfiguration);
        }
        self.adapters = adapters;
        Ok(self)
    }

    pub fn with_chat_streaming(
        mut self,
        request_usage: bool,
        logprobs: bool,
    ) -> Result<Self, Reason> {
        if !self.text_capable {
            return Err(Reason::InvalidConfiguration);
        }
        self.chat_stream_usage = Some(request_usage);
        self.chat_stream_logprobs = logprobs;
        Ok(self)
    }
    /// 仅供运营预登记的受信端口调用，参数不来自前端请求。
    pub fn registered_https(
        binding: ModelBinding,
        base: &str,
        key: String,
        capabilities: Capabilities,
    ) -> Result<Self, Reason> {
        Self::new(binding, base, key, capabilities, false)
    }

    /// CI 回环协议夹具明确标记来源，不能产生实测入库资格。
    pub fn protocol_fixture(
        binding: ModelBinding,
        base: &str,
        key: String,
        capabilities: Capabilities,
    ) -> Result<Self, Reason> {
        Self::new(binding, base, key, capabilities, true)
    }

    fn new(
        binding: ModelBinding,
        base: &str,
        key: String,
        capabilities: Capabilities,
        fixture: bool,
    ) -> Result<Self, Reason> {
        let key = Zeroizing::new(key);
        let mut endpoint = Url::parse(base).map_err(|_| Reason::AuthorizationDenied)?;
        let loopback = endpoint
            .host_str()
            .and_then(|host| host.trim_matches(['[', ']']).parse::<IpAddr>().ok())
            .is_some_and(|ip| ip.is_loopback());
        if !binding.valid()
            || endpoint.host_str().is_none()
            || !endpoint.username().is_empty()
            || endpoint
                .as_str()
                .split('/')
                .nth(2)
                .is_some_and(|authority| authority.contains('@'))
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
            || (fixture && (!loopback || endpoint.scheme() != "http"))
            || (!fixture && endpoint.scheme() != "https")
        {
            return Err(Reason::AuthorizationDenied);
        }
        if key.is_empty()
            || key.len() > 4096
            || key.bytes().any(|byte| !(0x21..=0x7e).contains(&byte))
        {
            return Err(Reason::CredentialUnavailable);
        }
        let registered_base = endpoint.clone();
        let base_path = endpoint.path().trim_end_matches('/');
        let path = format!("{base_path}/chat/completions");
        let mut image_endpoint = endpoint.clone();
        image_endpoint.set_path(&format!("{base_path}/images/generations"));
        endpoint.set_path(&path);
        Ok(Self {
            binding,
            registered_base,
            endpoint,
            image_endpoint,
            key,
            text_capable: capabilities.text,
            html_capable: capabilities.html_drawing,
            image_capable: capabilities.image_generation,
            source: if fixture {
                EvidenceSource::ProtocolFixture
            } else {
                EvidenceSource::AuthorizedTrial
            },
            adapters: ArtifactAdapters::default(),
            chat_stream_usage: None,
            chat_stream_logprobs: false,
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Capabilities {
    pub text: bool,
    pub html_drawing: bool,
    pub image_generation: bool,
}

pub(crate) struct Reply {
    pub text: Zeroizing<String>,
    pub digest: String,
    pub status: u16,
    pub cached_tokens: Option<u64>,
    pub prompt_tokens: Option<u64>,
    pub image: Option<StaticRaster>,
    pub incomplete: bool,
    pub output_performance: Option<OutputPerformance>,
}

pub(crate) struct RequestFailure {
    pub reason: Reason,
    pub status: Option<u16>,
}

pub(crate) fn client_builder() -> reqwest::ClientBuilder {
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .pool_max_idle_per_host(0)
        .retry(reqwest::retry::never())
}

pub(crate) fn client() -> Result<Client, Reason> {
    client_builder().build().map_err(|_| Reason::RequestError)
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn request(
    client: &Client,
    target: &AuthorizedTarget,
    kind: CheckKind,
    prompt: &str,
    deadline: std::time::Instant,
    max_bytes: usize,
    fingerprint_output_tokens: Option<u32>,
    mut on_attempt: impl FnMut(),
) -> Result<Reply, RequestFailure> {
    // 禁止在此打印 reqwest 错误、URL、headers 或 body，错误只映射为封闭原因码。
    if std::time::Instant::now() >= deadline {
        return Err(RequestFailure {
            reason: Reason::Timeout,
            status: None,
        });
    }
    let failure = |reason, status| RequestFailure { reason, status };
    let authorization_text = Zeroizing::new(format!("Bearer {}", *target.key));
    let mut authorization = header::HeaderValue::from_str(&authorization_text)
        .map_err(|_| failure(Reason::CredentialUnavailable, None))?;
    authorization.set_sensitive(true);
    let operation = async {
        let is_image = kind == CheckKind::ImageGeneration;
        let mut payload = if is_image {
            json!({
                "model": target.binding.request_model,
                "prompt": prompt,
                "n": 1,
                "size": "1024x1024",
                "output_format": "png"
            })
        } else {
            json!({
                "model": target.binding.request_model,
                "messages": [{"role":"user", "content":prompt}],
                "temperature": 0,
                "stream": target.chat_stream_usage.is_some(),
                "max_tokens": if kind == CheckKind::ModelAuthenticity { fingerprint_output_tokens.ok_or_else(|| failure(Reason::CheckNotConfigured,None))? } else if kind == CheckKind::HtmlDrawing { 2048 } else { 64 }
            })
        };
        if is_image {
            if matches!(
                target.adapters.image,
                Some(ImageAdapter::ImagesGenerateBase64PngStreamV1)
            ) {
                payload["stream"] = json!(true);
                payload["partial_images"] = json!(1);
            }
        } else {
            if target.chat_stream_usage == Some(true) {
                payload["stream_options"] = json!({"include_usage": true});
            }
            if target.chat_stream_logprobs {
                payload["logprobs"] = json!(true);
            }
        }
        let body = serde_json::to_vec(&payload).map_err(|_| failure(Reason::RequestError, None))?;
        let request = client
            .post(if kind == CheckKind::ImageGeneration {
                target.image_endpoint.clone()
            } else {
                target.endpoint.clone()
            })
            .header(header::AUTHORIZATION, authorization)
            .header(header::CONTENT_TYPE, "application/json")
            .body(body)
            .build()
            .map_err(|_| failure(Reason::RequestError, None))?;
        if std::time::Instant::now() >= deadline {
            return Err(failure(Reason::Timeout, None));
        }
        // 到这里请求已完成本地校验与构建，接下来交给 HTTP 客户端发送。
        on_attempt();
        let started = std::time::Instant::now();
        let mut response = client
            .execute(request)
            .await
            .map_err(|_| failure(Reason::RequestError, None))?;
        let status = response.status();
        if !status.is_success() {
            return Err(failure(
                match status {
                    StatusCode::UNAUTHORIZED => Reason::TokenRejected,
                    StatusCode::FORBIDDEN => Reason::Forbidden,
                    StatusCode::TOO_MANY_REQUESTS => Reason::RateLimited,
                    StatusCode::NOT_FOUND => Reason::ModelMissing,
                    StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED => {
                        Reason::UnsupportedProtocol
                    }
                    _ => Reason::UpstreamError,
                },
                Some(status.as_u16()),
            ));
        }
        if response
            .content_length()
            .is_some_and(|n| n > max_bytes as u64)
        {
            return Err(failure(Reason::ResponseTooLarge, Some(status.as_u16())));
        }
        let streaming = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("text/event-stream"));
        if streaming && !payload["stream"].as_bool().unwrap_or(false) {
            return Err(failure(Reason::UnsupportedProtocol, Some(status.as_u16())));
        }
        let mut stream = streaming.then(|| {
            (
                Events::default(),
                StreamOutput::new(is_image, target.chat_stream_logprobs, deadline),
            )
        });
        let mut bytes = Zeroizing::new(Vec::new());
        let mut received_bytes = 0;
        let mut stream_digest = Sha256::new();
        let mut done_ms = None;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| failure(Reason::RequestError, Some(status.as_u16())))?
        {
            let arrived = elapsed_ms(started);
            if chunk.len() > max_bytes.saturating_sub(received_bytes) {
                return Err(failure(Reason::ResponseTooLarge, Some(status.as_u16())));
            }
            received_bytes += chunk.len();
            if let Some((events, output)) = &mut stream {
                stream_digest.update(&chunk);
                events
                    .push(&chunk, arrived, output)
                    .map_err(|reason| failure(reason, Some(status.as_u16())))?;
                if output.done {
                    done_ms = Some(arrived);
                    break;
                }
            } else {
                bytes.extend_from_slice(&chunk);
            }
        }
        let duration_ms = done_ms.unwrap_or_else(|| elapsed_ms(started));
        if let Some((events, output)) = stream {
            if !output.done && events.pending() {
                return Err(failure(Reason::IncompleteResponse, Some(status.as_u16())));
            }
            return output
                .finish(
                    kind,
                    duration_ms,
                    format!("{:x}", stream_digest.finalize()),
                    status.as_u16(),
                )
                .map_err(|reason| failure(reason, Some(status.as_u16())));
        }
        let data: Value = serde_json::from_slice(&bytes)
            .map_err(|_| failure(Reason::UnsupportedProtocol, Some(status.as_u16())))?;
        if let Some(reason) = upstream_error(&data) {
            return Err(failure(reason, Some(status.as_u16())));
        }
        let usage = Usage::from_value(&data["usage"], is_image);
        if is_image {
            let images = data["data"]
                .as_array()
                .filter(|images| images.len() == 1)
                .ok_or_else(|| failure(Reason::IncompleteResponse, Some(status.as_u16())))?;
            // 绝不从 URL 取第二份资源；URL 与 b64 并存也拒绝。
            if !images[0]["url"].is_null() {
                return Err(failure(Reason::UnsupportedProtocol, Some(status.as_u16())));
            }
            let encoded = images[0]["b64_json"]
                .as_str()
                .ok_or_else(|| failure(Reason::IncompleteResponse, Some(status.as_u16())))?;
            let image = decode_raster(encoded, deadline)
                .map_err(|reason| failure(reason, Some(status.as_u16())))?;
            let mut performance = performance(OutputMode::ImageFinal, duration_ms, &usage);
            performance.final_image_ms = Some(duration_ms);
            return Ok(Reply {
                text: Zeroizing::new(String::new()),
                digest: digest(&bytes),
                status: status.as_u16(),
                cached_tokens: None,
                prompt_tokens: None,
                image: Some(image),
                incomplete: false,
                output_performance: Some(performance),
            });
        }
        let choices = data["choices"]
            .as_array()
            .filter(|choices| choices.len() == 1)
            .ok_or_else(|| failure(Reason::IncompleteResponse, Some(status.as_u16())))?;
        let choice = &choices[0];
        let text = choice["message"]["content"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| failure(Reason::IncompleteResponse, Some(status.as_u16())))?;
        let incomplete =
            choice["finish_reason"] != "stop" || !choice["message"]["refusal"].is_null();
        if incomplete && kind != CheckKind::HtmlDrawing {
            return Err(failure(Reason::IncompleteResponse, Some(status.as_u16())));
        }
        Ok(Reply {
            text: Zeroizing::new(text.to_owned()),
            digest: digest(&bytes),
            status: status.as_u16(),
            cached_tokens: usage.cached_tokens,
            prompt_tokens: usage.prompt_tokens,
            image: None,
            incomplete,
            output_performance: (!incomplete)
                .then(|| performance(OutputMode::TextFinal, duration_ms, &usage)),
        })
    };
    tokio::time::timeout_at(deadline.into(), operation)
        .await
        .map_err(|_| failure(Reason::Timeout, None))?
}
