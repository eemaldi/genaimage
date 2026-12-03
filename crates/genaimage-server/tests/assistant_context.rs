mod common;

use common::ApiHarness;
use futures_util::StreamExt;
use genaimage_api::{
    client::{AssistantStreamEvent, Client},
    AssistantChatContent, AssistantMessageStatus, CreateAssistantConversationRequest, DoctorStatus,
    SendAssistantMessageRequest,
};
use genaimage_test_support::{
    ContextRequest, FakeContextConfig, FakeContextLlmServer, FAKE_CONTEXT_MODEL, GARBLED, READY,
};

const OLLAMA: FakeContextConfig = FakeContextConfig {
    ollama: true,
    default_window: 4096,
    model_max: 40960,
};
const PLAIN: FakeContextConfig = FakeContextConfig {
    ollama: false,
    default_window: 4096,
    model_max: 4096,
};

async fn start(
    config: FakeContextConfig,
    window: Option<&str>,
) -> (ApiHarness, FakeContextLlmServer) {
    let llm = FakeContextLlmServer::start(config).await;
    let url = llm.base_url();
    let mut env = vec![
        ("GENAIMAGE_LLM_URL", url.as_str()),
        ("GENAIMAGE_LLM_TEXT_MODEL", FAKE_CONTEXT_MODEL),
    ];
    if let Some(window) = window {
        env.push(("GENAIMAGE_LLM_CONTEXT_WINDOW", window));
    }
    let api = ApiHarness::start_with_builtin_assistant_tools(5, &env).await;
    (api, llm)
}

enum Reply {
    Text(String),
    Failed(String),
}

