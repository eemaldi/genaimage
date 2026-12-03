//! Ollama-native chat (`/api/chat`), used only to send `options.num_ctx`.
//!
//! The OpenAI-compatible endpoint cannot set the context window, so Ollama
//! silently truncates a prompt longer than its default. The native endpoint
//! takes the same messages, tools and images and streams newline-delimited JSON.

use std::{
    collections::{HashMap, VecDeque},
    sync::Mutex,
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

use super::{
    ollama, provider_error, read_limited_body, truncate, OpenAiCompatibleProvider,
    MAX_SSE_EVENT_BYTES, MAX_TOOL_ARGUMENT_BYTES,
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
    idle_timeout: Duration,
    api_key: Option<String>,
) -> ChatStream {
    let state = State {
        response,
        buffer: Vec::new(),
        pending: VecDeque::new(),
        parser: Parser {
            model,
            api_key,
            ended: false,
        },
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
    api_key: Option<String>,
    ended: bool,
}

impl Parser {
    fn fail(&mut self, message: impl Into<String>) -> HarnessError {
        self.ended = true;
        provider_error(
            format!(
                "malformed Ollama stream for model '{}': {}",
                self.model,
                message.into()
            ),
            self.api_key.as_deref(),
        )
    }

    fn line(&mut self, line: &[u8]) -> Vec<Result<ChatDelta>> {
        let line = line.trim_ascii();
        if line.is_empty() || self.ended {
            return Vec::new();
        }
        let chunk: Value = match serde_json::from_slice(line) {
            Ok(chunk) => chunk,
            Err(error) => return vec![Err(self.fail(format!("invalid JSON ({error})")))],
        };
        if let Some(error) = chunk.get("error").and_then(Value::as_str) {
            self.ended = true;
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
                    Ok(call) => output.push(Ok(ChatDelta::ToolCall(call))),
                    Err(error) => {
                        output.push(Err(error));
                        return output;
                    }
                }
            }
        }
        if chunk.get("done").and_then(Value::as_bool) == Some(true) {
            self.ended = true;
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
            Some(Value::String(text)) => serde_json::from_str(text).map_err(|error| {
                self.fail(format!(
                    "tool call '{name}' has invalid JSON arguments ({error})"
                ))
            })?,
            Some(arguments) => arguments.clone(),
            None => json!({}),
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

/// What the provider has learned about an Ollama endpoint. Only successes are
/// cached, so a transient failure is retried.
#[derive(Default)]
pub(crate) struct OllamaState {
    native: tokio::sync::OnceCell<Option<Url>>,
    limits: Mutex<HashMap<String, u32>>,
    sent: Mutex<HashMap<String, u32>>,
}

impl OpenAiCompatibleProvider {
    /// The native API origin when the endpoint answers `/api/version`.
    async fn ollama_origin(&self) -> Result<Option<&Url>> {
        let origin = self
            .ollama
            .native
            .get_or_try_init(|| self.probe_ollama())
            .await?;
        Ok(origin.as_ref())
    }

    async fn probe_ollama(&self) -> Result<Option<Url>> {
        let Some(origin) = ollama::native_base(&self.base_url) else {
            return Ok(None);
        };
        let response = self
            .send(
                self.request(
                    &self.connection().await?.http,
                    reqwest::Method::GET,
                    origin.join("api/version").map_err(HarnessError::Url)?,
                )
                .header(reqwest::header::ACCEPT, "application/json"),
            )
            .await?;
        if !response.status().is_success() {
            return Ok(None);
        }
        let body = read_limited_body(
            response,
            self.options.first_byte_timeout,
            16 * 1024,
            "Ollama version",
            self.options.api_key.as_deref(),
        )
        .await?;
        Ok(serde_json::from_slice::<Value>(&body)
            .is_ok_and(|value| value.get("version").is_some_and(Value::is_string))
            .then_some(origin))
    }

    /// The model's trained context length from `/api/show`, when Ollama knows it.
    async fn ollama_model_limit(&self, origin: &Url, model: &str) -> Result<Option<u32>> {
        if let Some(limit) = lock(&self.ollama.limits).get(model) {
            return Ok(Some(*limit));
        }
        let response = self
            .send(
                self.request(
                    &self.connection().await?.http,
                    reqwest::Method::POST,
                    origin.join("api/show").map_err(HarnessError::Url)?,
                )
                .header(reqwest::header::ACCEPT, "application/json")
                .json(&json!({ "model": model })),
            )
            .await?;
        if !response.status().is_success() {
            return Ok(None);
        }
        let body = read_limited_body(
            response,
            self.options.first_byte_timeout,
            MAX_SHOW_BODY_BYTES,
            "Ollama model details",
            self.options.api_key.as_deref(),
        )
        .await?;
        let limit = serde_json::from_slice::<Value>(&body)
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
            .and_then(|limit| u32::try_from(limit).ok());
        if let Some(limit) = limit {
            lock(&self.ollama.limits).insert(model.to_owned(), limit);
        }
        Ok(limit)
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
                    "llm.context_window is {window} tokens but model '{model}' supports at most {limit}. Lower `llm.context_window` to {limit} or less."
                )))
            }
            (Some(window), _) => Ok(ContextWindow::Fixed(window)),
            (None, limit) => Ok(ContextWindow::Sized {
                max: limit.map_or(AUTO_CONTEXT_CAP, |limit| limit.min(AUTO_CONTEXT_CAP)),
            }),
        }
    }

    /// The native endpoint and `num_ctx` for a request, or `None` to use the
    /// OpenAI-compatible endpoint. A request the window cannot hold is refused.
    pub(crate) async fn native_plan(&self, request: &ChatRequest) -> Result<Option<(Url, u32)>> {
        let window = self.resolve_context_window(&request.model).await?;
        let required = required_tokens(request);
        let (num_ctx, configured) = match window {
            ContextWindow::Unknown => return Ok(None),
            ContextWindow::Fixed(window) => (window, true),
            ContextWindow::Sized { max } => (
                required
                    .checked_next_power_of_two()
                    .unwrap_or(max)
                    .max(AUTO_CONTEXT_FLOOR)
                    .min(max),
                false,
            ),
        };
        let ceiling = match window {
            ContextWindow::Sized { max } => max,
            _ => num_ctx,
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
            *entry = (*entry).max(num_ctx);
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
        Parser {
            model: "m".into(),
            api_key: Some("sk-secret".into()),
            ended: false,
        }
    }

    #[test]
    fn a_request_carries_num_ctx_tools_images_and_tool_names() {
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
                        arguments: json!({"n": 2.0}),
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
        assert_eq!(
            body["messages"][2]["tool_calls"][0]["function"]["arguments"]["n"],
            2.0
        );
        assert_eq!(body["messages"][3]["tool_name"], "read");
        assert_eq!(body["tools"][0]["function"]["name"], "read");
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
    fn text_tool_calls_and_done_are_decoded() {
        let mut parser = parser();
        let text = parser.line(br#"{"message":{"content":"hi"},"done":false}"#);
        assert!(matches!(&text[..], [Ok(ChatDelta::Text(text))] if text == "hi"));
        let call = parser.line(
            br#"{"message":{"content":"","tool_calls":[{"id":"x","function":{"name":"read","arguments":{"n":1}}}]},"done":false}"#,
        );
        assert!(
            matches!(&call[..], [Ok(ChatDelta::ToolCall(call))] if call.id == "x" && call.name == "read" && call.arguments["n"] == 1)
        );
        assert!(!parser.ended);
        assert!(parser.line(br#"{"done":true}"#).is_empty());
        assert!(parser.ended);
    }

    #[test]
    fn a_missing_call_id_is_generated_and_string_arguments_are_parsed() {
        let mut parser = parser();
        let call = parser.line(
            br#"{"message":{"tool_calls":[{"function":{"name":"read","arguments":"{\"n\":3}"}}]}}"#,
        );
        let [Ok(ChatDelta::ToolCall(call))] = &call[..] else {
            panic!("{call:?}");
        };
        assert!(call.id.starts_with("call_"));
        assert_eq!(call.arguments["n"], 3);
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
}
