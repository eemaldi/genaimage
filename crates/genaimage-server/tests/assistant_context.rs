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

fn ollama() -> FakeContextConfig {
    FakeContextConfig::default()
}

fn plain() -> FakeContextConfig {
    FakeContextConfig {
        ollama: false,
        ..Default::default()
    }
}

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
    let (api, llm) = start(ollama(), None).await;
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
        *prompt_tokens > ollama().default_window,
        "the first turn is larger than Ollama's default window: {prompt_tokens}"
    );
    assert!(!truncated);
    // The fake counts three bytes per token, the strictest realistic rate, so an
    // estimator that under-estimates would leave no room for the reserved answer.
    assert!(
        num_ctx.unwrap() >= *prompt_tokens + genaimage_core::llm_context::OUTPUT_RESERVE_TOKENS
            && num_ctx.unwrap() <= ollama().model_max
    );
    let (status, summary, _) = context_check(&api).await;
    assert_eq!(status, DoctorStatus::Ok, "{summary}");
    api.shutdown().await;
}

#[tokio::test]
async fn an_explicit_window_is_sent_to_ollama_as_num_ctx() {
    let (api, llm) = start(ollama(), Some("12288")).await;
    assert!(matches!(chat(&api, "Hello").await, Reply::Text(text) if text == READY));
    let requests = llm.requests();
    assert_eq!(requests[0].num_ctx, Some(12288));
    assert!(requests.iter().all(|request| !request.truncated));
    api.shutdown().await;
}

#[tokio::test]
async fn a_window_too_small_for_the_first_turn_is_refused_before_anything_is_sent() {
    let (api, llm) = start(ollama(), Some("4096")).await;
    let Reply::Failed(error) = chat(&api, "Hello").await else {
        panic!("a request that cannot fit must fail");
    };
    assert!(error.contains("llm.context_window"), "{error}");
    assert!(error.contains("Nothing was sent"), "{error}");
    assert!(llm.requests().is_empty());
    // A reloaded conversation keeps the same actionable text, not a generic one.
    let listed: serde_json::Value = api.get_json("/api/v1/assistant/conversations").await;
    let id = listed["conversations"][0]["id"].as_str().unwrap();
    let detail: serde_json::Value = api
        .get_json(&format!("/api/v1/assistant/conversations/{id}"))
        .await;
    let stored = detail["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|message| message["error"].as_str())
        .expect("the failed turn is stored with its error");
    assert!(stored.contains("llm.context_window"), "{stored}");
    let (status, summary, fix) = context_check(&api).await;
    assert_eq!(status, DoctorStatus::Error, "{summary}");
    assert!(fix.contains("llm.context_window"), "{fix}");
    api.shutdown().await;
}

#[tokio::test]
async fn a_window_above_the_models_maximum_is_an_error_not_a_clamp() {
    let (api, llm) = start(ollama(), Some("65536")).await;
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
    let (api, llm) = start(plain(), Some("4096")).await;
    let Reply::Failed(error) = chat(&api, "Hello").await else {
        panic!("a request that cannot fit must fail");
    };
    assert!(error.contains("llm.context_window"), "{error}");
    assert!(llm.requests().is_empty());
    api.shutdown().await;

    let large = FakeContextConfig {
        default_window: 32768,
        model_max: 32768,
        ..plain()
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
    let (api, llm) = start(plain(), None).await;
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

#[tokio::test]
async fn an_unknown_model_maximum_is_a_doctor_warning_not_an_ok() {
    let config = FakeContextConfig {
        show: genaimage_test_support::FakeShow::Missing,
        ..ollama()
    };
    let (api, llm) = start(config, None).await;
    let (status, summary, fix) = context_check(&api).await;
    assert_eq!(status, DoctorStatus::Warning, "{summary}");
    assert!(
        summary.contains("maximum is unknown") && summary.contains("32768"),
        "{summary}"
    );
    assert!(fix.contains("llm.context_window"), "{fix}");
    assert!(matches!(chat(&api, "Hello").await, Reply::Text(text) if text == READY));
    assert!(llm.requests().iter().all(|request| !request.truncated));
    api.shutdown().await;
}

#[tokio::test]
async fn the_doctor_sizes_the_system_prompt_in_use_not_the_shipped_one() {
    let (api, _llm) = start(ollama(), None).await;
    let (status, summary, _) = context_check(&api).await;
    assert_eq!(status, DoctorStatus::Ok, "{summary}");
    let prompts = api
        .core
        .config()
        .data_dir()
        .join("assistant")
        .join("prompts");
    std::fs::create_dir_all(&prompts).unwrap();
    std::fs::write(prompts.join("system.md"), "You are terse. ".repeat(9_000)).unwrap();
    let (status, summary, fix) = context_check(&api).await;
    assert_eq!(status, DoctorStatus::Error, "{summary}");
    assert!(
        fix.contains("llm.context_window") || fix.contains("llm.text_model"),
        "{fix}"
    );
    // The doctor wrote nothing over the edited prompt.
    assert!(std::fs::read_to_string(prompts.join("system.md"))
        .unwrap()
        .starts_with("You are terse."));
    api.shutdown().await;
}

async fn problem_detail(response: reqwest::Response) -> String {
    assert_eq!(response.status(), reqwest::StatusCode::UNPROCESSABLE_ENTITY);
    let problem: serde_json::Value = response.json().await.unwrap();
    problem["detail"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn prompt_assist_and_suggestions_show_the_context_error_as_a_422() {
    let (api, llm) = start(plain(), Some("2048")).await;
    common::install_workflow(&api);
    let assist = api
        .request(reqwest::Method::POST, "/api/v1/assistant/prompt")
        .json(&serde_json::json!({"mode": "expand", "prompt": "a lighthouse"}))
        .send()
        .await
        .unwrap();
    let detail = problem_detail(assist).await;
    assert!(detail.contains("llm.context_window"), "{detail}");
    let suggest = api
        .request(reqwest::Method::POST, "/api/v1/assistant/suggest")
        .json(&serde_json::json!({"intent": "a portrait"}))
        .send()
        .await
        .unwrap();
    let detail = problem_detail(suggest).await;
    assert!(detail.contains("llm.context_window"), "{detail}");
    assert!(llm.requests().is_empty());
    api.shutdown().await;
}

#[tokio::test]
async fn a_first_turn_that_cannot_be_built_is_reported_with_its_cause() {
    let (api, _llm) = start(ollama(), None).await;
    let assistant = api.core.config().data_dir().join("assistant");
    std::fs::create_dir_all(&assistant).unwrap();
    std::fs::write(assistant.join("prompts"), "not a directory").unwrap();
    let (status, summary, fix) = context_check(&api).await;
    assert_eq!(status, DoctorStatus::Error, "{summary}");
    assert!(
        summary.contains("could not be sized") && summary.contains("prompts"),
        "{summary}"
    );
    assert!(fix.contains("assistant_prompts"), "{fix}");
    api.shutdown().await;
}
