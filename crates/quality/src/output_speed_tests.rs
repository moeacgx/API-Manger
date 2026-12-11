use super::*;
use base64::Engine;

struct StreamingPort(Port, bool);

impl AuthorizedTargetPort for StreamingPort {
    async fn authorize(&self, binding: &ModelBinding) -> Result<AuthorizedTarget, Reason> {
        assert_eq!(*binding, self.0.binding);
        AuthorizedTarget::protocol_fixture(
            binding.clone(),
            &self.0.base,
            self.0.key.clone(),
            Capabilities {
                text: true,
                html_drawing: true,
                image_generation: true,
            },
        )?
        .with_chat_streaming(true, self.1)?
        .with_artifact_adapters(ArtifactAdapters {
            html: Some(HtmlAdapter::ChatCompletionsV1),
            image: Some(ImageAdapter::ImagesGenerateBase64PngStreamV1),
        })
    }
}

fn sse(value: Value) -> String {
    format!("data: {value}\r\n\r\n")
}

async fn streams(
    responses: Vec<Vec<String>>,
) -> (Port, tokio::task::JoinHandle<Vec<(String, Value)>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let mut requests = Vec::new();
        for chunks in responses {
            let (mut socket, _) = listener.accept().await.unwrap();
            socket.set_nodelay(true).unwrap();
            requests.push(read_request(&mut socket).await);
            let length = chunks.iter().map(String::len).sum::<usize>();
            let headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
            );
            socket.write_all(headers.as_bytes()).await.unwrap();
            for chunk in chunks {
                tokio::time::sleep(Duration::from_millis(25)).await;
                if socket.write_all(chunk.as_bytes()).await.is_err() {
                    break;
                }
            }
        }
        requests
    });
    (
        Port {
            base: format!("http://{address}/v1"),
            binding: binding("line-1", "alias-a", "canonical-a"),
            key: "test-secret-do-not-log".into(),
        },
        server,
    )
}

#[tokio::test]
async fn visible_text_excludes_first_event_and_late_usage_from_post_first_speed() {
    let (port, server) = streams(vec![vec![
        ":heartbeat\r\n\r\ndata: {}\r\n\r\n".into(),
        sse(json!({"choices":[{"delta":{"role":"assistant","reasoning_content":"hidden"}}]})),
        "data: {\"choices\":[{\"delta\":{\"content\":\"O".into(),
        "K\"},\"logprobs\":{\"content\":[{\"bytes\":[79]},{\"bytes\":[75]}]}}]}\r\n\r".into(),
        format!("\n{}{}", sse(json!({"choices":[{"delta":{"content":"!"},"logprobs":{"content":[{"bytes":[33]}]}}]})), sse(json!({"choices":[{"delta":{},"finish_reason":"stop"}]}))),
        format!("{}data: [DONE]\r\n\r\n", sse(json!({"usage":{"completion_tokens":5,"completion_tokens_details":{"reasoning_tokens":2}}}))),
    ]]).await;
    let round = QualityExecutor::new(1)
        .unwrap()
        .run_round(
            &StreamingPort(port.clone(), true),
            port.binding,
            plan(vec![check(CheckKind::Availability, 1, true)]),
            limits(1),
        )
        .await
        .unwrap();
    assert_eq!(round.requests_used, 1);
    let sample = &round.checks[0].samples[0];
    let speed = sample.output_performance.as_ref().unwrap();
    assert_eq!(speed.mode, OutputMode::TextStream);
    assert_eq!(speed.output_tokens, Some(5));
    assert_eq!(
        speed.output_token_source,
        Some(OutputTokenSource::CompletionTokens)
    );
    assert_eq!(speed.post_first_output_tokens, Some(1));
    assert!(speed.first_text_ms.unwrap() < speed.last_text_ms.unwrap());
    assert!(speed.last_text_ms.unwrap() < speed.request_duration_ms.unwrap());
    let requests = server.await.unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].1["stream_options"]["include_usage"], true);
    assert_eq!(requests[0].1["logprobs"], true);
}

