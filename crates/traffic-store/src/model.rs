use api_manger_traffic::{
    Window,
    newapi::{Metadata, ObservationReason, WindowMetrics},
};
use serde::{Deserialize, Serialize};

pub const RETENTION_SECONDS: u64 = 14 * 86_400;
pub const MAX_ROWS_PER_TARGET: i64 = 512;
pub const MAX_WINDOW_VARIANTS: i64 = 4;
pub const PRUNE_BATCH: i64 = 64;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Sample {
    pub metrics: Option<WindowMetrics>,
    pub metadata: Metadata,
    pub reasons: Vec<ObservationReason>,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub enum Disposition {
    Inserted,
    Replay,
    WindowChanged,
    WindowCapacity,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Receipt {
    pub disposition: Disposition,
    pub late: bool,
    pub conflicting: bool,
}
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub enum Suitability {
    AggregateOnly,
}
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub enum State {
    NeverObserved,
    EndOfPage,
    Expired,
    Stale,
    NoMatchingRow,
    NoSamples,
    Observed,
}

/// 游标是范围受限的位置，不授予权限；不可跨实例、目标、代数或许可版本使用。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageCursor {
    pub(crate) scope: String,
    pub(crate) target: String,
    pub(crate) end: i64,
    pub(crate) start: i64,
    pub(crate) id: i64,
    pub(crate) ceiling: i64,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageQuery {
    pub limit: u16,
    pub cursor: Option<PageCursor>,
}

#[derive(Debug, Serialize)]
pub struct ObservationView {
    pub id: i64,
    #[serde(serialize_with = "serialize_window")]
    pub window: Window,
    pub generation: u64,
    pub source: String,
    pub source_commit: &'static str,
    pub requested_source: &'static str,
    pub complete: bool,
    pub suitability: Suitability,
    pub conflicting: bool,
    pub late: bool,
    pub state: State,
    pub received_at: u64,
    pub sample: Sample,
}
#[derive(Debug, Serialize)]
pub struct ObservationPage {
    pub items: Vec<ObservationView>,
    pub next: Option<PageCursor>,
    pub state: State,
    pub complete: bool,
    pub suitability: Suitability,
}

fn serialize_window<S: serde::Serializer>(
    window: &Window,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeStruct;
    let mut value = serializer.serialize_struct("Window", 2)?;
    value.serialize_field("start", &window.start)?;
    value.serialize_field("end", &window.end)?;
    value.end()
}
