//! A fake local LLM server that enforces a context window the way Ollama and
//! llama.cpp do: a prompt longer than the window is silently truncated, and the
//! answer is garbled. Tests assert that no request was truncated.

use std::{
    convert::Infallible,
    net::SocketAddr,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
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

/// What `/api/show` answers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FakeShow {
    ModelMax,
    /// HTTP 404, as for a model Ollama does not know.
    Missing,
    /// A body without any `*.context_length`.
    NoContextLength,
    /// Never answers.
    Hang,
}

/// What `/api/version` always answers, once `version_failures` is used up.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FakeVersion {
    Ollama,
    /// A bare HTTP status, such as 401 from an authenticating gateway.
    Status(u16),
    /// HTTP 200 with an HTML page, as a proxy that answers every path.
    Html,
    /// Never answers.
    Hang,
}

/// The final `/api/chat` line's own report, overriding the honest one.
#[derive(Clone, Copy, Debug)]
pub struct FakeDone {
    pub reason: &'static str,
    pub prompt_eval_count: u32,
    pub eval_count: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct FakeContextConfig {
    /// Serves Ollama's `/api/version`, `/api/show` and `/api/chat`, which honours `options.num_ctx`.
    pub ollama: bool,
    /// The window of every request that does not set `num_ctx`.
    pub default_window: u32,
    /// The trained context length `/api/show` reports and `num_ctx` is clamped to.
    pub model_max: u32,
    pub show: FakeShow,
    /// `/api/version` answers HTTP 503 this many times before it answers properly.
    pub version_failures: usize,
    pub version: FakeVersion,
    /// The `finish_reason` of the OpenAI-compatible stream.
    pub openai_finish: &'static str,
    /// Splits the native stream into pieces of this many bytes.
    pub chunk_bytes: Option<usize>,
    /// Whether the last native line ends with a newline.
    pub trailing_newline: bool,
    /// Answers a native chat with a tool call instead of text.
    pub native_tool_call: bool,
    /// Fails a native chat with this HTTP status and a "does not support tools" message.
    pub native_error: Option<u16>,
    pub native_done: Option<FakeDone>,
    /// How many bytes of the prompt JSON the server counts as one token.
    pub bytes_per_token: usize,
}

impl Default for FakeContextConfig {
    fn default() -> Self {
        Self {
            ollama: true,
            default_window: 4096,
            model_max: 40960,
            show: FakeShow::ModelMax,
            version_failures: 0,
            version: FakeVersion::Ollama,
            openai_finish: "stop",
            chunk_bytes: None,
            trailing_newline: true,
            native_tool_call: false,
            native_error: None,
            native_done: None,
            bytes_per_token: 3,
        }
    }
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
    versions: Arc<AtomicUsize>,
    shows: Arc<AtomicUsize>,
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
            versions: Arc::default(),
            shows: Arc::default(),
        };
        let mut app = Router::new()
            .route("/v1/models", get(models))
            .route("/v1/chat/completions", post(openai_chat));
        if config.ollama {
            app = app
                .route("/api/version", get(version))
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

    pub fn version_requests(&self) -> usize {
        self.shared.versions.load(Ordering::SeqCst)
    }

    pub fn show_requests(&self) -> usize {
        self.shared.shows.load(Ordering::SeqCst)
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
        {"id": FAKE_CONTEXT_MODEL, "supports_tools": true, "supports_vision": true}
    ]}))
    .into_response()
}

async fn version(State(shared): State<Shared>) -> Response {
    let seen = shared.versions.fetch_add(1, Ordering::SeqCst);
    if seen < shared.config.version_failures {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    match shared.config.version {
        FakeVersion::Ollama => Json(json!({"version": "0.9.0"})).into_response(),
        FakeVersion::Status(status) => StatusCode::from_u16(status)
            .expect("valid status")
            .into_response(),
        FakeVersion::Html => (
            [(header::CONTENT_TYPE, "text/html")],
            "<html><body>gateway</body></html>",
        )
            .into_response(),
        FakeVersion::Hang => std::future::pending().await,
    }
}

async fn show(State(shared): State<Shared>) -> Response {
    shared.shows.fetch_add(1, Ordering::SeqCst);
    match shared.config.show {
        FakeShow::ModelMax => Json(json!({
            "model_info": {"general.architecture": "fake", "fake.context_length": shared.config.model_max}
        }))
        .into_response(),
        FakeShow::Missing => StatusCode::NOT_FOUND.into_response(),
        FakeShow::NoContextLength => Json(json!({"model_info": {"general.architecture": "fake"}})).into_response(),
        FakeShow::Hang => std::future::pending().await,
    }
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
    let prompt_tokens =
        u32::try_from(prompt.len().div_ceil(shared.config.bytes_per_token)).unwrap_or(u32::MAX);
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
    let frames = vec![
        format!(
            "data: {}\n\n",
            json!({"choices": [{"delta": {"content": text}, "finish_reason": null}]})
        ),
        format!(
            "data: {}\n\n",
            json!({"choices": [{"delta": {}, "finish_reason": shared.config.openai_finish}]})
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
    let truncated = record(&shared, "native", num_ctx, &body);
    if let Some(status) = shared.config.native_error {
        return (
            StatusCode::from_u16(status).expect("valid status"),
            Json(json!({"error": format!("{FAKE_CONTEXT_MODEL} does not support tools")})),
        )
            .into_response();
    }
    let message = if shared.config.native_tool_call {
        json!({"role": "assistant", "content": "", "tool_calls": [
            {"function": {"name": "list_checkpoints", "arguments": {"seed": 18446744073709551615u64, "cfg": 2.0}}}
        ]})
    } else {
        json!({"role": "assistant", "content": answer(truncated)})
    };
    let mut done = json!({"message": {"role": "assistant", "content": ""}, "done": true, "done_reason": "stop"});
    if let Some(report) = shared.config.native_done {
        done["done_reason"] = json!(report.reason);
        done["prompt_eval_count"] = json!(report.prompt_eval_count);
        done["eval_count"] = json!(report.eval_count);
    }
    let mut text = format!("{}\n{done}", json!({"message": message, "done": false}));
    if shared.config.trailing_newline {
        text.push('\n');
    }
    let pieces: Vec<String> = match shared.config.chunk_bytes {
        Some(size) => text
            .as_bytes()
            .chunks(size)
            .map(|piece| String::from_utf8_lossy(piece).into_owned())
            .collect(),
        None => vec![text],
    };
    stream_response("application/x-ndjson", pieces)
}

fn stream_response(content_type: &'static str, chunks: Vec<String>) -> Response {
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
