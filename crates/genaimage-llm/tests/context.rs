use std::time::Duration;

use futures_util::StreamExt;
use genaimage_core::{
    extensions::{ChatContent, ChatDelta, ChatMessage, ChatRequest, ContextWindow},
    HarnessError, LlmProvider,
};
use genaimage_llm::{OpenAiCompatibleProvider, OpenAiCompatibleProviderOptions};
use genaimage_test_support::{
    FakeContextConfig, FakeContextLlmServer, FAKE_CONTEXT_MODEL, GARBLED, READY,
};

const OLLAMA: FakeContextConfig = FakeContextConfig {
    ollama: true,
    default_window: 4096,
    model_max: 40960,
};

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

async fn reply(provider: &OpenAiCompatibleProvider, request: ChatRequest) -> String {
    let mut stream = provider.chat_stream(request).await.expect("stream");
    let mut text = String::new();
    while let Some(delta) = stream.next().await {
        if let ChatDelta::Text(part) = delta.expect("delta") {
            text.push_str(&part);
        }
    }
    text
}

#[tokio::test]
async fn the_window_grows_with_the_request_and_never_shrinks_again() {
    let server = FakeContextLlmServer::start(OLLAMA).await;
    let provider = provider(&server, None);
    assert_eq!(
        provider.context_window(FAKE_CONTEXT_MODEL).await.unwrap(),
        ContextWindow::Sized { max: 32768 }
    );
    for bytes in [300, 30_000, 300] {
        assert_eq!(reply(&provider, request_of(bytes)).await, READY);
    }
    let sizes: Vec<_> = server
        .requests()
        .iter()
        .map(|request| request.num_ctx)
        .collect();
    assert_eq!(sizes, [Some(8192), Some(16384), Some(16384)]);
}

#[tokio::test]
async fn a_request_beyond_the_automatic_limit_is_refused_unsent() {
    let server = FakeContextLlmServer::start(OLLAMA).await;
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
    let plain = FakeContextConfig {
        ollama: false,
        ..OLLAMA
    };
    let server = FakeContextLlmServer::start(plain).await;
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
