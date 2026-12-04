//! Ollama-native chat (`/api/chat`), used only to send `options.num_ctx`.
//!
//! The OpenAI-compatible endpoint cannot set the context window, so Ollama
//! silently truncates a prompt longer than its default. The native endpoint
//! takes the same messages, tools and images and streams newline-delimited JSON.

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::Duration,
};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use futures_util::stream;
use genaimage_core::{
    extensions::{
        ChatContent, ChatDelta, ChatMessage, ChatRequest, ChatStream, ContextWindow, ToolCall,
    },
    llm_context::{overflow_error, required_tokens},
    HarnessError, Result,
};
use reqwest::{Response, Url};
use serde_json::{json, Value};
use tokio::time::Instant;

use super::{
    map_request_error, ollama, provider_error, read_limited_body, truncate,
    OpenAiCompatibleProvider, MAX_PENDING_TOOL_CALLS, MAX_SSE_EVENT_BYTES, MAX_TOOL_ARGUMENT_BYTES,
};

pub(crate) fn encode_request(request: &ChatRequest, num_ctx: u32) -> Result<Value> {
    let mut call_names = std::collections::HashMap::new();
    let messages: Vec<Value> = request
        .messages
        .iter()
        .map(|message| match message {
            ChatMessage::System(text) => json!({ "role": "system", "content": text }),
            ChatMessage::User(parts) => {
                let text = parts
                    .iter()
                    .filter_map(|part| match part {
                        ChatContent::Text(text) => Some(text.as_str()),
                        ChatContent::Image { .. } => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let images: Vec<String> = parts
                    .iter()
                    .filter_map(|part| match part {
                        ChatContent::Image { bytes, .. } => Some(STANDARD.encode(bytes)),
                        ChatContent::Text(_) => None,
                    })
                    .collect();
                let mut message = json!({ "role": "user", "content": text });
                if !images.is_empty() {
                    message["images"] = json!(images);
                }
                message
            }
            ChatMessage::Assistant { text, tool_calls } => {
                let mut message = json!({ "role": "assistant", "content": text });
                if !tool_calls.is_empty() {
                    for call in tool_calls {
                        call_names.insert(call.id.clone(), call.name.clone());
                    }
                    message["tool_calls"] = tool_calls
                        .iter()
                        .map(|call| {
                            json!({
                                "id": call.id,
                                "function": { "name": call.name, "arguments": call.arguments }
                            })
                        })
                        .collect();
                }
                message
            }
            ChatMessage::Tool { call_id, result } => {
                let mut message = json!({
                    "role": "tool",
                    "content": result.as_str().map(str::to_owned).unwrap_or_else(|| result.to_string())
                });
                if let Some(name) = call_names.get(call_id) {
                    message["tool_name"] = json!(name);
                }
                message
            }
        })
        .collect();
    let mut body = json!({
        "model": request.model,
        "messages": messages,
        "stream": true,
        "options": { "num_ctx": num_ctx },
    });
    if !request.tools.is_empty() {
        body["tools"] = request
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "type": "function",
                    "function": {
                        "name": tool.name,
                        "description": tool.description,
                        "parameters": tool.input_schema
                    }
                })
            })
            .collect();
    }
    Ok(body)
}

struct State {
    response: Response,
    buffer: Vec<u8>,
    pending: VecDeque<Result<ChatDelta>>,
    parser: Parser,
    idle_timeout: Duration,
}

pub(crate) fn decode_stream(
    response: Response,
    model: String,
    num_ctx: u32,
    idle_timeout: Duration,
    api_key: Option<String>,
) -> ChatStream {
    let state = State {
        response,
        buffer: Vec::new(),
        pending: VecDeque::new(),
        parser: Parser::new(model, num_ctx, api_key),
        idle_timeout,
    };
    Box::pin(stream::unfold(Some(state), |state| async move {
        let mut state = state?;
        loop {
            if let Some(item) = state.pending.pop_front() {
                return Some((item, Some(state)));
            }
            if state.parser.ended {
                return None;
            }
            if let Some(end) = state.buffer.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = state.buffer.drain(..=end).collect();
                state.pending.extend(state.parser.line(&line));
                continue;
            }
            if state.buffer.len() > MAX_SSE_EVENT_BYTES {
                let error = state.parser.fail(format!(
                    "a stream line exceeds the {MAX_SSE_EVENT_BYTES} byte limit"
                ));
                state.pending.push_back(Err(error));
                continue;
            }
            match tokio::time::timeout(state.idle_timeout, state.response.chunk()).await {
                Ok(Ok(Some(chunk))) => state.buffer.extend_from_slice(&chunk),
                Ok(Ok(None)) => {
                    let rest = std::mem::take(&mut state.buffer);
                    state.pending.extend(state.parser.line(&rest));
                    if !state.parser.ended {
                        let error = state.parser.fail("the stream ended without a done message");
                        state.pending.push_back(Err(error));
                    }
                }
                Ok(Err(error)) => {
                    let error = state.parser.fail(format!("the stream broke: {error}"));
                    state.pending.push_back(Err(error));
                }
                Err(_) => {
                    let error = state.parser.fail(format!(
                        "stream idle for {} ms",
                        state.idle_timeout.as_millis()
                    ));
                    state.pending.push_back(Err(error));
                }
            }
        }
    }))
}

