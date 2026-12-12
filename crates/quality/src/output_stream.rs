use std::time::Instant;

use serde_json::Value;
use zeroize::Zeroizing;

use crate::{
    CheckKind, MAX_SAFE_OUTPUT_INTEGER, OutputMode, OutputPerformance, OutputTokenSource, Reason,
    artifacts::decode_raster, upstream::Reply,
};

pub(crate) fn elapsed_ms(start: Instant) -> u64 {
    start
        .elapsed()
        .as_millis()
        .min(MAX_SAFE_OUTPUT_INTEGER.into()) as u64
}

fn safe_count(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .filter(|count| *count <= MAX_SAFE_OUTPUT_INTEGER)
}

#[derive(Default, PartialEq, Eq)]
pub(crate) struct Usage {
    pub prompt_tokens: Option<u64>,
    pub cached_tokens: Option<u64>,
    output: Option<(OutputTokenSource, u64)>,
    reasoning_tokens: Option<u64>,
}

impl Usage {
    pub fn from_value(usage: &Value, is_image: bool) -> Self {
        let prompt_tokens = (!is_image)
            .then(|| usage["prompt_tokens"].as_u64())
            .flatten();
        let cached_tokens = usage["prompt_tokens_details"]["cached_tokens"]
            .as_u64()
            .filter(|cached| prompt_tokens.is_some_and(|prompt| *cached <= prompt));
        let completion = safe_count(&usage["completion_tokens"]);
        let output = safe_count(&usage["output_tokens"]);
        let output = match (completion, output) {
            (Some(left), Some(right)) if left != right => None,
            (_, Some(tokens)) if is_image => Some((OutputTokenSource::OutputTokens, tokens)),
            (Some(tokens), _) => Some((OutputTokenSource::CompletionTokens, tokens)),
            (_, Some(tokens)) => Some((OutputTokenSource::OutputTokens, tokens)),
            _ => None,
        };
        let reasoning_tokens = output.and_then(|(source, _)| {
            let key = match source {
                OutputTokenSource::CompletionTokens => "completion_tokens_details",
                OutputTokenSource::OutputTokens => "output_tokens_details",
            };
            safe_count(&usage[key]["reasoning_tokens"])
        });
        Self {
            prompt_tokens,
            cached_tokens,
            output,
            reasoning_tokens,
        }
    }
}

pub(crate) fn upstream_error(event: &Value) -> Option<Reason> {
    if event["error"].is_null() && event["type"] != "error" {
        return None;
    }
    Some(
        match event["error"]["code"]
            .as_str()
            .or_else(|| event["code"].as_str())
        {
            Some("model_not_found") => Reason::ModelMissing,
            Some("unsupported_model" | "unsupported_operation") => Reason::UnsupportedProtocol,
            _ => Reason::UpstreamError,
        },
    )
}

pub(crate) fn performance(mode: OutputMode, duration: u64, usage: &Usage) -> OutputPerformance {
    OutputPerformance {
        version: 1,
        mode,
        output_tokens: usage.output.map(|(_, tokens)| tokens),
        output_token_source: usage.output.map(|(source, _)| source),
        request_duration_ms: Some(duration),
        first_text_ms: None,
        last_text_ms: None,
        post_first_output_tokens: None,
        first_preview_ms: None,
        final_image_ms: None,
    }
}

#[derive(Default)]
pub(crate) struct Events {
    line: Zeroizing<Vec<u8>>,
    data: Zeroizing<Vec<u8>>,
    after_cr: bool,
}

impl Events {
    pub fn pending(&self) -> bool {
        !self.line.is_empty() || !self.data.is_empty()
    }

    pub fn push(
        &mut self,
        chunk: &[u8],
        arrived: u64,
        output: &mut StreamOutput,
    ) -> Result<(), Reason> {
        for &byte in chunk {
            if std::mem::take(&mut self.after_cr) && byte == b'\n' {
                continue;
            }
            match byte {
                b'\r' | b'\n' => self.end_line(arrived, output)?,
                _ => self.line.push(byte),
            }
            self.after_cr = byte == b'\r';
            if output.done {
                break;
            }
        }
        Ok(())
    }

