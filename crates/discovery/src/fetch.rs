//! 服务端组合合同：运维登记 -> 固定目的地采集 -> 原有导入事务。
//! 这里没有 URL 请求 DTO、页面扫描、账号、重试、自动调度或自动发现授权。
use crate::{
    Acquisition, Discovery, ImportReceipt, ImportRequest, Item, NewApiPricing, Record,
    SourceConfig, SourceKind, Status,
};
use api_manger_catalog::{
    Error,
    domain::{valid_key, valid_name},
};
use chrono::Utc;
use image::{ImageFormat, ImageReader, Limits};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    future::Future,
    io::Cursor,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::Semaphore;
use url::Url;

const MAX_SOURCES: usize = 32;
const MAX_JSON: usize = 1_048_576;
const MAX_ICON: usize = 262_144;
const MAX_PIXELS: u64 = 512 * 512;
const SESSION_TIME: Duration = Duration::from_secs(15);
const REQUEST_TIME: Duration = Duration::from_secs(5);

/// 没有确认许可与导出合同的提供方永不获得默认出网路径。
#[derive(Debug, Serialize)]
pub struct ProviderCapability {
    pub kind: SourceKind,
    pub official_origin: &'static str,
    pub evidence_url: &'static str,
    pub capability: &'static str,
    pub network_collectable: bool,
}

pub fn provider_capabilities() -> [ProviderCapability; 2] {
    [
        ProviderCapability {
            kind: SourceKind::PriceAi,
            official_origin: "https://priceai.cc",
            evidence_url: "https://github.com/dimthink/PriceAI/blob/6fd41703cede991046cc52ab285b3cc828f41dad/DATA_LICENSE.md",
            capability: "公开报价报表；生产数据与品牌资产复用需另行许可，仅接受获准结构化导入",
            network_collectable: false,
        },
        ProviderCapability {
            kind: SourceKind::Veridrop,
            official_origin: "https://veridrop.org",
            evidence_url: "https://github.com/canarybyte/veridrop/blob/ef4c075d7174814a1c957bc2e1db33e1f8283a00/README.md",
            capability: "README 文档列出的公开榜单 /leaderboard；未确认获准采集 feed，检测端点和模型不是在售声明或访问授权",
            network_collectable: false,
        },
    ]
}

/// 只从可信部署代码构造。不能反序列化，也不接受浏览器提交的 URL。
/// 许可必须覆盖定价读取；图标需另行提供复用依据，None 时完全不请求。
pub struct OriginalSiteGrant {
    config: SourceConfig,
    stable_id: String,
    name: String,
    origin: Url,
    documentation_reference: String,
    icon_path: Option<String>,
    icon_permission_reference: Option<String>,
}

impl OriginalSiteGrant {
    pub fn new(
        config: SourceConfig,
        stable_id: String,
        name: String,
        origin: &str,
        documentation_reference: String,
    ) -> Result<Self, Failure> {
        config.validate().map_err(|_| Failure::Configuration)?;
        if config.kind != SourceKind::OriginalNewApi
            || stable_id.trim().is_empty()
            || stable_id.len() > 500
            || !valid_name(&name)
            || !reference_valid(&documentation_reference)
        {
            return Err(Failure::Configuration);
        }
        let origin = exact_origin(origin)?;
        Ok(Self {
            config,
            stable_id,
            name,
            origin,
            documentation_reference,
            icon_path: None,
            icon_permission_reference: None,
        })
    }

    /// 仅登记单个同源路径，不解析 HTML、不探测 favicon 或其他候选。
    pub fn with_icon(mut self, path: &str, permission_reference: String) -> Result<Self, Failure> {
        if !reference_valid(&permission_reference) {
            return Err(Failure::Configuration);
        }
        fixed_url(&self.origin, path)?;
        self.icon_path = Some(path.to_owned());
        self.icon_permission_reference = Some(permission_reference);
        Ok(self)
    }

    pub fn config_version(&self) -> String {
        let identity = serde_json::json!([
            self.config,
            self.stable_id,
            self.name,
            self.origin.as_str(),
            self.documentation_reference,
            self.icon_path,
            self.icon_permission_reference
        ]);
        format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&identity).unwrap_or_default())
        )
    }
}

