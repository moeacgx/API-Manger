use api_manger_quality::{CheckKind, MAX_SAFE_OUTPUT_INTEGER, OutputMode, OutputPerformance};
use serde::Deserialize;
use serde_json::Value;

pub(crate) struct InvalidOutputPerformance;

pub(crate) fn normalize(
    kind: Option<CheckKind>,
    value: &Value,
) -> Result<Option<OutputPerformance>, InvalidOutputPerformance> {
    if value.is_null() {
        return Ok(None);
    }
    let performance =
        OutputPerformance::deserialize(value).map_err(|_| InvalidOutputPerformance)?;
    let duration = performance
        .request_duration_ms
        .ok_or(InvalidOutputPerformance)?;
    let times = [
        performance.first_text_ms,
        performance.last_text_ms,
        performance.first_preview_ms,
        performance.final_image_ms,
    ];
    let mode = performance.mode;
    let image = matches!(mode, OutputMode::ImageStream | OutputMode::ImageFinal);
    if performance.version != 1
        || image != (kind == Some(CheckKind::ImageGeneration))
        || duration > MAX_SAFE_OUTPUT_INTEGER
        || times.into_iter().flatten().any(|time| time > duration)
        || performance
            .output_tokens
            .is_some_and(|tokens| tokens > MAX_SAFE_OUTPUT_INTEGER)
        || performance.output_tokens.is_some() != performance.output_token_source.is_some()
        || [
            "output_tokens",
            "output_token_source",
            "first_text_ms",
            "last_text_ms",
            "post_first_output_tokens",
            "first_preview_ms",
            "final_image_ms",
        ]
        .into_iter()
        .any(|key| value.get(key).is_none())
    {
        return Err(InvalidOutputPerformance);
    }
    let text_interval = performance.first_text_ms.zip(performance.last_text_ms);
    if (mode != OutputMode::TextStream
        && (performance.first_text_ms.is_some()
            || performance.last_text_ms.is_some()
            || performance.post_first_output_tokens.is_some()))
        || text_interval.is_some_and(|(first, last)| first > last)
        || performance.post_first_output_tokens.is_some_and(|post| {
            text_interval.is_none() || performance.output_tokens.is_none_or(|total| post > total)
        })
        || (!image && performance.final_image_ms.is_some())
        || (mode != OutputMode::ImageStream && performance.first_preview_ms.is_some())
        || performance
            .first_preview_ms
            .zip(performance.final_image_ms)
            .is_some_and(|(first, final_time)| first > final_time)
    {
        return Err(InvalidOutputPerformance);
    }
    Ok(Some(performance))
}