struct Parser {
    model: String,
    num_ctx: u32,
    api_key: Option<String>,
    /// Tool calls are held until the stream completes, as `/v1` does, so a
    /// failed stream leaves no dangling call in the history.
    calls: Vec<ToolCall>,
    ended: bool,
}

impl Parser {
    fn new(model: String, num_ctx: u32, api_key: Option<String>) -> Self {
        Self {
            model,
            num_ctx,
            api_key,
            calls: Vec::new(),
            ended: false,
        }
    }

    fn fail(&mut self, message: impl Into<String>) -> HarnessError {
        self.ended = true;
        self.calls.clear();
        provider_error(
            format!(
                "malformed Ollama stream for model '{}': {}",
                self.model,
                message.into()
            ),
            self.api_key.as_deref(),
        )
    }

    /// The stream reports that the window was exhausted. Whatever was streamed
    /// may rest on a truncated prompt, so it is never a normal completion.
    fn window_exhausted(&mut self, evidence: String) -> HarnessError {
        self.ended = true;
        self.calls.clear();
        HarnessError::ContextWindow(format!(
            "Ollama reports that model '{}' used its whole {}-token context window ({evidence}), so the prompt may have been truncated or the answer cut short. Raise `llm.context_window` if the model supports it, or continue in a new conversation.",
            self.model, self.num_ctx
        ))
    }

    fn line(&mut self, line: &[u8]) -> Vec<Result<ChatDelta>> {
        if self.ended {
            return Vec::new();
        }
        if line.len() > MAX_SSE_EVENT_BYTES + 1 {
            return vec![Err(self.fail(format!(
                "a stream line exceeds the {MAX_SSE_EVENT_BYTES} byte limit"
            )))];
        }
        let line = line.trim_ascii();
        if line.is_empty() {
            return Vec::new();
        }
        let chunk: Value = match serde_json::from_slice(line) {
            Ok(chunk) => chunk,
            Err(error) => return vec![Err(self.fail(format!("invalid JSON ({error})")))],
        };
        if let Some(error) = chunk.get("error").and_then(Value::as_str) {
            self.ended = true;
            self.calls.clear();
            return vec![Err(provider_error(
                format!(
                    "Ollama reported an error for model '{}': {}",
                    self.model,
                    truncate(error, 1024)
                ),
                self.api_key.as_deref(),
            ))];
        }
        let mut output = Vec::new();
        if let Some(message) = chunk.get("message") {
            if let Some(text) = message
                .get("content")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
            {
                output.push(Ok(ChatDelta::Text(text.to_owned())));
            }
            for call in message
                .get("tool_calls")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                match self.tool_call(call) {
                    Ok(call) => self.calls.push(call),
                    Err(error) => {
                        output.push(Err(error));
                        return output;
                    }
                }
            }
            if self.calls.len() > MAX_PENDING_TOOL_CALLS {
                output.push(Err(self.fail(format!(
                    "more than {MAX_PENDING_TOOL_CALLS} tool calls in one reply"
                ))));
                return output;
            }
        }
        if chunk.get("done").and_then(Value::as_bool) == Some(true) {
            self.ended = true;
            let count = |key| chunk.get(key).and_then(Value::as_u64).unwrap_or(0);
            let used = count("prompt_eval_count").saturating_add(count("eval_count"));
            if chunk.get("done_reason").and_then(Value::as_str) == Some("length") {
                output.push(Err(
                    self.window_exhausted("done_reason is 'length'".to_owned())
                ));
            } else if used >= u64::from(self.num_ctx) {
                output.push(Err(
                    self.window_exhausted(format!("{used} tokens evaluated and generated"))
                ));
            } else {
                output.extend(
                    std::mem::take(&mut self.calls)
                        .into_iter()
                        .map(|call| Ok(ChatDelta::ToolCall(call))),
                );
            }
        }
        output
    }

    fn tool_call(&mut self, call: &Value) -> Result<ToolCall> {
        let function = call.get("function");
        let name = function
            .and_then(|function| function.get("name"))
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| self.fail("a tool call has no function name"))?;
        let arguments = match function.and_then(|function| function.get("arguments")) {
            None | Some(Value::Null) => json!({}),
            Some(Value::String(text)) => serde_json::from_str(text).map_err(|error| {
                self.fail(format!(
                    "tool call '{name}' has invalid JSON arguments ({error})"
                ))
            })?,
            Some(arguments) => arguments.clone(),
        };
        let arguments = match arguments {
            Value::Null => json!({}),
            Value::Object(_) => arguments,
            _ => {
                return Err(self.fail(format!(
                    "tool call '{name}' arguments are not a JSON object"
                )))
            }
        };
        if arguments.to_string().len() > MAX_TOOL_ARGUMENT_BYTES {
            return Err(self.fail(format!(
                "tool call '{name}' arguments exceed the {MAX_TOOL_ARGUMENT_BYTES} byte limit"
            )));
        }
        let id = call
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map_or_else(
                || format!("call_{}", uuid::Uuid::new_v4().simple()),
                str::to_owned,
            );
        Ok(ToolCall {
            id,
            name: name.to_owned(),
            arguments,
        })
    }
}

