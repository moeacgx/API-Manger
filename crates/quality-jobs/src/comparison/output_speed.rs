use std::collections::BTreeMap;

use api_manger_quality::{
    CheckKind, MAX_SAFE_OUTPUT_INTEGER, Outcome, OutputMode, OutputTokenSource, Reason,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::output_performance;

#[derive(Clone, Copy)]
enum Exclusion {
    Historical,
    MissingUsage,
    ZeroDuration,
    Failed,
    NotApplicable,
    Invalid,
}

type BucketKey = (OutputMode, Option<OutputTokenSource>);

#[derive(Default)]
pub(crate) struct SampleSpeed {
    bucket: Option<BucketKey>,
    excluded: Option<Exclusion>,
    request: Option<(u64, u64)>,
    post_first: Option<(u64, u64)>,
    first_text: Option<u64>,
    first_preview: Option<u64>,
    final_image: Option<u64>,
}

#[derive(Clone, Copy, Default, Debug, Serialize)]
struct Excluded {
    historical: usize,
    missing_usage: usize,
    zero_duration: usize,
    failed: usize,
    not_applicable: usize,
    invalid: usize,
}

impl Excluded {
    fn add(&mut self, reason: Exclusion) {
        *match reason {
            Exclusion::Historical => &mut self.historical,
            Exclusion::MissingUsage => &mut self.missing_usage,
            Exclusion::ZeroDuration => &mut self.zero_duration,
            Exclusion::Failed => &mut self.failed,
            Exclusion::NotApplicable => &mut self.not_applicable,
            Exclusion::Invalid => &mut self.invalid,
        } += 1;
    }
}

#[derive(Clone, Copy, Default, Debug, Serialize)]
struct Rate {
    samples: usize,
    tokens: u64,
    duration_ms: u64,
    #[serde(skip)]
    overflow: bool,
}

impl Rate {
    fn add(&mut self, pair: Option<(u64, u64)>) {
        if let Some((tokens, duration)) = pair {
            self.samples += 1;
            if self.overflow {
                return;
            }
            self.tokens += tokens;
            self.duration_ms += duration;
            self.overflow =
                self.tokens > MAX_SAFE_OUTPUT_INTEGER || self.duration_ms > MAX_SAFE_OUTPUT_INTEGER;
        }
    }

    fn result(self) -> Self {
        if self.overflow { Self::default() } else { self }
    }
}

#[derive(Debug, Serialize)]
struct Timing {
    samples: usize,
    p95_ms: Option<u64>,
}

fn timing(values: &[u64]) -> Timing {
    let samples = values.len();
    let p95_ms = if samples == 0 {
        None
    } else {
        let mut values = values.to_vec();
        Some(
            *values
                .select_nth_unstable((95 * samples).div_ceil(100) - 1)
                .1,
        )
    };
    Timing { samples, p95_ms }
}

#[derive(Default)]
struct BucketValues {
    request: Rate,
    post_first: Rate,
    first_text: Vec<u64>,
    first_preview: Vec<u64>,
    final_image: Vec<u64>,
}

#[derive(Debug, Serialize)]
struct Bucket {
    mode: OutputMode,
    output_token_source: Option<OutputTokenSource>,
    request: Rate,
    post_first: Rate,
    first_text: Timing,
    first_preview: Timing,
    final_image: Timing,
}

#[derive(Debug, Serialize)]
pub(super) struct Summary {
    version: u8,
    buckets: Vec<Bucket>,
    excluded: Excluded,
}

#[derive(Default)]
pub(super) struct Accumulator {
    buckets: BTreeMap<BucketKey, BucketValues>,
    excluded: Excluded,
}

impl Accumulator {
    pub(super) fn add(&mut self, speeds: &[SampleSpeed]) {
        for speed in speeds {
            if let Some(reason) = speed.excluded {
                self.excluded.add(reason);
            }
            if let Some(key) = speed.bucket {
                let bucket = self.buckets.entry(key).or_default();
                bucket.request.add(speed.request);
                bucket.post_first.add(speed.post_first);
                bucket.first_text.extend(speed.first_text);
                bucket.first_preview.extend(speed.first_preview);
                bucket.final_image.extend(speed.final_image);
            }
        }
    }

    pub(super) fn summary(&self) -> Summary {
        let mut excluded = self.excluded;
        excluded.invalid += self
            .buckets
            .values()
            .filter(|values| values.request.overflow)
            .map(|values| values.request.samples)
            .sum::<usize>();
        Summary {
            version: 1,
            buckets: self
                .buckets
                .iter()
                .map(|(&(mode, output_token_source), values)| Bucket {
                    mode,
                    output_token_source,
                    request: values.request.result(),
                    post_first: values.post_first.result(),
                    first_text: timing(&values.first_text),
                    first_preview: timing(&values.first_preview),
                    final_image: timing(&values.final_image),
                })
                .collect(),
            excluded,
        }
    }
}

pub(crate) fn read_speed_checks(evidence: &Value) -> Vec<Vec<SampleSpeed>> {
    evidence["checks"]
        .as_array()
        .into_iter()
        .flatten()
        .take(7)
        .map(|check| {
            let kind = parse(&check["kind"]);
            check["samples"]
                .as_array()
                .into_iter()
                .flatten()
                .take(32)
                .map(|sample| read_speed(kind, sample))
                .collect()
        })
        .collect()
}

fn parse<T: for<'de> Deserialize<'de>>(value: &Value) -> Option<T> {
    T::deserialize(value).ok()
}

fn read_speed(kind: Option<CheckKind>, sample: &Value) -> SampleSpeed {
    read_eligible_speed(kind, sample).unwrap_or_else(|excluded| SampleSpeed {
        excluded: Some(excluded),
        ..SampleSpeed::default()
    })
}

fn read_eligible_speed(kind: Option<CheckKind>, sample: &Value) -> Result<SampleSpeed, Exclusion> {
    let outcome = parse(&sample["outcome"]);
    if sample["request_attempted"] != true || outcome == Some(Outcome::NotApplicable) {
        return Err(Exclusion::NotApplicable);
    }
    let artwork = matches!(
        kind,
        Some(CheckKind::HtmlDrawing | CheckKind::ImageGeneration)
    );
    let generated = outcome == Some(Outcome::Passed)
        || (artwork
            && outcome == Some(Outcome::InsufficientEvidence)
            && sample["reason"] == json!(Reason::ManualReviewRequired));
    if !generated
        || !sample["http_status"]
            .as_u64()
            .is_some_and(|status| (200..300).contains(&status))
    {
        return Err(Exclusion::Failed);
    }
    let performance = output_performance::normalize(kind, &sample["output_performance"])
        .map_err(|_| Exclusion::Invalid)?
        .ok_or(Exclusion::Historical)?;
    let elapsed = performance.request_duration_ms.ok_or(Exclusion::Invalid)?;
    let (excluded, request) = match performance.output_tokens {
        None => (Some(Exclusion::MissingUsage), None),
        Some(_) if elapsed == 0 => (Some(Exclusion::ZeroDuration), None),
        Some(tokens) => (None, Some((tokens, elapsed))),
    };
    let post_first = performance
        .post_first_output_tokens
        .zip(performance.first_text_ms.zip(performance.last_text_ms))
        .and_then(|(tokens, (first, last))| (last > first).then(|| (tokens, last - first)));
    Ok(SampleSpeed {
        bucket: Some((performance.mode, performance.output_token_source)),
        excluded,
        request,
        post_first,
        first_text: performance.first_text_ms,
        first_preview: performance.first_preview_ms,
        final_image: performance.final_image_ms,
    })
}
