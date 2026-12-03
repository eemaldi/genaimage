use std::time::Duration;

use futures_util::StreamExt;
use genaimage_core::{
    extensions::{
        ChatContent, ChatDelta, ChatMessage, ChatRequest, ContextWindow, ToolCall, ToolDefinition,
    },
    HarnessError, LlmProvider,
};
use genaimage_llm::{OpenAiCompatibleProvider, OpenAiCompatibleProviderOptions};
use genaimage_test_support::{
    FakeContextConfig, FakeContextLlmServer, FakeDone, FakeShow, FAKE_CONTEXT_MODEL, GARBLED, READY,
};
use serde_json::json;

fn provider(
    server: &FakeContextLlmServer,
    context_window: Option<u32>,
) -> OpenAiCompatibleProvider {
    OpenAiCompatibleProvider::new(OpenAiCompatibleProviderOptions {
        base_url: server.base_url(),
        first_byte_timeout: Duration::from_secs(2),
        idle_timeout: Duration::from_secs(2),
        context_window,
        ..Default::default()
    })
    .expect("provider")
}

fn request_of(bytes: usize) -> ChatRequest {
    ChatRequest {
        model: FAKE_CONTEXT_MODEL.into(),
        messages: vec![ChatMessage::User(vec![ChatContent::Text(
            "x".repeat(bytes),
        )])],
        tools: Vec::new(),
    }
}

fn with_tool(mut request: ChatRequest) -> ChatRequest {
    request.tools.push(ToolDefinition {
        name: "list_checkpoints".into(),
        description: "Lists checkpoints.".into(),
        input_schema: json!({"type": "object"}),
    });
    request
}

async fn collect(
    provider: &OpenAiCompatibleProvider,
    request: ChatRequest,
) -> (String, Vec<ToolCall>, Option<HarnessError>) {
    let mut stream = provider.chat_stream(request).await.expect("stream");
    let (mut text, mut calls, mut failure) = (String::new(), Vec::new(), None);
    while let Some(delta) = stream.next().await {
        match delta {
            Ok(ChatDelta::Text(part)) => text.push_str(&part),
            Ok(ChatDelta::ToolCall(call)) => calls.push(call),
            Ok(_) => {}
            Err(error) => failure = Some(error),
        }
    }
    (text, calls, failure)
}

async fn reply(provider: &OpenAiCompatibleProvider, request: ChatRequest) -> String {
    let (text, _, failure) = collect(provider, request).await;
    assert!(failure.is_none(), "{failure:?}");
    text
}

async fn start(config: FakeContextConfig) -> FakeContextLlmServer {
    FakeContextLlmServer::start(config).await
}

#[tokio::test]
async fn the_window_grows_with_the_request_and_never_shrinks_again() {
    let server = start(FakeContextConfig::default()).await;
    let provider = provider(&server, None);
    assert_eq!(
        provider.context_window(FAKE_CONTEXT_MODEL).await.unwrap(),
        ContextWindow::Sized {
            max: 32768,
            model_max: Some(40960)
        }
    );
    for bytes in [300, 30_000, 300] {
        assert_eq!(reply(&provider, request_of(bytes)).await, READY);
    }
    let requests = server.requests();
    let sizes: Vec<_> = requests.iter().map(|request| request.num_ctx).collect();
    assert_eq!(sizes, [Some(8192), Some(16384), Some(16384)]);
    assert!(requests.iter().all(|request| !request.truncated));
}

#[tokio::test]
async fn a_request_beyond_the_automatic_limit_is_refused_unsent() {
    let server = start(FakeContextConfig::default()).await;
    let provider = provider(&server, None);
    let error = provider
        .chat_stream(request_of(120_000))
        .await
        .err()
        .expect("refused");
    assert!(matches!(&error, HarnessError::ContextWindow(message) if message.contains("32768")));
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn without_ollama_the_window_is_unknown_unless_declared() {
    let server = start(FakeContextConfig {
        ollama: false,
        ..Default::default()
    })
    .await;
    assert_eq!(
        provider(&server, None)
            .context_window(FAKE_CONTEXT_MODEL)
            .await
            .unwrap(),
        ContextWindow::Unknown
    );
    // Unknown is not guessed: a large request is sent, and the server truncates it.
    assert_eq!(
        reply(&provider(&server, None), request_of(30_000)).await,
        GARBLED
    );
    let declared = provider(&server, Some(4096));
    assert_eq!(
        declared.context_window(FAKE_CONTEXT_MODEL).await.unwrap(),
        ContextWindow::Fixed(4096)
    );
    assert!(declared.chat_stream(request_of(30_000)).await.is_err());
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn a_transient_failure_of_the_ollama_probe_is_retried_not_remembered() {
    let server = start(FakeContextConfig {
        version_failures: 1,
        ..Default::default()
    })
    .await;
    let provider = provider(&server, None);
    let error = provider
        .chat_stream(request_of(300))
        .await
        .err()
        .expect("an undecided probe is an error, not a verdict");
    assert!(
        matches!(&error, HarnessError::ContextWindow(message) if message.contains("503") && message.contains("nothing was sent")),
        "{error:?}"
    );
    assert!(server.requests().is_empty());
    assert_eq!(reply(&provider, request_of(300)).await, READY);
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].endpoint, "native");
    assert_eq!(server.version_requests(), 2);
    // Detection is now remembered.
    reply(&provider, request_of(300)).await;
    assert_eq!(server.version_requests(), 2);
}