/// The context a model can hold is never guessed, so an automatic window is
/// capped: it grows memory use, and Ollama reloads the model when it changes.
const AUTO_CONTEXT_CAP: u32 = 32_768;
const AUTO_CONTEXT_FLOOR: u32 = 8_192;
const MAX_SHOW_BODY_BYTES: usize = 4 * 1024 * 1024;

/// How long a model's unknown maximum is remembered, so `/api/show` is not
/// asked again on every request.
const UNKNOWN_LIMIT_TTL: Duration = Duration::from_secs(30);
const MAX_REMEMBERED_MODELS: usize = 64;
pub(crate) const METADATA_TIMEOUT: Duration = Duration::from_secs(5);

/// What the provider has learned about an Ollama endpoint. Only a positive
/// detection and a definitive "not Ollama" answer are kept for good, so a
/// transient failure never turns truncation protection off.
#[derive(Default)]
pub(crate) struct OllamaState {
    origin: tokio::sync::OnceCell<Url>,
    not_ollama: AtomicBool,
    limits: Mutex<HashMap<String, u32>>,
    unknown_limits: Mutex<HashMap<String, Instant>>,
    sent: Mutex<HashMap<String, u32>>,
}

impl OpenAiCompatibleProvider {
    /// The native API origin when the endpoint is Ollama. `None` means it is
    /// not, or that no native API can be derived from `llm.base_url`.
    async fn ollama_origin(&self) -> Result<Option<&Url>> {
        if let Some(origin) = self.ollama.origin.get() {
            return Ok(Some(origin));
        }
        if self.ollama.not_ollama.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let Some(origin) = ollama::native_base(&self.base_url) else {
            return Ok(None);
        };
        if self.probe_ollama(&origin).await? {
            let _ = self.ollama.origin.set(origin);
            return Ok(self.ollama.origin.get());
        }
        self.ollama.not_ollama.store(true, Ordering::Relaxed);
        Ok(None)
    }

