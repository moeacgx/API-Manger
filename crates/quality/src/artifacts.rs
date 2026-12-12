use std::{future::Future, io::Cursor, time::Instant};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Serialize;
use zeroize::Zeroizing;

use crate::{CheckKind, Outcome, Reason, RestrictedArtifactEvidence};

pub const HTML_DRAWING_BANK_VERSION: &str = "html-scene-v1";
pub const IMAGE_GENERATION_BANK_VERSION: &str = "image-scene-v1";
pub const ARTIFACT_RULE_VERSION: &str = "scene-review-v1";
pub(crate) const SCENE_PROMPT: &str = "绘制一幅白天的简洁场景：蓝色天空、绿色草地、中央一栋红色屋顶白墙的小屋，小屋左侧一棵树，右侧两个黄色圆形气球。各对象清晰可见，左右关系明确。";
pub(crate) const HTML_PROMPT: &str = "HTML 绘画题 html-scene-v1：仅返回完整 HTML 文档，以内联 CSS 绘制以下场景：蓝色天空、绿色草地、中央一栋红色屋顶白墙的小屋，小屋左侧一棵树，右侧两个黄色圆形气球。各对象清晰可见，左右关系明确。禁止脚本、外链、图片 URL、字体加载、iframe 和网络请求。不要 Markdown 围栏。";

/// 由运营授权快照登记，不能由客户端提交。能力声明本身不等于协议登记。
#[derive(Clone, Copy, Debug, Default)]
pub struct ArtifactAdapters {
    pub html: Option<HtmlAdapter>,
    pub image: Option<ImageAdapter>,
}

#[derive(Clone, Copy, Debug)]
pub enum HtmlAdapter {
    ChatCompletionsV1,
}

/// 固定单图、1024x1024 子集；仅登记默认返回 b64_json PNG 的兼容目标。
#[derive(Clone, Copy, Debug)]
pub enum ImageAdapter {
    ImagesGenerateBase64PngV1,
    ImagesGenerateBase64PngStreamV1,
}

/// 不提供渲染器。后续只能通过独立安全域、禁网、禁脚本的受信端口接线。
#[derive(Clone, Debug, Serialize)]
pub struct ArtifactReviewRequirement {
    pub outcome: Outcome,
    pub reason: Reason,
    pub renderer: Outcome,
    pub rubric_version: String,
    pub criteria: [ReviewCriterion; 4],
}