#[tokio::test]
async fn an_unknown_model_maximum_is_stated_as_unknown_and_asked_about_only_briefly() {
    for show in [FakeShow::Missing, FakeShow::NoContextLength] {
        let server = start(FakeContextConfig {
            show,
            ..Default::default()
        })
        .await;
        let provider = provider(&server, None);
        let window = ContextWindow::Sized {
            max: 32768,
            model_max: None,
        };
        assert_eq!(
            provider.context_window(FAKE_CONTEXT_MODEL).await.unwrap(),
            window
        );
        for _ in 0..3 {
            assert_eq!(reply(&provider, request_of(300)).await, READY);
        }
        assert_eq!(server.show_requests(), 1, "{show:?}");
    }
}

#[tokio::test]
async fn a_model_maximum_below_the_floor_caps_the_window_and_refuses_what_cannot_fit() {
    let server = start(FakeContextConfig {
        model_max: 4096,
        ..Default::default()
    })
    .await;
    let provider = provider(&server, None);
    assert_eq!(
        provider.context_window(FAKE_CONTEXT_MODEL).await.unwrap(),
        ContextWindow::Sized {
            max: 4096,
            model_max: Some(4096)
        }
    );
    assert_eq!(reply(&provider, request_of(300)).await, READY);
    assert_eq!(server.requests()[0].num_ctx, Some(4096));
    let error = provider
        .chat_stream(request_of(9_000))
        .await
        .err()
        .expect("refused");
    assert!(matches!(&error, HarnessError::ContextWindow(message) if message.contains("4096")));
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn a_declared_window_above_the_model_maximum_names_the_setting_and_model() {
    let server = start(FakeContextConfig::default()).await;
    let error = provider(&server, Some(65536))
        .context_window(FAKE_CONTEXT_MODEL)
        .await
        .unwrap_err();
    assert!(
        matches!(&error, HarnessError::ContextWindow(message) if message.contains("llm.context_window") && message.contains(FAKE_CONTEXT_MODEL) && message.contains("40960")),
        "{error:?}"
    );
}

#[tokio::test]
async fn a_stream_that_reports_a_full_window_is_an_error_and_drops_its_tool_call() {
    for report in [
        FakeDone {
            reason: "length",
            prompt_eval_count: 100,
            eval_count: 10,
        },
        FakeDone {
            reason: "stop",
            prompt_eval_count: 8000,
            eval_count: 200,
        },
    ] {
        let server = start(FakeContextConfig {
            native_tool_call: true,
            native_done: Some(report),
            ..Default::default()
        })
        .await;
        let (_, calls, failure) =
            collect(&provider(&server, None), with_tool(request_of(300))).await;
        assert!(
            matches!(&failure, Some(HarnessError::ContextWindow(message)) if message.contains("8192")),
            "{failure:?}"
        );
        assert!(calls.is_empty(), "no call is left dangling after a failure");
    }
}

#[tokio::test]
async fn a_native_tool_call_keeps_exact_numbers_across_split_chunks_and_a_missing_final_newline() {
    let server = start(FakeContextConfig {
        native_tool_call: true,
        chunk_bytes: Some(7),
        trailing_newline: false,
        ..Default::default()
    })
    .await;
    let (_, calls, failure) = collect(&provider(&server, None), with_tool(request_of(300))).await;
    assert!(failure.is_none(), "{failure:?}");
    let [call] = &calls[..] else {
        panic!("{calls:?}");
    };
    assert_eq!(call.name, "list_checkpoints");
    assert!(call.id.starts_with("call_"));
    assert_eq!(
        serde_json::to_string(&call.arguments).unwrap(),
        r#"{"cfg":2.0,"seed":18446744073709551615}"#
    );
}

#[tokio::test]
async fn a_native_tool_capability_error_is_a_capability_error() {
    let server = start(FakeContextConfig {
        native_error: Some(400),
        ..Default::default()
    })
    .await;
    let error = provider(&server, None)
        .chat_stream(with_tool(request_of(300)))
        .await
        .err()
        .expect("refused");
    assert!(
        matches!(&error, HarnessError::Configuration(message) if message.contains("tool-calling capability") && message.contains(FAKE_CONTEXT_MODEL)),
        "{error:?}"
    );
}