    /// `true` for Ollama. `false` for a definitive answer that this is not
    /// Ollama: a gateway or proxy that answers `/api/version` with a 2xx that is
    /// not a version, or with a 4xx other than 408 and 429. A 5xx, 408, 429, a
    /// timeout or a transport error is undecided and is an error, never a verdict.
    async fn probe_ollama(&self, origin: &Url) -> Result<bool> {
        let undecided = |reason: String| {
            HarnessError::ContextWindow(format!(
                "Could not tell whether {} is an Ollama server ({reason}), so its context window cannot be sized or guarded and nothing was sent. Try again; if the server stays unreliable, check it and `llm.base_url`.",
                self.base_url
            ))
        };
        let url = origin.join("api/version").map_err(HarnessError::Url)?;
        let limit = self.metadata_timeout();
        let fetched = tokio::time::timeout(limit, async {
            let response = self
                .request(&self.connection().await?.http, reqwest::Method::GET, url)
                .header(reqwest::header::ACCEPT, "application/json")
                .send()
                .await
                .map_err(|error| map_request_error(error, self.options.api_key.as_deref()))?;
            let status = response.status();
            if !status.is_success() {
                return Ok((status, None));
            }
            let body = read_limited_body(
                response,
                limit,
                16 * 1024,
                "Ollama version",
                self.options.api_key.as_deref(),
            )
            .await?;
            Ok::<_, HarnessError>((status, Some(body)))
        })
        .await
        .map_err(|_| {
            undecided(format!(
                "GET /api/version took longer than {} s",
                limit.as_secs()
            ))
        })??;
        let (status, body) = fetched;
        match body {
            Some(body) => Ok(serde_json::from_slice::<Value>(&body)
                .is_ok_and(|value| value.get("version").is_some_and(Value::is_string))),
            None if status.is_client_error() && !matches!(status.as_u16(), 408 | 429) => Ok(false),
            None if status.as_u16() == 501 => Ok(false),
            None => Err(undecided(format!(
                "GET /api/version returned HTTP {status}"
            ))),
        }
    }

    /// How long a metadata call (`/api/version`, `/api/show`) may take: it is
    /// cheap, so it never waits for a full request timeout.
    pub(crate) fn metadata_timeout(&self) -> Duration {
        self.options.first_byte_timeout.min(METADATA_TIMEOUT)
    }

    /// The model's trained context length from `/api/show`; `None` when Ollama
    /// does not say, which is remembered briefly.
    async fn ollama_model_limit(&self, origin: &Url, model: &str) -> Result<Option<u32>> {
        if let Some(limit) = lock(&self.ollama.limits).get(model) {
            return Ok(Some(*limit));
        }
        if lock(&self.ollama.unknown_limits)
            .get(model)
            .is_some_and(|at| at.elapsed() < UNKNOWN_LIMIT_TTL)
        {
            return Ok(None);
        }
        let limit = self.show_context_length(origin, model).await?;
        match limit {
            Some(limit) => {
                lock(&self.ollama.limits).insert(model.to_owned(), limit);
            }
            None => {
                let mut unknown = lock(&self.ollama.unknown_limits);
                if unknown.len() >= MAX_REMEMBERED_MODELS {
                    unknown.clear();
                }
                unknown.insert(model.to_owned(), Instant::now());
            }
        }
        Ok(limit)
    }

    /// A hung `/api/show` is "unknown", not a reason to block the chat.
    async fn show_context_length(&self, origin: &Url, model: &str) -> Result<Option<u32>> {
        tokio::time::timeout(self.metadata_timeout(), self.show_body(origin, model))
            .await
            .unwrap_or(Ok(None))
    }

    async fn show_body(&self, origin: &Url, model: &str) -> Result<Option<u32>> {
        let response = self
            .request(
                &self.connection().await?.http,
                reqwest::Method::POST,
                origin.join("api/show").map_err(HarnessError::Url)?,
            )
            .header(reqwest::header::ACCEPT, "application/json")
            .json(&json!({ "model": model }))
            .send()
            .await
            .map_err(|error| map_request_error(error, self.options.api_key.as_deref()))?;
        if !response.status().is_success() {
            return Ok(None);
        }
        let body = read_limited_body(
            response,
            self.metadata_timeout(),
            MAX_SHOW_BODY_BYTES,
            "Ollama model details",
            self.options.api_key.as_deref(),
        )
        .await?;
        Ok(serde_json::from_slice::<Value>(&body)
            .ok()
            .and_then(|value| {
                value
                    .get("model_info")?
                    .as_object()?
                    .iter()
                    .find(|(key, _)| key.ends_with(".context_length"))?
                    .1
                    .as_u64()
            })
            .and_then(|limit| u32::try_from(limit).ok()))
    }