async fn chat(api: &ApiHarness, text: &str) -> Reply {
    let client = Client::with_base_url(&api.origin).unwrap();
    let conversation = client
        .create_assistant_conversation(&CreateAssistantConversationRequest {
            title: "Context".into(),
        })
        .await
        .unwrap();
    let mut stream = client
        .send_assistant_message(
            &conversation.id,
            &SendAssistantMessageRequest {
                content: vec![AssistantChatContent::Text(text.into())],
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let mut reply = String::new();
    while let Some(event) = stream.next().await {
        match event.unwrap() {
            AssistantStreamEvent::Delta(delta) => reply.push_str(&delta.text),
            AssistantStreamEvent::Done(done) => {
                assert_eq!(done.status, AssistantMessageStatus::Complete);
                return Reply::Text(reply);
            }
            AssistantStreamEvent::Error(error) => {
                assert_eq!(error.status, AssistantMessageStatus::Failed);
                return Reply::Failed(error.error.unwrap_or_default());
            }
            _ => {}
        }
    }
    panic!("the stream ended without a terminal event");
}

async fn context_check(api: &ApiHarness) -> (DoctorStatus, String, String) {
    let report = Client::with_base_url(&api.origin)
        .unwrap()
        .doctor()
        .await
        .unwrap();
    let check = report
        .checks
        .into_iter()
        .find(|check| check.id == "llm.context")
        .expect("llm.context check");
    (check.status, check.summary, check.fix.unwrap_or_default())
}

#[tokio::test]
async fn ollama_sizes_the_window_to_the_first_turn_instead_of_truncating() {
    let (api, llm) = start(OLLAMA, None).await;
    let Reply::Text(text) = chat(&api, "Hello").await else {
        panic!("the first turn should succeed");
    };
    assert_eq!(text, READY);
    let requests = llm.requests();
    assert_eq!(requests.len(), 1);
    let ContextRequest {
        endpoint,
        num_ctx,
        prompt_tokens,
        truncated,
        tools,
        ..
    } = &requests[0];
    assert_eq!(*endpoint, "native");
    assert!(*tools > 20, "the whole tool set is sent: {tools}");
    assert!(
        *prompt_tokens > OLLAMA.default_window,
        "the first turn is larger than Ollama's default window: {prompt_tokens}"
    );
    assert!(!truncated);
    assert!(num_ctx.unwrap() >= *prompt_tokens && num_ctx.unwrap() <= OLLAMA.model_max);
    let (status, summary, _) = context_check(&api).await;
    assert_eq!(status, DoctorStatus::Ok, "{summary}");
    api.shutdown().await;
}

#[tokio::test]
async fn an_explicit_window_is_sent_to_ollama_as_num_ctx() {
    let (api, llm) = start(OLLAMA, Some("12288")).await;
    assert!(matches!(chat(&api, "Hello").await, Reply::Text(text) if text == READY));
    let requests = llm.requests();
    assert_eq!(requests[0].num_ctx, Some(12288));
    assert!(requests.iter().all(|request| !request.truncated));
    api.shutdown().await;
}

#[tokio::test]
async fn a_window_too_small_for_the_first_turn_is_refused_before_anything_is_sent() {
    let (api, llm) = start(OLLAMA, Some("4096")).await;
    let Reply::Failed(error) = chat(&api, "Hello").await else {
        panic!("a request that cannot fit must fail");
    };
    assert!(error.contains("llm.context_window"), "{error}");
    assert!(error.contains("Nothing was sent"), "{error}");
    assert!(llm.requests().is_empty());
    let (status, summary, fix) = context_check(&api).await;
    assert_eq!(status, DoctorStatus::Error, "{summary}");
    assert!(fix.contains("llm.context_window"), "{fix}");
    api.shutdown().await;
}

#[tokio::test]
async fn a_window_above_the_models_maximum_is_an_error_not_a_clamp() {
    let (api, llm) = start(OLLAMA, Some("65536")).await;
    let Reply::Failed(error) = chat(&api, "Hello").await else {
        panic!("an impossible window must fail");
    };
    assert!(error.contains("at most 40960"), "{error}");
    assert!(llm.requests().is_empty());
    let (status, summary, _) = context_check(&api).await;
    assert_eq!(status, DoctorStatus::Error, "{summary}");
    api.shutdown().await;
}

#[tokio::test]
async fn a_declared_window_guards_a_server_whose_context_cannot_be_set() {
    let (api, llm) = start(PLAIN, Some("4096")).await;
    let Reply::Failed(error) = chat(&api, "Hello").await else {
        panic!("a request that cannot fit must fail");
    };
    assert!(error.contains("llm.context_window"), "{error}");
    assert!(llm.requests().is_empty());
    api.shutdown().await;

    let large = FakeContextConfig {
        default_window: 32768,
        model_max: 32768,
        ..PLAIN
    };
    let (api, llm) = start(large, Some("32768")).await;
    assert!(matches!(chat(&api, "Hello").await, Reply::Text(text) if text == READY));
    let requests = llm.requests();
    assert_eq!(requests[0].endpoint, "openai");
    assert!(!requests[0].truncated);
    let (status, summary, _) = context_check(&api).await;
    assert_eq!(status, DoctorStatus::Ok, "{summary}");
    api.shutdown().await;
}

#[tokio::test]
async fn an_unknown_window_is_reported_by_the_doctor_never_guessed() {
    let (api, llm) = start(PLAIN, None).await;
    let (status, summary, fix) = context_check(&api).await;
    assert_eq!(status, DoctorStatus::Warning, "{summary}");
    assert!(summary.contains("unknown"), "{summary}");
    assert!(fix.contains("llm.context_window"), "{fix}");
    // Nothing is claimed about a window that is unknown: the request is sent as before.
    let Reply::Text(text) = chat(&api, "Hello").await else {
        panic!("an unknown window must not block the chat");
    };
    assert_eq!(text, GARBLED, "this fake truncates silently at 4096 tokens");
    assert!(llm.requests()[0].truncated);
    api.shutdown().await;
}

#[tokio::test]
#[ignore = "requires a local Ollama server; excluded from CI"]
async fn live_ollama_first_turn_gets_a_window_that_holds_it() {
    if std::env::var("GENAIMAGE_LIVE_LLM").ok().as_deref() != Some("1") {
        return;
    }
    let base = std::env::var("GENAIMAGE_LIVE_LLM_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:11434/v1".into());
    assert!(
        base.starts_with("http://127.0.0.1:") || base.starts_with("http://localhost:"),
        "the live test refuses a non-loopback host"
    );
    let model = std::env::var("GENAIMAGE_LIVE_LLM_TEXT_MODEL")
        .expect("set GENAIMAGE_LIVE_LLM_TEXT_MODEL for a live test");
    let api = ApiHarness::start_with_builtin_assistant_tools(
        30,
        &[
            ("GENAIMAGE_LLM_URL", base.as_str()),
            ("GENAIMAGE_LLM_TEXT_MODEL", model.as_str()),
        ],
    )
    .await;
    let (status, summary, _) = context_check(&api).await;
    assert_eq!(status, DoctorStatus::Ok, "{summary}");
    if let Reply::Failed(error) = chat(&api, "Say hello in one short sentence.").await {
        panic!("the first turn failed: {error}");
    }
    let loaded: serde_json::Value = reqwest::get(base.replace("/v1", "/api/ps"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let window = loaded["models"]
        .as_array()
        .and_then(|models| {
            models
                .iter()
                .find(|loaded| loaded["name"] == model.as_str())
        })
        .and_then(|loaded| loaded["context_length"].as_u64())
        .expect("the model is loaded");
    assert!(
        window >= 8192,
        "Ollama loaded the model with {window} tokens"
    );
    api.shutdown().await;
}