fn reference_valid(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 200 && !value.chars().any(char::is_control)
}

fn exact_origin(input: &str) -> Result<Url, Failure> {
    let url = Url::parse(input).map_err(|_| Failure::Configuration)?;
    if input.len() > 300
        || url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
        || url.port_or_known_default() != Some(443)
    {
        return Err(Failure::Configuration);
    }
    let host = url.host_str().ok_or(Failure::Configuration)?;
    if host.ends_with('.')
        || !host.contains('.')
        || host == "localhost"
        || [
            ".localhost",
            ".local",
            ".internal",
            ".invalid",
            ".test",
            ".example",
            ".onion",
        ]
        .iter()
        .any(|suffix| host.ends_with(suffix))
        || host.parse::<IpAddr>().is_ok()
        || host.starts_with('[')
    {
        return Err(Failure::Destination);
    }
    Ok(url)
}

fn fixed_url(origin: &Url, path: &str) -> Result<Url, Failure> {
    if path.len() > 300
        || !path.starts_with('/')
        || path.starts_with("//")
        || path.contains(['?', '#', '%', '\\'])
        || path.chars().any(char::is_control)
        || path.split('/').any(|p| p == "." || p == "..")
    {
        return Err(Failure::Configuration);
    }
    let url = origin.join(path).map_err(|_| Failure::Configuration)?;
    if url.origin() != origin.origin() || url.path() != path {
        return Err(Failure::Destination);
    }
    Ok(url)
}

/// 白名单式公网范围：拒绝全部特殊 IPv4、IPv6 转换/本地/文档/保留地址。
pub fn public_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            !(a == 0
                || a == 10
                || a == 127
                || a >= 224
                || (a == 100 && (64..=127).contains(&b))
                || (a == 169 && b == 254)
                || (a == 172 && (16..=31).contains(&b))
                || (a == 192 && (b == 0 || b == 168 || (b == 88 && c == 99) || (b == 0 && c == 2)))
                || (a == 198 && (b == 18 || b == 19 || (b == 51 && c == 100)))
                || (a == 203 && b == 0 && c == 113))
        }
        IpAddr::V6(v) => {
            let s = v.segments();
            // 仅全球单播 2000::/3；再排除 IETF 特殊用途、文档和 6to4。
            (s[0] & 0xe000) == 0x2000
                && !(s[0] == 0x2001
                    && (s[1] < 0x0200 || (0x0020..=0x002f).contains(&s[1]) || s[1] == 0x0db8))
                && s[0] != 0x2002
                && !(s[0] == 0x3fff && s[1] <= 0x0fff)
        }
    }
}

/// 固定错误码，不包含远端正文、URL、网络库错误、解析器错误或密钥。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    Configuration,
    Disabled,
    MissingPermission,
    NotConfigured,
    Busy,
    Destination,
    Timeout,
    Network,
    Redirect,
    Forbidden,
    RateLimited,
    Http,
    ContentType,
    TooLarge,
    InvalidData,
    InvalidImage,
}

type IoFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, Failure>> + Send + 'a>>;
#[derive(Debug)]
struct WireResponse {
    peer: SocketAddr,
    status: u16,
    content_type: String,
    body: Vec<u8>,
}
// 私有注入接口只用于本模块合成夹具，正式构造器无法打开本机协议后门。
trait Network: Send + Sync {
    fn resolve<'a>(&'a self, host: &'a str) -> IoFuture<'a, Vec<SocketAddr>>;
    fn get<'a>(
        &'a self,
        url: &'a Url,
        addresses: &'a [SocketAddr],
        max: usize,
    ) -> IoFuture<'a, WireResponse>;
}
struct Https;
impl Network for Https {
    fn resolve<'a>(&'a self, host: &'a str) -> IoFuture<'a, Vec<SocketAddr>> {
        Box::pin(async move {
            let result = tokio::net::lookup_host((host, 443))
                .await
                .map_err(|_| Failure::Network)?;
            let mut addresses = Vec::new();
            for address in result {
                if addresses.len() >= 16 {
                    return Err(Failure::Destination);
                }
                addresses.push(address);
            }
            Ok(addresses)
        })
    }
    fn get<'a>(
        &'a self,
        url: &'a Url,
        addresses: &'a [SocketAddr],
        max: usize,
    ) -> IoFuture<'a, WireResponse> {
        Box::pin(async move {
            let client = reqwest::Client::builder()
                .https_only(true)
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                // reqwest 0.12 默认会对协议 NACK 最多重放两次；此端口预算严格一次 GET。
                .retry(reqwest::retry::never())
                .connect_timeout(Duration::from_secs(3))
                .timeout(REQUEST_TIME)
                .pool_max_idle_per_host(0)
                .referer(false)
                .resolve_to_addrs(url.host_str().ok_or(Failure::Destination)?, addresses)
                .build()
                .map_err(|_| Failure::Network)?;
            let mut response = client
                .get(url.clone())
                .header("Accept", "application/json, image/png, image/jpeg")
                .header("Accept-Encoding", "identity")
                .send()
                .await
                .map_err(|_| Failure::Network)?;
            let peer = response.remote_addr().ok_or(Failure::Destination)?;
            if !addresses.contains(&peer) || !public_address(peer.ip()) {
                return Err(Failure::Destination);
            }
            let status = response.status().as_u16();
            check_status(status)?;
            if response.headers().contains_key("content-encoding") {
                return Err(Failure::ContentType);
            }
            if response
                .content_length()
                .is_some_and(|len| len > max as u64)
            {
                return Err(Failure::TooLarge);
            }
            let content_type = response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .filter(|v| v.len() <= 100)
                .unwrap_or("")
                .to_owned();
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| Failure::Network)? {
                if chunk.len() > max.saturating_sub(body.len()) {
                    return Err(Failure::TooLarge);
                }
                body.extend_from_slice(&chunk);
            }
            Ok(WireResponse {
                peer,
                status,
                content_type,
                body,
            })
        })
    }
}

/// CI-only transport: deterministic JSON and a fixed PNG, with no DNS or sockets.
#[cfg(feature = "postgres-integration")]
struct FixtureNetwork;
#[cfg(feature = "postgres-integration")]
impl Network for FixtureNetwork {
    fn resolve<'a>(&'a self, _host: &'a str) -> IoFuture<'a, Vec<SocketAddr>> {
        Box::pin(async {
            Ok(vec![
                "93.184.216.34:443".parse().expect("fixture public address"),
            ])
        })
    }
    fn get<'a>(
        &'a self,
        url: &'a Url,
        addresses: &'a [SocketAddr],
        _max: usize,
    ) -> IoFuture<'a, WireResponse> {
        Box::pin(async move {
            let peer = *addresses.first().ok_or(Failure::Destination)?;
            let (content_type, body) = if url.path() == "/api/pricing" {
                ("application/json",br#"{"success":true,"data":[{"model_name":"fixture-model","quota_type":0,"model_price":1}],"group_ratio":{"codex":2},"group_names":{"codex":"Codex"}}"#.to_vec())
            } else {
                (
                    "image/png",
                    vec![
                        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d,
                        0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01,
                        0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00,
                        0x0b, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x60, 0x00, 0x02, 0x00,
                        0x00, 0x05, 0x00, 0x01, 0x7a, 0x5e, 0xab, 0x3f, 0x00, 0x00, 0x00, 0x00,
                        0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
                    ],
                )
            };
            Ok(WireResponse {
                peer,
                status: 200,
                content_type: content_type.into(),
                body,
            })
        })
    }
}
fn check_status(status: u16) -> Result<(), Failure> {
    match status {
        200 => Ok(()),
        300..=399 => Err(Failure::Redirect),
        401 | 403 => Err(Failure::Forbidden),
        429 => Err(Failure::RateLimited),
        _ => Err(Failure::Http),
    }
}