    fn end_line(&mut self, arrived: u64, output: &mut StreamOutput) -> Result<(), Reason> {
        if self.line.is_empty() {
            if !self.data.is_empty() {
                let data = std::mem::take(&mut self.data);
                output.accept(&data[..data.len() - 1], arrived)?;
            }
        } else {
            let line = std::mem::take(&mut self.line);
            let line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&line);
            if let Some(field) = line.strip_prefix(b"data:") {
                self.data
                    .extend_from_slice(field.strip_prefix(b" ").unwrap_or(field));
                self.data.push(b'\n');
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct TextOutput {
    text: Zeroizing<String>,
    first: Option<(u64, Option<u64>)>,
    last: Option<(u64, Option<u64>)>,
    known_tokens: Option<u64>,
    finish: Option<bool>,
    refused: bool,
    hidden_reasoning: bool,
}

impl TextOutput {
    fn accept(&mut self, event: &Value, arrived: u64) -> Result<(), Reason> {
        if event["choices"].is_null()
            && (event.is_null()
                || event.as_object().is_some_and(|object| object.is_empty())
                || event["type"] == "ping"
                || (self.finish.is_some() && event["usage"].is_object()))
        {
            return Ok(());
        }
        let choices = event["choices"]
            .as_array()
            .ok_or(Reason::UnsupportedProtocol)?;
        let choice = match choices.as_slice() {
            [] => return Ok(()),
            [choice] if choice["index"].is_null() || choice["index"].as_u64() == Some(0) => choice,
            _ => return Err(Reason::UnsupportedProtocol),
        };
        let delta = &choice["delta"];
        self.refused |= !delta["refusal"].is_null();
        self.hidden_reasoning |= ["reasoning", "reasoning_content", "thinking"]
            .iter()
            .any(|key| {
                !delta[key].is_null() && delta[key].as_str().is_none_or(|value| !value.is_empty())
            });
        if ["tool_calls", "function_call"]
            .iter()
            .any(|key| !delta[key].is_null())
        {
            self.known_tokens = None;
        }
        if !delta["content"].is_null() {
            let content = delta["content"]
                .as_str()
                .ok_or(Reason::UnsupportedProtocol)?;
            if !content.is_empty() {
                if self.finish.is_some() {
                    return Err(Reason::IncompleteResponse);
                }
                self.known_tokens = self.known_tokens.and_then(|total| {
                    visible_token_count(content, &choice["logprobs"]["content"])
                        .and_then(|tokens| total.checked_add(tokens))
                });
                self.text.push_str(content);
                if !content.trim().is_empty() {
                    self.first.get_or_insert((arrived, self.known_tokens));
                    self.last = Some((arrived, self.known_tokens));
                }
            }
        }
        if let Some(reason) = choice["finish_reason"].as_str()
            && self.finish.replace(reason == "stop").is_some()
        {
            return Err(Reason::IncompleteResponse);
        }
        Ok(())
    }

    fn performance(&self, duration: u64, usage: &Usage) -> OutputPerformance {
        let mut evidence = performance(OutputMode::TextStream, duration, usage);
        if let (Some((first_ms, first_count)), Some((last_ms, last_count))) =
            (self.first, self.last)
        {
            evidence.first_text_ms = Some(first_ms);
            evidence.last_text_ms = Some(last_ms);
            evidence.post_first_output_tokens = (|| {
                let total = usage.output?.1;
                let visible = total.checked_sub(match usage.reasoning_tokens {
                    Some(count) => count,
                    None if !self.hidden_reasoning => 0,
                    None => return None,
                })?;
                if self.known_tokens != Some(visible) {
                    return None;
                }
                last_count?
                    .checked_sub(first_count?)
                    .filter(|tokens| *tokens > 0)
            })();
        }
        evidence
    }
}

fn visible_token_count(text: &str, logprobs: &Value) -> Option<u64> {
    let tokens = logprobs.as_array()?;
    let mut remaining = text.as_bytes();
    for token in tokens {
        let bytes = token["bytes"].as_array()?;
        if bytes.is_empty() || bytes.len() > remaining.len() {
            return None;
        }
        for (actual, expected) in remaining.iter().zip(bytes) {
            if expected.as_u64()? != u64::from(*actual) {
                return None;
            }
        }
        remaining = &remaining[bytes.len()..];
    }
    remaining.is_empty().then_some(tokens.len() as u64)
}

#[derive(Default)]
struct ImageOutput {
    previews: usize,
    preview_candidates: Vec<(u64, Zeroizing<String>)>,
    final_image: Option<(u64, Zeroizing<String>)>,
}

impl ImageOutput {
    fn accept(&mut self, event: &Value, arrived: u64) -> Result<bool, Reason> {
        match event["type"].as_str() {
            Some("image_generation.partial_image") => {
                self.previews += 1;
                if self.previews > 3 || self.final_image.is_some() {
                    return Err(Reason::UnsupportedProtocol);
                }
                if event["url"].is_null()
                    && let Some(encoded) = event["b64_json"].as_str()
                {
                    self.preview_candidates
                        .push((arrived, Zeroizing::new(encoded.to_owned())));
                }
                Ok(false)
            }
            Some("image_generation.completed") => {
                if self.final_image.is_some() || !event["url"].is_null() {
                    return Err(Reason::UnsupportedProtocol);
                }
                let encoded = event["b64_json"]
                    .as_str()
                    .ok_or(Reason::IncompleteResponse)?;
                self.final_image = Some((arrived, Zeroizing::new(encoded.to_owned())));
                Ok(true)
            }
            Some("image_generation.failed") => Err(Reason::UpstreamError),
            _ => Ok(false),
        }
    }
}

enum Content {
    Text(TextOutput),
    Image(ImageOutput),
}

pub(crate) struct StreamOutput {
    content: Content,
    usage: Option<Usage>,
    conflicting_usage: bool,
    pub done: bool,
    deadline: Instant,
}

impl StreamOutput {
    pub fn new(is_image: bool, logprobs: bool, deadline: Instant) -> Self {
        let content = if is_image {
            Content::Image(ImageOutput::default())
        } else {
            Content::Text(TextOutput {
                known_tokens: logprobs.then_some(0),
                ..TextOutput::default()
            })
        };
        Self {
            content,
            usage: None,
            conflicting_usage: false,
            done: false,
            deadline,
        }
    }

    fn accept(&mut self, data: &[u8], arrived: u64) -> Result<(), Reason> {
        let data = data.trim_ascii();
        if data == b"[DONE]" {
            self.done = true;
            return Ok(());
        }
        if data.is_empty() {
            return Ok(());
        }
        let event: Value = serde_json::from_slice(data).map_err(|_| Reason::UnsupportedProtocol)?;
        if let Some(reason) = upstream_error(&event) {
            return Err(reason);
        }
        let (is_image, accepts_usage) = match &mut self.content {
            Content::Text(output) => {
                output.accept(&event, arrived)?;
                (false, output.finish.is_some())
            }
            Content::Image(output) => (true, output.accept(&event, arrived)?),
        };
        if accepts_usage && event["usage"].is_object() {
            let usage = Usage::from_value(&event["usage"], is_image);
            if self.usage.as_ref().is_some_and(|last| {
                last.output != usage.output || last.reasoning_tokens != usage.reasoning_tokens
            }) {
                self.conflicting_usage = true;
            }
            self.usage = Some(usage);
        }
        Ok(())
    }

    pub fn finish(
        self,
        kind: CheckKind,
        duration: u64,
        digest: String,
        status: u16,
    ) -> Result<Reply, Reason> {
        if Instant::now() >= self.deadline {
            return Err(Reason::Timeout);
        }
        let mut usage = self.usage.unwrap_or_default();
        if self.conflicting_usage {
            usage.output = None;
            usage.reasoning_tokens = None;
        }
        let (text, image, performance, incomplete) = match self.content {
            Content::Text(output) => {
                if output.first.is_none() || output.finish.is_none() {
                    return Err(Reason::IncompleteResponse);
                }
                let incomplete = output.finish != Some(true) || output.refused;
                if incomplete && kind != CheckKind::HtmlDrawing {
                    return Err(Reason::IncompleteResponse);
                }
                let performance = (!incomplete).then(|| output.performance(duration, &usage));
                (output.text, None, performance, incomplete)
            }
            Content::Image(output) => {
                let (arrived, encoded) = output.final_image.ok_or(Reason::IncompleteResponse)?;
                let image = decode_raster(&encoded, self.deadline)?;
                let mut first_preview = None;
                for (arrived, candidate) in output.preview_candidates {
                    match decode_raster(&candidate, self.deadline) {
                        Ok(_) => {
                            first_preview = Some(arrived);
                            break;
                        }
                        Err(Reason::Timeout) => return Err(Reason::Timeout),
                        Err(_) => (),
                    }
                }
                let mode = if first_preview.is_some() {
                    OutputMode::ImageStream
                } else {
                    OutputMode::ImageFinal
                };
                let mut evidence = performance(mode, duration, &usage);
                evidence.first_preview_ms = first_preview;
                evidence.final_image_ms = Some(arrived);
                (
                    Zeroizing::new(String::new()),
                    Some(image),
                    Some(evidence),
                    false,
                )
            }
        };
        Ok(Reply {
            text,
            image,
            digest,
            status,
            incomplete,
            output_performance: performance,
            prompt_tokens: usage.prompt_tokens,
            cached_tokens: usage.cached_tokens,
        })
    }
}
