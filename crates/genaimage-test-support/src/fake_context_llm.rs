//! A fake local LLM server that enforces a context window the way Ollama and
//! llama.cpp do: a prompt longer than the window is silently truncated, and the
//! answer is garbled. Tests assert that no request was truncated.

use std::{
    convert::Infallible,
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use axum::{
    body::{Body, Bytes},
    extract::State,
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use futures_util::stream;
use serde_json::{json, Value};
use tokio::net::TcpListener;

pub const FAKE_CONTEXT_MODEL: &str = "ctx-model";
pub const READY: &str = "ready";
pub const GARBLED: &str = "I cannot tell what you asked.";

#[derive(Clone, Copy, Debug)]
pub struct FakeContextConfig {
    /// Serves Ollama's `/api/version`, `/api/show` and `/api/chat`, which honours `options.num_ctx`.
    pub ollama: bool,
    /// The window of every request that does not set `num_ctx`.
    pub default_window: u32,
    /// The trained context length `/api/show` reports and `num_ctx` is clamped to.
    pub model_max: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextRequest {
    pub endpoint: &'static str,
    pub num_ctx: Option<u32>,
    pub window: u32,
    /// The server's own count of the prompt (messages and tools).
    pub prompt_tokens: u32,
    pub truncated: bool,
    pub tools: usize,
}

#[derive(Clone)]
struct Shared {
    config: FakeContextConfig,
    requests: Arc<Mutex<Vec<ContextRequest>>>,
}

pub struct FakeContextLlmServer {
    address: SocketAddr,
    shared: Shared,
    task: tokio::task::JoinHandle<()>,
}

impl FakeContextLlmServer {
    pub async fn start(config: FakeContextConfig) -> Self {
        let shared = Shared {
            config,
            requests: Arc::default(),
        };
        let mut app = Router::new()
            .route("/v1/models", get(models))
            .route("/v1/chat/completions", post(openai_chat));
        if config.ollama {
            app = app
                .route(
                    "/api/version",
                    get(|| async { Json(json!({"version": "0.9.0"})) }),
                )
                .route("/api/show", post(show))
                .route("/api/chat", post(native_chat));
        }
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind fake context LLM");
        let address = listener.local_addr().expect("listener address");
        let app = app.with_state(shared.clone());
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("fake context LLM");
        });
        Self {
            address,
            shared,
            task,
        }
    }

    pub fn base_url(&self) -> String {
        format!("http://{}/v1", self.address)
    }

    pub fn requests(&self) -> Vec<ContextRequest> {
        self.shared.requests.lock().expect("request lock").clone()
    }
}

impl Drop for FakeContextLlmServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn models() -> Response {
    Json(json!({"object": "list", "data": [
        {"id": FAKE_CONTEXT_MODEL, "supports_tools": true, "supports_vision": false}
    ]}))
    .into_response()
}

async fn show(State(shared): State<Shared>) -> Response {
    Json(json!({
        "model_info": {"general.architecture": "fake", "fake.context_length": shared.config.model_max}
    }))
    .into_response()
}

fn record(shared: &Shared, endpoint: &'static str, num_ctx: Option<u32>, body: &Value) -> bool {
    let window = num_ctx
        .unwrap_or(shared.config.default_window)
        .min(shared.config.model_max);
    let prompt = format!(
        "{}{}",
        body["messages"],
        body.get("tools").unwrap_or(&Value::Null)
    );
    let prompt_tokens = u32::try_from(prompt.len().div_ceil(4)).unwrap_or(u32::MAX);
    let truncated = prompt_tokens > window;
    shared
        .requests
        .lock()
        .expect("request lock")
        .push(ContextRequest {
            endpoint,
            num_ctx,
            window,
            prompt_tokens,
            truncated,
            tools: body["tools"].as_array().map_or(0, Vec::len),
        });
    truncated
}

fn answer(truncated: bool) -> &'static str {
    if truncated {
        GARBLED
    } else {
        READY
    }
}

async fn openai_chat(State(shared): State<Shared>, Json(body): Json<Value>) -> Response {
    let text = answer(record(&shared, "openai", None, &body));
    let frames = [
        format!(
            "data: {}\n\n",
            json!({"choices": [{"delta": {"content": text}, "finish_reason": null}]})
        ),
        format!(
            "data: {}\n\n",
            json!({"choices": [{"delta": {}, "finish_reason": "stop"}]})
        ),
        "data: [DONE]\n\n".to_owned(),
    ];
    stream_response("text/event-stream", frames)
}

async fn native_chat(State(shared): State<Shared>, Json(body): Json<Value>) -> Response {
    let num_ctx = body
        .pointer("/options/num_ctx")
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok());
    let text = answer(record(&shared, "native", num_ctx, &body));
    let lines = [
        format!(
            "{}\n",
            json!({"message": {"role": "assistant", "content": text}, "done": false})
        ),
        format!(
            "{}\n",
            json!({"message": {"role": "assistant", "content": ""}, "done": true, "done_reason": "stop"})
        ),
    ];
    stream_response("application/x-ndjson", lines)
}

fn stream_response<const N: usize>(content_type: &'static str, chunks: [String; N]) -> Response {
    let body = Body::from_stream(stream::iter(
        chunks
            .into_iter()
            .map(|chunk| Ok::<_, Infallible>(Bytes::from(chunk))),
    ));
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .body(body)
        .expect("fake context LLM response")
}