/// 有界可信内存缓存。引用是摘要键；最终静态资源响应由组合方持有并提供。
#[derive(Clone, Default)]
pub struct IconCache(Arc<Mutex<BTreeMap<String, Arc<[u8]>>>>);
impl IconCache {
    fn put(&self, bytes: Vec<u8>, width: u32, height: u32) -> Result<CachedIcon, Failure> {
        let digest = format!("{:x}", Sha256::digest(&bytes));
        let mut cache = self.0.lock().map_err(|_| Failure::Busy)?;
        if !cache.contains_key(&digest) && cache.len() >= 32 {
            return Err(Failure::Busy);
        }
        let size = bytes.len();
        cache.entry(digest.clone()).or_insert_with(|| bytes.into());
        Ok(CachedIcon {
            cache_reference: format!("discovery-icon:{digest}"),
            sha256: digest,
            content_type: "image/png",
            bytes: size,
            width,
            height,
        })
    }
    pub fn read(&self, reference: &str) -> Option<Arc<[u8]>> {
        let key = reference.strip_prefix("discovery-icon:")?;
        self.0.lock().ok()?.get(key).cloned()
    }
}
#[derive(Debug, Serialize)]
pub struct CachedIcon {
    pub cache_reference: String,
    pub sha256: String,
    pub content_type: &'static str,
    pub bytes: usize,
    pub width: u32,
    pub height: u32,
}
#[derive(Debug, Serialize)]
pub struct IconOutcome {
    pub fallback_initial: String,
    pub cached: Option<CachedIcon>,
    pub failure: Option<Failure>,
}

fn safe_icon(bytes: &[u8], content_type: &str, cache: &IconCache) -> Result<CachedIcon, Failure> {
    let (bytes, width, height) = normalize_icon(bytes, content_type)?;
    cache.put(bytes, width, height)
}

/// 纯图像边界：无网络、无缓存写入，管理员上传与发现共用同一解码限制。
pub fn normalize_icon(bytes: &[u8], content_type: &str) -> Result<(Vec<u8>, u32, u32), Failure> {
    if bytes.len() > MAX_ICON {
        return Err(Failure::TooLarge);
    }
    let format = match content_type.split(';').next().unwrap_or("").trim() {
        "image/png" => ImageFormat::Png,
        "image/jpeg" => ImageFormat::Jpeg,
        _ => return Err(Failure::ContentType),
    };
    if image::guess_format(bytes).map_err(|_| Failure::InvalidImage)? != format {
        return Err(Failure::InvalidImage);
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(512);
    limits.max_image_height = Some(512);
    limits.max_alloc = Some(8 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader.decode().map_err(|_| Failure::InvalidImage)?;
    let (width, height) = (decoded.width(), decoded.height());
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(Failure::InvalidImage);
    }
    // 重编码删除元数据和尾随 HTML/SVG；不把原始下载字节送给浏览器。
    let mut output = Cursor::new(Vec::new());
    decoded
        .write_to(&mut output, ImageFormat::Png)
        .map_err(|_| Failure::InvalidImage)?;
    let bytes = output.into_inner();
    if bytes.len() > MAX_ICON {
        return Err(Failure::TooLarge);
    }
    Ok((bytes, width, height))
}

/// 上传只接受规范标准 Base64；长度预检在解码分配之前执行。
pub fn decode_uploaded_icon(
    encoded: &str,
    media_type: &str,
) -> Result<(Vec<u8>, u32, u32), Failure> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    if encoded.is_empty() || encoded.len() > 349_528 {
        return Err(Failure::TooLarge);
    }
    if !matches!(media_type, "image/png" | "image/jpeg") {
        return Err(Failure::ContentType);
    }
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|_| Failure::InvalidImage)?;
    if STANDARD.encode(&bytes) != encoded {
        return Err(Failure::InvalidImage);
    }
    normalize_icon(&bytes, media_type)
}

