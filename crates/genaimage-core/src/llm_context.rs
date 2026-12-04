//! A cheap, conservative size estimate for an outgoing LLM request.
//!
//! There is no tokenizer dependency: the estimate counts serialised bytes, so
//! it errs high. A server that truncates a prompt does so silently, which is why
//! the provider and the doctor compare this estimate with the context window.

use crate::extensions::{ChatContent, ChatMessage, ChatRequest, ToolDefinition};
use crate::HarnessError;

/// Tokens kept free for the answer, including a thinking model's reasoning.
pub const OUTPUT_RESERVE_TOKENS: u32 = 2048;
const BYTES_PER_TOKEN: usize = 3;
const MESSAGE_OVERHEAD_TOKENS: u32 = 8;
const IMAGE_TOKENS: u32 = 1536;

pub fn estimate_request_tokens(request: &ChatRequest) -> u32 {
    let messages: u32 = request.messages.iter().map(message_tokens).sum();
    let tools: u32 = request.tools.iter().map(tool_tokens).sum();
    messages.saturating_add(tools)
}

/// The estimate plus the room reserved for the answer: what the context window
/// must hold.
pub fn required_tokens(request: &ChatRequest) -> u32 {
    estimate_request_tokens(request).saturating_add(OUTPUT_RESERVE_TOKENS)
}

/// The actionable refusal for a request the window cannot hold. Nothing has
/// been sent when this is raised. `configured` is whether `tokens` came from
/// `llm.context_window`.
pub fn overflow_error(model: &str, required: u32, tokens: u32, configured: bool) -> HarnessError {
    let fix = if configured {
        "If the model and server support more, raise `llm.context_window` and the server's own context length together; otherwise choose a model with a larger context window."
    } else {
        "Set `llm.context_window` to a larger value if the model supports it and you have the memory, or choose a model with a larger context window."
    };
    HarnessError::ContextWindow(format!(
        "The request for model '{model}' needs about {required} tokens ({OUTPUT_RESERVE_TOKENS} of them reserved for the answer) but its context window is {tokens}. Nothing was sent, because the server would silently truncate it. {fix}"
    ))
}

fn bytes_to_tokens(bytes: usize) -> u32 {
    u32::try_from(bytes.div_ceil(BYTES_PER_TOKEN)).unwrap_or(u32::MAX)
}

fn message_tokens(message: &ChatMessage) -> u32 {
    let bytes = match message {
        ChatMessage::System(text) => text.len(),
        ChatMessage::User(parts) => {
            return parts
                .iter()
                .map(|part| match part {
                    ChatContent::Text(text) => bytes_to_tokens(text.len()),
                    ChatContent::Image { .. } => IMAGE_TOKENS,
                })
                .fold(MESSAGE_OVERHEAD_TOKENS, u32::saturating_add)
        }
        ChatMessage::Assistant { text, tool_calls } => tool_calls
            .iter()
            .map(|call| call.name.len() + call.arguments.to_string().len())
            .sum::<usize>()
            .saturating_add(text.len()),
        ChatMessage::Tool { result, .. } => result
            .as_str()
            .map_or_else(|| result.to_string().len(), str::len),
    };
    bytes_to_tokens(bytes).saturating_add(MESSAGE_OVERHEAD_TOKENS)
}

fn tool_tokens(tool: &ToolDefinition) -> u32 {
    bytes_to_tokens(tool.name.len() + tool.description.len() + tool.input_schema.to_string().len())
        .saturating_add(MESSAGE_OVERHEAD_TOKENS)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::extensions::ToolCall;

    fn request(messages: Vec<ChatMessage>, tools: Vec<ToolDefinition>) -> ChatRequest {
        ChatRequest {
            model: "m".into(),
            messages,
            tools,
        }
    }

    #[test]
    fn an_empty_request_costs_nothing() {
        assert_eq!(estimate_request_tokens(&request(vec![], vec![])), 0);
        assert_eq!(
            required_tokens(&request(vec![], vec![])),
            OUTPUT_RESERVE_TOKENS
        );
    }

    #[test]
    fn text_is_estimated_at_three_bytes_per_token_plus_overhead() {
        let request = request(vec![ChatMessage::System("a".repeat(300))], vec![]);
        assert_eq!(
            estimate_request_tokens(&request),
            100 + MESSAGE_OVERHEAD_TOKENS
        );
    }

    #[test]
    fn partial_tokens_round_up() {
        let request = request(vec![ChatMessage::System("a".into())], vec![]);
        assert_eq!(
            estimate_request_tokens(&request),
            1 + MESSAGE_OVERHEAD_TOKENS
        );
    }

    #[test]
    fn tool_schemas_history_images_and_results_all_count() {
        let tool = ToolDefinition {
            name: "t".into(),
            description: "d".repeat(30),
            input_schema: json!({"type": "object"}),
        };
        let tools_only = estimate_request_tokens(&request(vec![], vec![tool.clone()]));
        assert!(tools_only > MESSAGE_OVERHEAD_TOKENS + 10);
        let history = request(
            vec![
                ChatMessage::User(vec![ChatContent::Image {
                    media_type: "image/png".into(),
                    bytes: vec![0; 4],
                }]),
                ChatMessage::Assistant {
                    text: String::new(),
                    tool_calls: vec![ToolCall {
                        id: "c".into(),
                        name: "t".into(),
                        arguments: json!({"x": 1}),
                    }],
                },
                ChatMessage::Tool {
                    call_id: "c".into(),
                    result: json!({"ok": true}),
                },
            ],
            vec![tool],
        );
        let total = estimate_request_tokens(&history);
        assert!(total >= tools_only + IMAGE_TOKENS + 2 * MESSAGE_OVERHEAD_TOKENS);
    }

    #[test]
    fn the_estimate_saturates_instead_of_overflowing() {
        assert_eq!(bytes_to_tokens(usize::MAX), u32::MAX);
        assert_eq!(
            required_tokens(&request(vec![], vec![])).saturating_add(u32::MAX),
            u32::MAX
        );
    }
}