    pub(crate) async fn resolve_context_window(&self, model: &str) -> Result<ContextWindow> {
        let configured = self.options.context_window;
        let Some(origin) = self.ollama_origin().await? else {
            return Ok(configured.map_or(ContextWindow::Unknown, ContextWindow::Fixed));
        };
        let limit = self.ollama_model_limit(origin, model).await?;
        match (configured, limit) {
            (Some(window), Some(limit)) if window > limit => {
                Err(HarnessError::ContextWindow(format!(
                    "llm.context_window is {window} tokens but model '{model}' supports at most {limit}, and the setting applies to every role that uses it. Lower `llm.context_window` to {limit} or less."
                )))
            }
            (Some(window), _) => Ok(ContextWindow::Fixed(window)),
            (None, Some(limit)) => Ok(ContextWindow::Sized {
                max: limit.min(AUTO_CONTEXT_CAP),
                model_max: Some(limit),
            }),
            (None, None) => Ok(ContextWindow::Sized {
                max: AUTO_CONTEXT_CAP,
                model_max: None,
            }),
        }
    }

    /// The native endpoint and `num_ctx` for a request, or `None` to use the
    /// OpenAI-compatible endpoint. A request the window cannot hold is refused.
    pub(crate) async fn native_plan(&self, request: &ChatRequest) -> Result<Option<(Url, u32)>> {
        let window = self.resolve_context_window(&request.model).await?;
        let required = required_tokens(request);
        let (num_ctx, ceiling, configured) = match window {
            ContextWindow::Unknown => return Ok(None),
            ContextWindow::Fixed(window) => (window, window, true),
            ContextWindow::Sized { max, .. } => (
                required
                    .checked_next_power_of_two()
                    .unwrap_or(max)
                    .max(AUTO_CONTEXT_FLOOR)
                    .min(max),
                max,
                false,
            ),
        };
        if required > ceiling {
            return Err(overflow_error(
                &request.model,
                required,
                ceiling,
                configured,
            ));
        }
        let Some(origin) = self.ollama_origin().await? else {
            return Ok(None);
        };
        let num_ctx = if configured {
            num_ctx
        } else {
            let mut sent = lock(&self.ollama.sent);
            let entry = sent.entry(request.model.clone()).or_insert(num_ctx);
            *entry = (*entry).max(num_ctx).min(ceiling);
            *entry
        };
        Ok(Some((origin.clone(), num_ctx)))
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

#[cfg(test)]
mod tests {
    use genaimage_core::extensions::ToolDefinition;

    use super::*;

    fn parser() -> Parser {
        Parser::new("m".into(), 8192, Some("sk-secret".into()))
    }

    fn call_line(arguments: &str) -> String {
        format!(
            r#"{{"message":{{"tool_calls":[{{"function":{{"name":"read","arguments":{arguments}}}}}]}},"done":false}}"#
        )
    }

    #[test]
    fn a_request_carries_num_ctx_tools_images_and_tool_names() {
        let arguments: Value =
            serde_json::from_str(r#"{"n":2.0,"seed":18446744073709551615}"#).unwrap();
        let request = ChatRequest {
            model: "m".into(),
            messages: vec![
                ChatMessage::System("be brief".into()),
                ChatMessage::User(vec![
                    ChatContent::Text("look".into()),
                    ChatContent::Image {
                        media_type: "image/png".into(),
                        bytes: vec![1, 2, 3],
                    },
                ]),
                ChatMessage::Assistant {
                    text: String::new(),
                    tool_calls: vec![ToolCall {
                        id: "c1".into(),
                        name: "read".into(),
                        arguments,
                    }],
                },
                ChatMessage::Tool {
                    call_id: "c1".into(),
                    result: json!({"ok": true}),
                },
            ],
            tools: vec![ToolDefinition {
                name: "read".into(),
                description: "d".into(),
                input_schema: json!({"type": "object"}),
            }],
        };
        let body = encode_request(&request, 8192).unwrap();
        assert_eq!(body["options"]["num_ctx"], 8192);
        assert_eq!(body["stream"], true);
        assert_eq!(body["messages"][1]["images"][0], "AQID");
        assert_eq!(body["messages"][3]["tool_name"], "read");
        assert_eq!(body["tools"][0]["function"]["name"], "read");
        let sent =
            serde_json::to_string(&body["messages"][2]["tool_calls"][0]["function"]["arguments"])
                .unwrap();
        assert_eq!(sent, r#"{"n":2.0,"seed":18446744073709551615}"#);
    }

    #[test]
    fn a_request_without_tools_omits_the_key() {
        let request = ChatRequest {
            model: "m".into(),
            messages: vec![],
            tools: vec![],
        };
        assert!(encode_request(&request, 8192)
            .unwrap()
            .get("tools")
            .is_none());
    }

    #[test]
    fn text_streams_at_once_and_tool_calls_wait_for_done() {
        let mut parser = parser();
        let text = parser.line(br#"{"message":{"content":"hi"},"done":false}"#);
        assert!(matches!(&text[..], [Ok(ChatDelta::Text(text))] if text == "hi"));
        let held = parser.line(call_line(r#"{"n":1}"#).as_bytes());
        assert!(held.is_empty(), "a call is held until the stream completes");
        let done = parser
            .line(br#"{"done":true,"done_reason":"stop","prompt_eval_count":10,"eval_count":5}"#);
        assert!(
            matches!(&done[..], [Ok(ChatDelta::ToolCall(call))] if call.name == "read" && call.arguments["n"] == 1)
        );
        assert!(parser.ended);
    }

    #[test]
    fn a_stream_that_fails_leaves_no_call_behind() {
        let mut parser = parser();
        assert!(parser.line(call_line("{}").as_bytes()).is_empty());
        let failed = parser.line(b"not json");
        assert!(matches!(&failed[..], [Err(_)]));
        assert!(parser.calls.is_empty() && parser.ended);
    }

    #[test]
    fn a_missing_call_id_is_generated_and_string_arguments_are_parsed() {
        let mut parser = parser();
        parser.line(call_line(r#""{\"n\":3}""#).as_bytes());
        let done = parser.line(br#"{"done":true}"#);
        let [Ok(ChatDelta::ToolCall(call))] = &done[..] else {
            panic!("{done:?}");
        };
        assert!(call.id.starts_with("call_"));
        assert_eq!(call.arguments["n"], 3);
    }

    #[test]
    fn arguments_must_be_an_object_and_null_means_none() {
        for bad in ["[1]", "3", r#""text""#, "true"] {
            let mut parser = parser();
            assert!(
                matches!(&parser.line(call_line(bad).as_bytes())[..], [Err(_)]),
                "{bad}"
            );
        }
        let mut parser = parser();
        parser.line(call_line("null").as_bytes());
        let done = parser.line(br#"{"done":true}"#);
        assert!(
            matches!(&done[..], [Ok(ChatDelta::ToolCall(call))] if call.arguments == json!({}))
        );
    }

    #[test]
    fn a_length_stop_or_a_full_window_is_never_a_completion() {
        for done in [
            r#"{"done":true,"done_reason":"length"}"#,
            r#"{"done":true,"done_reason":"stop","prompt_eval_count":8000,"eval_count":192}"#,
            r#"{"done":true,"done_reason":"stop","prompt_eval_count":9000,"eval_count":1}"#,
        ] {
            let mut parser = parser();
            parser.line(call_line("{}").as_bytes());
            let output = parser.line(done.as_bytes());
            assert!(
                matches!(&output[..], [Err(HarnessError::ContextWindow(message))] if message.contains("8192") && message.contains("llm.context_window")),
                "{done}: {output:?}"
            );
            assert!(parser.ended && parser.calls.is_empty());
        }
        let mut honest = parser();
        let output = honest.line(
            br#"{"done":true,"done_reason":"stop","prompt_eval_count":5000,"eval_count":100}"#,
        );
        assert!(output.is_empty() && honest.ended);
    }

    #[test]
    fn errors_and_malformed_lines_end_the_stream_without_leaking_the_key() {
        let mut failing = parser();
        let error = failing.line(br#"{"error":"boom sk-secret"}"#);
        assert!(matches!(&error[..], [Err(error)] if !error.to_string().contains("sk-secret")));
        assert!(failing.ended);
        let mut malformed = parser();
        assert!(matches!(&malformed.line(b"not json")[..], [Err(_)]));
        assert!(malformed.ended);
        let mut nameless = parser();
        assert!(matches!(
            &nameless.line(br#"{"message":{"tool_calls":[{"function":{}}]}}"#)[..],
            [Err(_)]
        ));
    }

    #[test]
    fn every_line_is_capped_even_when_a_newline_follows() {
        let mut parser = parser();
        let mut line = vec![b' '; MAX_SSE_EVENT_BYTES + 2];
        line.push(b'\n');
        assert!(matches!(&parser.line(&line)[..], [Err(_)]));
        assert!(parser.ended);
    }
}