pub fn icon_digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[cfg(test)]
mod metadata_codec_tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut buffer = Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(width, height)
            .write_to(&mut buffer, ImageFormat::Png)
            .unwrap();
        buffer.into_inner()
    }

    #[test]
    fn metadata_upload_is_real_decode_bounded_and_canonical() {
        assert!(decode_uploaded_icon("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=", "image/png").is_ok());
        let valid = png(2, 3);
        let encoded = STANDARD.encode(&valid);
        let (normalized, w, h) = decode_uploaded_icon(&encoded, "image/png").unwrap();
        assert_eq!((w, h), (2, 3));
        assert_eq!(
            normalize_icon(&normalized, "image/png").unwrap().0,
            normalized
        );
        let mut trailing = valid.clone();
        trailing.extend_from_slice(b"<script>not-an-image</script>");
        assert_eq!(
            normalize_icon(&trailing, "image/png").unwrap().0,
            normalized
        );
        for (data, media) in [
            (encoded.clone(), "image/jpeg"),
            (encoded.clone(), "image/svg+xml"),
            (encoded.clone(), "image/png; charset=utf-8"),
            (format!("data:image/png;base64,{encoded}"), "image/png"),
            (format!("{encoded}\n"), "image/png"),
            (String::new(), "image/png"),
            ("____".into(), "image/png"),
            ("AA".into(), "image/png"),
            (STANDARD.encode(b"\x89PNG\r\n\x1a\nforged"), "image/png"),
            (STANDARD.encode(png(513, 1)), "image/png"),
            (STANDARD.encode(png(1, 513)), "image/png"),
            (STANDARD.encode(vec![0; 262_145]), "image/png"),
        ] {
            assert!(decode_uploaded_icon(&data, media).is_err());
        }
        let mut jpeg = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(2, 2)
            .write_to(&mut jpeg, ImageFormat::Jpeg)
            .unwrap();
        let (bytes, _, _) =
            decode_uploaded_icon(&STANDARD.encode(jpeg.into_inner()), "image/jpeg").unwrap();
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    }
}

/// 一实例最多 32 来源、两并发会话、单会话两请求与一条发现；没有自动重试或排队。
pub struct Fetcher {
    grants: BTreeMap<String, OriginalSiteGrant>,
    network: Arc<dyn Network>,
    sessions: Semaphore,
    cache: IconCache,
}
impl Fetcher {
    pub fn new(grants: Vec<OriginalSiteGrant>) -> Result<Self, Failure> {
        if grants.len() > MAX_SOURCES {
            return Err(Failure::Configuration);
        }
        let mut registered = BTreeMap::new();
        for grant in grants {
            if registered.insert(grant.config.id.clone(), grant).is_some() {
                return Err(Failure::Configuration);
            }
        }
        Ok(Self {
            grants: registered,
            network: Arc::new(Https),
            sessions: Semaphore::new(2),
            cache: IconCache::default(),
        })
    }
    #[cfg(feature = "postgres-integration")]
    pub fn isolated_fixture(grants: Vec<OriginalSiteGrant>) -> Result<Self, Failure> {
        let mut fetcher = Self::new(grants)?;
        fetcher.network = Arc::new(FixtureNetwork);
        Ok(fetcher)
    }
    pub fn icon_cache(&self) -> IconCache {
        self.cache.clone()
    }
    pub fn source_configs(&self) -> Vec<SourceConfig> {
        self.grants
            .values()
            .map(|grant| grant.config.clone())
            .collect()
    }
    pub fn config_version(&self, source_id: &str) -> Option<String> {
        self.grants
            .get(source_id)
            .map(OriginalSiteGrant::config_version)
    }
    pub fn icon_permissioned(&self, source_id: &str, version: &str) -> bool {
        self.grants.get(source_id).is_some_and(|grant| {
            grant.config.enabled
                && grant.config.permitted()
                && grant.icon_path.is_some()
                && grant.icon_permission_reference.is_some()
                && grant.config_version() == version
        })
    }

    /// 只有预登记来源 ID 与操作号，绝不接受调用方 URL 或数据 payload。
    pub async fn collect(&self, source_id: &str, operation_id: &str) -> Result<Collected, Failure> {
        let grant = self.grants.get(source_id).ok_or(Failure::NotConfigured)?;
        if !valid_key(operation_id) {
            return Err(Failure::Configuration);
        }
        let _permit = self.sessions.try_acquire().map_err(|_| Failure::Busy)?;
        Ok(collect(grant, operation_id, self.network.as_ref(), &self.cache).await)
    }
}