#[tokio::test]
async fn streamed_html_and_image_keep_artifacts_and_independent_evidence() {
    let png = base64::engine::general_purpose::STANDARD.encode(artifacts::png_bytes(2, 2));
    let image = |kind: &str, data: &str, tokens| {
        sse(json!({"type":kind,"b64_json":data,"usage":{"output_tokens":tokens}}))
    };
    let final_image = image("image_generation.completed", &png, Some(12));
    let (port, server) = streams(vec![
        vec![
            sse(json!({"choices":[{"delta":{"tool_calls":[]}}]})),
            sse(json!({"choices":[{"delta":{"content":"<html><p>绘画"}}]})),
            format!(
                "{}data: [DONE]\r\n\r\n",
                sse(
                    json!({"choices":[{"delta":{"content":"</p></html>"},"finish_reason":"stop"}]})
                )
            ),
        ],
        vec![
            image("image_generation.partial_image", "not-a-png", Some(99)),
            image("image_generation.partial_image", &png, Some(99)),
            final_image,
        ],
        vec![sse(
            json!({"type":"image_generation.completed","b64_json":png}),
        )],
    ])
    .await;
    let store = artifacts::MemoryStore::default();
    let round = QualityExecutor::new(1)
        .unwrap()
        .run_round_with_artifacts(
            &StreamingPort(port.clone(), false),
            port.binding,
            plan(vec![
                check(CheckKind::HtmlDrawing, 1, true),
                check(CheckKind::ImageGeneration, 2, true),
                check(CheckKind::Availability, 1, true),
            ]),
            limits(3),
            &store,
        )
        .await
        .unwrap();
    assert_eq!(round.requests_used, 3);
    assert_eq!(store.0.lock().unwrap().len(), 3);
    let html = round.checks[0].samples[0]
        .output_performance
        .as_ref()
        .unwrap();
    assert!(html.first_text_ms.unwrap() < html.last_text_ms.unwrap());
    assert!(html.output_tokens.is_none());
    assert!(html.post_first_output_tokens.is_none());
    let images = &round.checks[1].samples;
    let partial = images[0].output_performance.as_ref().unwrap();
    assert_eq!(partial.mode, OutputMode::ImageStream);
    assert_eq!(partial.output_tokens, Some(12));
    assert_eq!(
        partial.output_token_source,
        Some(OutputTokenSource::OutputTokens)
    );
    assert!(partial.first_preview_ms.unwrap() < partial.final_image_ms.unwrap());
    assert!(partial.first_text_ms.is_none());
    let final_only = images[1].output_performance.as_ref().unwrap();
    assert_eq!(final_only.mode, OutputMode::ImageFinal);
    assert!(final_only.final_image_ms.is_some());
    assert!(final_only.first_preview_ms.is_none());
    assert!(final_only.output_tokens.is_none());
    assert!(!round.checks[2].samples[0].request_attempted);
    let requests = server.await.unwrap();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[1].1["partial_images"], 1);
    assert_eq!(requests[2].1["stream"], true);
}

#[tokio::test]
async fn incomplete_or_oversized_stream_has_no_sample_performance() {
    for (chunks, expected) in [
        (
            vec![
                sse(json!({"choices":[{"delta":{"content":"OK"}}]})),
                "data: [DO".into(),
            ],
            Reason::IncompleteResponse,
        ),
        (vec!["x".repeat(8193)], Reason::ResponseTooLarge),
    ] {
        let (port, server) = streams(vec![chunks]).await;
        let round = QualityExecutor::new(1)
            .unwrap()
            .run_round(
                &StreamingPort(port.clone(), false),
                port.binding,
                plan(vec![check(CheckKind::Availability, 1, true)]),
                limits(1),
            )
            .await
            .unwrap();
        let sample = &round.checks[0].samples[0];
        assert_eq!(sample.reason, expected);
        assert!(sample.output_performance.is_none());
        assert_eq!(round.requests_used, 1);
        assert_eq!(server.await.unwrap().len(), 1);
    }
}