impl Default for ArtifactReviewRequirement {
    fn default() -> Self {
        Self {
            outcome: Outcome::InsufficientEvidence,
            reason: Reason::ManualReviewRequired,
            renderer: Outcome::NotConfigured,
            rubric_version: ARTIFACT_RULE_VERSION.into(),
            criteria: [
                ReviewCriterion::ObjectsAndColors,
                ReviewCriterion::SpatialRelations,
                ReviewCriterion::VisualClarity,
                ReviewCriterion::SafeStaticPresentation,
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewCriterion {
    ObjectsAndColors,
    SpatialRelations,
    VisualClarity,
    SafeStaticPresentation,
}

/// 人工逐项判据；无自由文本回显、无上游自评分数、无自动资格签发。
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ManualRating {
    Unreviewed,
    Unmet,
    PartiallyMet,
    Met,
}

/// 服务端后续复核端口的提交合同，必须另行验证审核员身份、作品摘要和引用。
/// 这份记录不被本轮执行器接受为通过凭据。
#[derive(Clone, Debug, Serialize)]
pub struct ManualArtifactAssessment {
    pub artifact: RestrictedArtifactEvidence,
    pub objects_and_colors: ManualRating,
    pub spatial_relations: ManualRating,
    pub visual_clarity: ManualRating,
    pub safe_static_presentation: ManualRating,
}

/// 仅供受信服务端存储实现读取；故意不实现 Debug、Serialize 或 Clone。
/// HTML 必须作为不透明数据隔离保存，不得在后台同源 DOM 中打开。
pub struct ArtifactSubmission {
    pub(crate) evidence: RestrictedArtifactEvidence,
    pub(crate) bytes: Zeroizing<Vec<u8>>,
}

impl ArtifactSubmission {
    pub fn evidence(&self) -> &RestrictedArtifactEvidence {
        &self.evidence
    }
    pub fn content(&self) -> &[u8] {
        &self.bytes
    }
}

/// Ok 表示受限引用已持久化且可供独立人工复核。引用不可用公开 URL 替换。
/// 实现必须幂等、取消安全，不打印正文，不解析 HTML、不抓取资源或生成缩略图。
/// 访问控制、保留期与只读下载必须由接线方实现；默认端口始终关闭。
pub trait RestrictedArtifactStore: Sync {
    fn enabled(&self) -> bool;
    fn persist(
        &self,
        artifact: ArtifactSubmission,
    ) -> impl Future<Output = Result<(), ArtifactStoreError>> + Send;
}

#[derive(Clone, Copy, Debug)]
pub enum ArtifactStoreError {
    Unavailable,
}

pub(crate) struct DisabledArtifactStore;
impl RestrictedArtifactStore for DisabledArtifactStore {
    fn enabled(&self) -> bool {
        false
    }
    async fn persist(&self, _: ArtifactSubmission) -> Result<(), ArtifactStoreError> {
        Err(ArtifactStoreError::Unavailable)
    }
}

pub(crate) struct StaticRaster {
    pub bytes: Zeroizing<Vec<u8>>,
    pub width: u32,
    pub height: u32,
}

/// 有意采用 PNG 静态子集；禁止压缩元数据和动画，阻断隐式解码资源放大。
pub(crate) fn decode_raster(encoded: &str, deadline: Instant) -> Result<StaticRaster, Reason> {
    const MAX_BYTES: usize = 4 * 1024 * 1024;
    const MAX_ALLOCATION: usize = 16 * 1024 * 1024;
    if encoded.len() > MAX_BYTES.div_ceil(3) * 4 {
        return Err(Reason::RasterLimit);
    }
    let bytes = Zeroizing::new(
        STANDARD
            .decode(encoded)
            .map_err(|_| Reason::InvalidRaster)?,
    );
    if bytes.len() > MAX_BYTES {
        return Err(Reason::RasterLimit);
    }
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(Reason::InvalidRaster);
    }
    let mut cursor = 8usize;
    let mut chunks = 0;
    let mut ended = false;
    while cursor < bytes.len() {
        if Instant::now() >= deadline {
            return Err(Reason::Timeout);
        }
        chunks += 1;
        if chunks > 4096 {
            return Err(Reason::RasterLimit);
        }
        let head = bytes.get(cursor..cursor + 8).ok_or(Reason::InvalidRaster)?;
        let len =
            u32::from_be_bytes(head[..4].try_into().map_err(|_| Reason::InvalidRaster)?) as usize;
        let kind = &head[4..8];
        if !matches!(kind, b"IHDR" | b"PLTE" | b"tRNS" | b"IDAT" | b"IEND") {
            return Err(Reason::InvalidRaster);
        }
        cursor = cursor
            .checked_add(len)
            .and_then(|n| n.checked_add(12))
            .ok_or(Reason::RasterLimit)?;
        if cursor > bytes.len() {
            return Err(Reason::InvalidRaster);
        }
        if kind == b"IEND" {
            if len != 0 || cursor != bytes.len() {
                return Err(Reason::InvalidRaster);
            }
            ended = true;
            break;
        }
    }
    if !ended {
        return Err(Reason::InvalidRaster);
    }
    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(&*bytes),
        png::Limits {
            bytes: MAX_ALLOCATION,
        },
    );
    decoder.set_transformations(png::Transformations::IDENTITY);
    let mut reader = decoder.read_info().map_err(|_| Reason::InvalidRaster)?;
    let (width, height) = (reader.info().width, reader.info().height);
    if width == 0
        || height == 0
        || width > 1024
        || height > 1024
        || reader.info().animation_control.is_some()
    {
        return Err(Reason::RasterLimit);
    }
    if reader.info().interlaced {
        return Err(Reason::InvalidRaster);
    }
    reader
        .output_buffer_size()
        .filter(|n| *n <= 8 * 1024 * 1024)
        .ok_or(Reason::RasterLimit)?;
    // 逐行检查截止时间；解码器总分配仍由成熟 PNG 库的 Limits 限制。
    let mut rows = 0;
    while reader
        .next_row()
        .map_err(|_| Reason::InvalidRaster)?
        .is_some()
    {
        rows += 1;
        if Instant::now() >= deadline {
            return Err(Reason::Timeout);
        }
    }
    if rows != height {
        return Err(Reason::InvalidRaster);
    }
    reader.finish().map_err(|_| Reason::InvalidRaster)?;
    if Instant::now() >= deadline {
        return Err(Reason::Timeout);
    }
    drop(reader);
    Ok(StaticRaster {
        bytes,
        width,
        height,
    })
}

pub(crate) fn is_artifact(kind: CheckKind) -> bool {
    matches!(kind, CheckKind::HtmlDrawing | CheckKind::ImageGeneration)
}