/// 私有字段使 HTTP 自定义 payload 不能伪造联网来源；导入继续使用同一目录事务。
pub struct Collected {
    config: SourceConfig,
    request: ImportRequest,
    config_version: String,
    pub icon: IconOutcome,
    pub failure: Option<Failure>,
}
impl Collected {
    pub fn status(&self) -> &Status {
        &self.request.status
    }
    pub fn source_id(&self) -> &str {
        &self.config.id
    }
    pub fn stable_id(&self) -> Option<&str> {
        self.request.items.first().map(|i| i.stable_id.as_str())
    }
    pub async fn import(self, discovery: &Discovery) -> Result<ImportReceipt, Error> {
        tokio::time::timeout(
            Duration::from_secs(20),
            discovery.import_fetched(&self.config, self.request, &self.config_version),
        )
        .await
        .map_err(|_| Error::Unavailable)?
    }
}

async fn request<N: Network + ?Sized>(
    network: &N,
    url: &Url,
    max: usize,
) -> Result<WireResponse, Failure> {
    tokio::time::timeout(REQUEST_TIME, async {
        let host = url.host_str().ok_or(Failure::Destination)?;
        let addresses = network.resolve(host).await?;
        if addresses.is_empty()
            || addresses.len() > 16
            || addresses
                .iter()
                .any(|a| a.port() != 443 || !public_address(a.ip()))
        {
            return Err(Failure::Destination);
        }
        let response = network.get(url, &addresses, max).await?;
        if !addresses.contains(&response.peer) || !public_address(response.peer.ip()) {
            return Err(Failure::Destination);
        }
        check_status(response.status)?;
        if response.body.len() > max {
            return Err(Failure::TooLarge);
        }
        Ok(response)
    })
    .await
    .map_err(|_| Failure::Timeout)?
}

async fn collect<N: Network + ?Sized>(
    grant: &OriginalSiteGrant,
    operation_id: &str,
    network: &N,
    cache: &IconCache,
) -> Collected {
    let mut config = grant.config.clone();
    config.acquisition = Acquisition::ServerFetch;
    let mut result = Collected {
        config,
        request: ImportRequest {
            operation_id: operation_id.into(),
            captured_at: Utc::now(),
            status: Status::Failed,
            items: Vec::new(),
        },
        config_version: grant.config_version(),
        icon: IconOutcome {
            fallback_initial: grant.name.chars().next().unwrap_or('?').to_string(),
            cached: None,
            failure: Some(Failure::NotConfigured),
        },
        failure: None,
    };
    let failure = if !grant.config.enabled {
        Some(Failure::Disabled)
    } else if !grant.config.permitted() {
        Some(Failure::MissingPermission)
    } else if !reference_valid(&grant.documentation_reference) {
        Some(Failure::Configuration)
    } else {
        None
    };
    if let Some(failure) = failure {
        finish_failure(&mut result, failure);
        return result;
    }
    let attempt = tokio::time::timeout(SESSION_TIME, async {
        let pricing_url = fixed_url(&grant.origin, "/api/pricing")?;
        let response = request(network, &pricing_url, MAX_JSON).await?;
        if response.content_type.split(';').next().unwrap_or("").trim() != "application/json" {
            return Err(Failure::ContentType);
        }
        let pricing: NewApiPricing =
            serde_json::from_slice(&response.body).map_err(|_| Failure::InvalidData)?;
        result.request.captured_at = Utc::now();
        result.request.status = Status::Success;
        result.request.items.push(Item {
            stable_id: grant.stable_id.clone(),
            detail_url: pricing_url.to_string(),
            record: Record::OriginalNewApi {
                name: grant.name.clone(),
                website_url: Some(grant.origin.origin().ascii_serialization()),
                api_url: None,
                pricing_url: Some(pricing_url.to_string()),
                permission_evidence_reference: Some(grant.documentation_reference.clone()),
                ambiguous: false,
                pricing,
            },
        });
        crate::prepare(&result.config, &result.request).map_err(|_| Failure::InvalidData)?;
        if let (Some(path), Some(_)) = (&grant.icon_path, &grant.icon_permission_reference) {
            let outcome = async {
                let url = fixed_url(&grant.origin, path)?;
                let response = request(network, &url, MAX_ICON).await?;
                safe_icon(&response.body, &response.content_type, cache)
            }
            .await;
            match outcome {
                Ok(icon) => {
                    result.icon.cached = Some(icon);
                    result.icon.failure = None;
                }
                Err(failure) => result.icon.failure = Some(failure),
            }
        }
        Ok::<(), Failure>(())
    })
    .await;
    match attempt {
        Ok(Ok(())) => {}
        Ok(Err(failure)) => finish_failure(&mut result, failure),
        Err(_) => finish_failure(&mut result, Failure::Timeout),
    }
    result
}

fn finish_failure(result: &mut Collected, failure: Failure) {
    result.request.items.clear();
    result.request.status = match failure {
        Failure::Disabled => Status::Disabled,
        Failure::MissingPermission => Status::MissingPermission,
        Failure::Forbidden => Status::Forbidden,
        Failure::RateLimited => Status::RateLimited,
        Failure::InvalidData | Failure::ContentType | Failure::TooLarge => Status::InvalidData,
        _ => Status::Failed,
    };
    result.failure = Some(failure);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[cfg(feature = "postgres-integration")]
    #[tokio::test]
    async fn isolated_fixture_png_passes_product_decode_and_reencode() {
        let network = FixtureNetwork;
        let url = Url::parse("https://origin.example.org/assets/icon.png").unwrap();
        let addresses = network.resolve(url.host_str().unwrap()).await.unwrap();
        let response = network.get(&url, &addresses, MAX_ICON).await.unwrap();
        let cache = IconCache::default();
        // 必须走产品的限额、CRC 校验和重编码路径，不能只检查 PNG 文件头。
        let icon = safe_icon(&response.body, &response.content_type, &cache).unwrap();
        assert_eq!((icon.width, icon.height), (1, 1));
        let encoded = cache.read(&icon.cache_reference).unwrap();
        assert_eq!(icon_digest(&encoded), icon.sha256);
        let second = safe_icon(&encoded, "image/png", &IconCache::default()).unwrap();
        assert_eq!((second.width, second.height), (1, 1));
    }

    struct Fixture {
        hits: AtomicUsize,
        body: Vec<u8>,
        content_type: String,
        status: u16,
        addresses: Vec<SocketAddr>,
    }
    impl Network for Fixture {
        fn resolve<'a>(&'a self, _host: &'a str) -> IoFuture<'a, Vec<SocketAddr>> {
            let addresses = self.addresses.clone();
            Box::pin(async move { Ok(addresses) })
        }
        fn get<'a>(
            &'a self,
            url: &'a Url,
            addresses: &'a [SocketAddr],
            _max: usize,
        ) -> IoFuture<'a, WireResponse> {
            self.hits.fetch_add(1, Ordering::SeqCst);
            let peer = addresses[0];
            let is_icon = url.path().starts_with("/assets/");
            let body = if is_icon {
                b"<svg/>".to_vec()
            } else {
                self.body.clone()
            };
            let content_type = if is_icon {
                "image/svg+xml".into()
            } else {
                self.content_type.clone()
            };
            let status = self.status;
            Box::pin(async move {
                Ok(WireResponse {
                    peer,
                    status,
                    content_type,
                    body,
                })
            })
        }
    }
    fn grant(enabled: bool, permission: &str) -> OriginalSiteGrant {
        OriginalSiteGrant::new(
            SourceConfig {
                id: "fixture_origin".into(),
                kind: SourceKind::OriginalNewApi,
                enabled,
                permission: if permission.is_empty() {
                    crate::Permission::Missing
                } else {
                    crate::Permission::ApprovedExport
                },
                permission_reference: permission.into(),
                permission_expires_at: None,
                acquisition: Acquisition::AdministratorImport,
            },
            "stable_fixture".into(),
            "合成原站".into(),
            "https://origin.example.org",
            "grant-record-1".into(),
        )
        .unwrap()
    }
    fn wire(body: &str) -> Fixture {
        Fixture {
            hits: AtomicUsize::new(0),
            body: body.as_bytes().to_vec(),
            content_type: "application/json".into(),
            status: 200,
            addresses: vec!["93.184.216.34:443".parse().unwrap()],
        }
    }

    #[tokio::test]
    async fn disabled_or_unlicensed_never_makes_a_request() {
        let network = wire(r#"{"success":true}"#);
        for grant in [grant(false, "valid-grant"), grant(true, "")] {
            let output = collect(&grant, "operation_one", &network, &IconCache::default()).await;
            assert!(output.request.items.is_empty());
        }
        assert_eq!(network.hits.load(Ordering::SeqCst), 0);
    }
    #[tokio::test]
    async fn expired_permission_stays_closed_without_network_access() {
        let network = wire(r#"{"success":true}"#);
        let mut grant = grant(true, "valid-grant");
        grant.config.permission_expires_at = Some(Utc::now() - chrono::Duration::seconds(1));
        let output = collect(&grant, "operation_one", &network, &IconCache::default()).await;
        assert_eq!(output.request.status, Status::MissingPermission);
        assert_eq!(network.hits.load(Ordering::SeqCst), 0);
    }
    #[tokio::test]
    async fn bounded_fixed_path_accepts_synthetic_price_and_separates_icon_failure() {
        let network = wire(
            r#"{"success":true,"data":[{"model_name":"synthetic-model","quota_type":1,"model_price":0.25,"enable_groups":["starter"]}],"group_ratio":{"starter":2},"group_names":{"starter":"原名"}}"#,
        );
        let grant = grant(true, "approved-grant")
            .with_icon("/assets/icon.png", "icon-reuse-grant".into())
            .unwrap();
        let output = collect(&grant, "operation_one", &network, &IconCache::default()).await;
        assert_eq!(output.request.status, Status::Success);
        assert_eq!(output.request.items.len(), 1);
        assert_eq!(network.hits.load(Ordering::SeqCst), 2);
        assert_eq!(output.icon.fallback_initial, "合");
        let snapshots = crate::prepare(&output.config, &output.request).unwrap();
        assert_eq!(
            snapshots[0].payload["permission_evidence_reference"],
            "grant-record-1"
        );
        assert!(output.icon.cached.is_none());
        assert_eq!(output.icon.failure, Some(Failure::ContentType));
    }
    #[test]
    fn denies_unsafe_destinations_and_unreviewed_paths() {
        for ip in [
            "127.0.0.1",
            "10.0.0.2",
            "169.254.1.1",
            "192.168.1.1",
            "100.64.1.1",
            "::1",
            "fc00::1",
            "fe80::1",
            "2001:db8::1",
            "::ffff:127.0.0.1",
        ] {
            assert!(!public_address(ip.parse().unwrap()), "{ip}");
        }
        assert!(public_address("93.184.216.34".parse().unwrap()));
        let origin = exact_origin("https://origin.example.org").unwrap();
        for path in [
            "//evil.example/x",
            "/../private",
            "/api/pricing?x=1",
            "/api/%2fprivate",
        ] {
            assert!(fixed_url(&origin, path).is_err(), "{path}");
        }
        for host in [
            "http://origin.example.org",
            "https://127.0.0.1",
            "https://localhost",
            "https://origin.example.org.",
        ] {
            assert!(exact_origin(host).is_err(), "{host}");
        }
    }
    #[tokio::test]
    async fn rejects_private_dns_answers_before_transport() {
        let network = Fixture {
            hits: AtomicUsize::new(0),
            body: vec![],
            content_type: "application/json".into(),
            status: 200,
            addresses: vec!["127.0.0.1:443".parse().unwrap()],
        };
        let url = fixed_url(
            &exact_origin("https://origin.example.org").unwrap(),
            "/api/pricing",
        )
        .unwrap();
        assert_eq!(
            request(&network, &url, MAX_JSON).await.unwrap_err(),
            Failure::Destination
        );
        assert_eq!(network.hits.load(Ordering::SeqCst), 0);
    }
    #[test]
    fn failures_are_sanitized_and_svg_cannot_be_cached() {
        assert_eq!(check_status(302), Err(Failure::Redirect));
        assert_eq!(check_status(429), Err(Failure::RateLimited));
        assert_eq!(check_status(403), Err(Failure::Forbidden));
        assert_eq!(
            safe_icon(
                b"<svg onload='evil()'></svg>",
                "image/svg+xml",
                &IconCache::default()
            )
            .unwrap_err(),
            Failure::ContentType
        );
    }
}
