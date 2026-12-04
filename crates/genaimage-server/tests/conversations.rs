mod common;

use std::time::Duration;

use base64::Engine as _;
use common::ApiHarness;
use futures_util::StreamExt;
use genaimage_api::{
    client::{AssistantStreamEvent, Client, Error},
    AssistantChatContent, AssistantConversationDetailQuery, AssistantConversationListQuery,
    AssistantMessageRole, AssistantMessageStatus, CreateAssistantConversationRequest,
    RenameAssistantConversationRequest, SendAssistantMessageRequest,
};
use genaimage_core::assistant::NewAssistantConversation;
use genaimage_test_support::{FakeLlmEvent, FakeLlmScript, FakeLlmServer, FakeToolCallDelta};
use reqwest::StatusCode;
use serde_json::json;
use tokio::time::{sleep, timeout};

async fn configured(script: FakeLlmScript) -> (ApiHarness, FakeLlmServer) {
    configured_with_vision(script, false).await
}

async fn configured_with_vision(
    script: FakeLlmScript,
    supports_vision: bool,
) -> (ApiHarness, FakeLlmServer) {
    let script = script.with_models_response(json!({
        "object": "list",
        "data": [{
            "id": "assistant",
            "supports_tools": true,
            "supports_vision": supports_vision
        }]
    }));
    let llm = FakeLlmServer::start(script).await;
    let base_url = llm.base_url();
    let api = ApiHarness::start_with_config(
        5,
        &[
            ("GENAIMAGE_LLM_URL", &base_url),
            ("GENAIMAGE_LLM_TEXT_MODEL", "assistant"),
        ],
    )
    .await;
    (api, llm)
}

fn client(api: &ApiHarness) -> Client {
    Client::with_base_url(&api.origin).unwrap()
}

fn text_request(text: &str) -> SendAssistantMessageRequest {
    SendAssistantMessageRequest {
        content: vec![AssistantChatContent::Text(text.to_owned())],
        ..Default::default()
    }
}

async fn create(client: &Client, title: &str) -> genaimage_api::AssistantConversationResponse {
    client
        .create_assistant_conversation(&CreateAssistantConversationRequest {
            title: title.to_owned(),
        })
        .await
        .unwrap()
}

fn assert_problem(error: Error, status: StatusCode) -> genaimage_api::ProblemDetails {
    match error {
        Error::Problem(problem) => {
            assert_eq!(problem.status, status.as_u16());
            *problem
        }
        other => panic!("expected problem details, got {other}"),
    }
}

async fn next_started(
    stream: &mut genaimage_api::client::AssistantEventStream,
) -> AssistantMessageStarted {
    match timeout(Duration::from_secs(2), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
    {
        AssistantStreamEvent::MessageStarted(event) => AssistantMessageStarted(event),
        _ => panic!("expected message_started"),
    }
}

struct AssistantMessageStarted(genaimage_api::AssistantMessageStartedEvent);

#[tokio::test]
async fn streams_text_tool_proposals_and_persisted_terminal_over_sse() {
    let (api, llm) = configured(
        FakeLlmScript::default().with_events([
            FakeLlmEvent::text("Hello"),
            FakeLlmEvent::tool_calls([FakeToolCallDelta::new(0)
                .id("call-1")
                .name("review_output")
                .arguments("{\"output_id\":\"out-1\"}")]),
            FakeLlmEvent::finish("tool_calls"),
            FakeLlmEvent::Done,
        ]),
    )
    .await;
    let client = client(&api);
    let conversation = create(&client, "Streaming").await;
    let mut stream = client
        .send_assistant_message(&conversation.id, &text_request("Hello?"))
        .await
        .unwrap();
    let started = next_started(&mut stream).await;
    assert_eq!(started.0.conversation_id, conversation.id);
    assert_eq!(started.0.model, "assistant");
    assert!(!started.0.user_message_id.is_empty());
    assert!(matches!(
        stream.next().await.unwrap().unwrap(),
        AssistantStreamEvent::Delta(event) if event.text == "Hello"
    ));
    assert!(matches!(
        stream.next().await.unwrap().unwrap(),
        AssistantStreamEvent::ToolCall(event)
            if event.tool_call.id == "call-1"
                && event.tool_call.name == "review_output"
                && event.tool_call.arguments["output_id"] == "out-1"
    ));
    assert!(matches!(
        stream.next().await.unwrap().unwrap(),
        AssistantStreamEvent::ToolResult(event)
            if event.tool_call_id == "call-1" && !event.ok && event.error.is_some()
    ));
    let terminal = loop {
        match stream.next().await.unwrap().unwrap() {
            AssistantStreamEvent::Done(event) | AssistantStreamEvent::Error(event) => break event,
            _ => {}
        }
    };
    assert_eq!(terminal.status, AssistantMessageStatus::Failed);
    assert_eq!(terminal.model, "assistant");
    assert!(terminal
        .message_id
        .as_deref()
        .is_some_and(|id| !id.is_empty()));
    assert!(stream.next().await.is_none());

    let detail = client
        .assistant_conversation(
            &conversation.id,
            &AssistantConversationDetailQuery::default(),
        )
        .await
        .unwrap();
    assert_eq!(detail.messages[0].role, AssistantMessageRole::User);
    assert!(detail
        .messages
        .iter()
        .any(|message| message.role == AssistantMessageRole::Tool));
    assert_eq!(
        detail.messages.last().unwrap().id,
        terminal.message_id.unwrap()
    );
    assert_eq!(
        detail.messages.last().unwrap().status,
        AssistantMessageStatus::Failed
    );
    assert_eq!(
        detail.messages.last().unwrap().model.as_deref(),
        Some("assistant")
    );
    assert_eq!(llm.chat_request_count(), 8);
}

#[tokio::test]
async fn cancel_from_another_request_stops_stream_and_persists_partial_text() {
    let (api, llm) = configured(FakeLlmScript::default().with_events([
        FakeLlmEvent::text("partial"),
        FakeLlmEvent::Delay(Duration::from_secs(10)),
        FakeLlmEvent::finish("stop"),
        FakeLlmEvent::Done,
    ]))
    .await;
    let client = client(&api);
    let conversation = create(&client, "Cancel").await;
    let mut stream = client
        .send_assistant_message(&conversation.id, &text_request("continue"))
        .await
        .unwrap();
    next_started(&mut stream).await;
    assert!(matches!(
        stream.next().await.unwrap().unwrap(),
        AssistantStreamEvent::Delta(event) if event.text == "partial"
    ));

    timeout(
        Duration::from_secs(2),
        client.cancel_assistant_conversation(&conversation.id),
    )
    .await
    .expect("separate cancel request should finish promptly")
    .unwrap();
    let terminal = match timeout(Duration::from_secs(2), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
    {
        AssistantStreamEvent::Error(event) => event,
        _ => panic!("expected cancelled error event"),
    };
    assert_eq!(terminal.status, AssistantMessageStatus::Cancelled);
    assert!(terminal
        .message_id
        .as_deref()
        .is_some_and(|id| !id.is_empty()));
    assert!(stream.next().await.is_none());

    let detail = client
        .assistant_conversation(
            &conversation.id,
            &AssistantConversationDetailQuery::default(),
        )
        .await
        .unwrap();
    assert_eq!(detail.messages[1].id, terminal.message_id.unwrap());
    assert!(matches!(
        &detail.messages[1].content,
        genaimage_api::AssistantChatMessage::Assistant { text, .. } if text == "partial"
    ));
    assert_eq!(detail.messages[1].status, AssistantMessageStatus::Cancelled);
    assert!(llm.wait_for_stream_disconnect(Duration::from_secs(2)).await);
}

#[tokio::test]
async fn the_role_request_check_rejects_unsupported_images_before_provider_call() {
    let (api, llm) = configured(FakeLlmScript::default()).await;
    let client = client(&api);
    let conversation = create(&client, "No vision").await;
    let error = client
        .send_assistant_message(
            &conversation.id,
            &SendAssistantMessageRequest {
                content: vec![AssistantChatContent::image(
                    "image/png",
                    b"\x89PNG\r\n\x1a\nfixture",
                )],
                ..Default::default()
            },
        )
        .await
        .err()
        .expect("unsupported image should be rejected");
    let problem = assert_problem(error, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(problem.detail.contains("vision capability"));
    assert_eq!(llm.chat_request_count(), 0);
    let detail = client
        .assistant_conversation(
            &conversation.id,
            &AssistantConversationDetailQuery::default(),
        )
        .await
        .unwrap();
    assert!(detail.messages.is_empty());
}

#[tokio::test]
async fn a_second_concurrent_send_returns_conflict() {
    let (api, _llm) = configured(
        FakeLlmScript::default().with_events([FakeLlmEvent::text("partial"), FakeLlmEvent::Hang]),
    )
    .await;
    let client = client(&api);
    let conversation = create(&client, "One at a time").await;
    let mut stream = client
        .send_assistant_message(&conversation.id, &text_request("first"))
        .await
        .unwrap();
    next_started(&mut stream).await;
    let error = client
        .send_assistant_message(&conversation.id, &text_request("second"))
        .await
        .err()
        .expect("second send should fail");
    assert_problem(error, StatusCode::CONFLICT);
    client
        .cancel_assistant_conversation(&conversation.id)
        .await
        .unwrap();
}

#[tokio::test]
async fn not_configured_and_unknown_conversation_are_distinct_problems() {
    let api = ApiHarness::start().await;
    let unavailable_client = client(&api);
    let error = unavailable_client
        .create_assistant_conversation(&CreateAssistantConversationRequest {
            title: "Unavailable".into(),
        })
        .await
        .unwrap_err();
    let problem = assert_problem(error, StatusCode::SERVICE_UNAVAILABLE);
    assert!(problem.detail.contains("llm.base_url is empty"));
    assert!(problem.recovery.contains("Settings"));
    api.shutdown().await;

    let (api, _llm) = configured(FakeLlmScript::default()).await;
    let client = client(&api);
    let error = client
        .assistant_conversation(
            "00000000-0000-0000-0000-000000000000",
            &AssistantConversationDetailQuery::default(),
        )
        .await
        .unwrap_err();
    assert_problem(error, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn conversation_reads_cancel_and_delete_do_not_probe_the_llm() {
    let api = ApiHarness::start().await;
    let conversation = api
        .core
        .conversation_store()
        .create(NewAssistantConversation {
            title: "Persisted while offline".into(),
            model: "unavailable-model".into(),
            system_prompt_template: "system".into(),
            system_prompt_sha256: "snapshot".into(),
            system_prompt: "Explicit system prompt".into(),
        })
        .await
        .unwrap();
    let client = client(&api);

    let page = client
        .assistant_conversations(&AssistantConversationListQuery::default())
        .await
        .unwrap();
    assert_eq!(page.conversations[0].id, conversation.id);
    let detail = client
        .assistant_conversation(
            &conversation.id,
            &AssistantConversationDetailQuery::default(),
        )
        .await
        .unwrap();
    assert_eq!(detail.model, "unavailable-model");

    let error = client
        .cancel_assistant_conversation(&conversation.id)
        .await
        .unwrap_err();
    assert_problem(error, StatusCode::CONFLICT);
    client
        .delete_assistant_conversation(&conversation.id)
        .await
        .unwrap();
    let error = client
        .assistant_conversation(
            &conversation.id,
            &AssistantConversationDetailQuery::default(),
        )
        .await
        .unwrap_err();
    assert_problem(error, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn streaming_provider_errors_are_safe_terminal_error_events() {
    let (api, _llm) =
        configured(FakeLlmScript::default().with_chat_error(500, "secret-provider-diagnostic"))
            .await;
    let client = client(&api);
    let conversation = create(&client, "Provider error").await;
    let mut stream = client
        .send_assistant_message(&conversation.id, &text_request("fail"))
        .await
        .unwrap();
    next_started(&mut stream).await;
    let terminal = match stream.next().await.unwrap().unwrap() {
        AssistantStreamEvent::Error(event) => event,
        _ => panic!("expected error event"),
    };
    assert_eq!(terminal.status, AssistantMessageStatus::Failed);
    assert!(terminal.message_id.is_some());
    assert_eq!(
        terminal.error.as_deref(),
        Some("The assistant response failed.")
    );
    assert!(!format!("{terminal:?}").contains("secret-provider-diagnostic"));
    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn terminal_persistence_failure_emits_an_error_without_a_message_id() {
    let (api, _llm) = configured(FakeLlmScript::default().with_events([
        FakeLlmEvent::text("partial"),
        FakeLlmEvent::Delay(Duration::from_millis(500)),
        FakeLlmEvent::finish("stop"),
        FakeLlmEvent::Done,
    ]))
    .await;
    let client = client(&api);
    let conversation = create(&client, "Persistence error").await;
    let mut stream = client
        .send_assistant_message(&conversation.id, &text_request("persist this"))
        .await
        .unwrap();
    next_started(&mut stream).await;
    assert!(matches!(
        stream.next().await.unwrap().unwrap(),
        AssistantStreamEvent::Delta(event) if event.text == "partial"
    ));
    let database = rusqlite::Connection::open(&api.core.config().state_database).unwrap();
    database
        .execute_batch("DROP TABLE assistant_messages;")
        .unwrap();
    let terminal = match timeout(Duration::from_secs(2), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
    {
        AssistantStreamEvent::Error(event) => event,
        _ => panic!("expected error event"),
    };
    assert_eq!(terminal.status, AssistantMessageStatus::Failed);
    assert!(terminal.message_id.is_none());
    assert_eq!(
        terminal.error.as_deref(),
        Some("The assistant response could not be persisted.")
    );
    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn base64_images_are_decoded_for_llm_and_encoded_in_conversation_history() {
    let image = b"\x89PNG\r\n\x1a\nfixture-image";
    let (api, llm) = configured_with_vision(FakeLlmScript::text_chunks(["noted"]), true).await;
    let client = client(&api);
    let conversation = create(&client, "Image").await;
    let mut stream = client
        .send_assistant_message(
            &conversation.id,
            &SendAssistantMessageRequest {
                content: vec![AssistantChatContent::image("image/png", image)],
                ..Default::default()
            },
        )
        .await
        .unwrap();
    next_started(&mut stream).await;
    assert!(matches!(
        stream.next().await.unwrap().unwrap(),
        AssistantStreamEvent::Delta(event) if event.text == "noted"
    ));
    assert!(matches!(
        stream.next().await.unwrap().unwrap(),
        AssistantStreamEvent::Done(_)
    ));

    let detail = client
        .assistant_conversation(
            &conversation.id,
            &AssistantConversationDetailQuery::default(),
        )
        .await
        .unwrap();
    let data = match &detail.messages[0].content {
        genaimage_api::AssistantChatMessage::User(parts) => match &parts[0] {
            AssistantChatContent::Image { media_type, data } => {
                assert_eq!(media_type, "image/png");
                data.clone()
            }
            _ => panic!("expected base64 image"),
        },
        _ => panic!("expected user message"),
    };
    assert_eq!(
        data,
        base64::engine::general_purpose::STANDARD.encode(image)
    );
    assert_eq!(
        llm.recorded_requests()[0]["messages"][1]["content"][0]["image_url"]["url"],
        format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(image)
        )
    );
}

#[tokio::test]
async fn assistant_images_reject_invalid_types_and_oversized_decoded_bytes() {
    let (api, _llm) = configured_with_vision(FakeLlmScript::default(), true).await;
    let client = client(&api);
    let conversation = create(&client, "Image validation").await;

    let invalid = client
        .send_assistant_message(
            &conversation.id,
            &SendAssistantMessageRequest {
                content: vec![AssistantChatContent::Image {
                    media_type: "image/png".into(),
                    data: base64::engine::general_purpose::STANDARD.encode(b"not an image"),
                }],
                ..Default::default()
            },
        )
        .await;
    let invalid = match invalid {
        Ok(_) => panic!("invalid image unexpectedly opened a stream"),
        Err(error) => error,
    };
    assert_problem(invalid, StatusCode::UNSUPPORTED_MEDIA_TYPE);

    let mut oversized = vec![0; 20 * 1024 * 1024 + 1];
    oversized[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    let oversized = client
        .send_assistant_message(
            &conversation.id,
            &SendAssistantMessageRequest {
                content: vec![AssistantChatContent::Image {
                    media_type: "image/png".into(),
                    data: base64::engine::general_purpose::STANDARD.encode(oversized),
                }],
                ..Default::default()
            },
        )
        .await;
    let oversized = match oversized {
        Ok(_) => panic!("oversized image unexpectedly opened a stream"),
        Err(error) => error,
    };
    assert_problem(oversized, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn delete_removes_a_conversation() {
    let (api, _llm) = configured(FakeLlmScript::default()).await;
    let client = client(&api);
    let conversation = create(&client, "Delete").await;
    client
        .delete_assistant_conversation(&conversation.id)
        .await
        .unwrap();
    let error = client
        .assistant_conversation(
            &conversation.id,
            &AssistantConversationDetailQuery::default(),
        )
        .await
        .unwrap_err();
    assert_problem(error, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_first_message_titles_a_default_conversation_and_a_rename_survives() {
    let (api, _llm) = configured(FakeLlmScript::default()).await;
    let client = client(&api);
    let conversation = create(&client, "New conversation").await;
    let mut stream = client
        .send_assistant_message(
            &conversation.id,
            &text_request("  Make me a   moody portrait of a lighthouse keeper standing in heavy rain at dusk "),
        )
        .await
        .unwrap();
    while stream.next().await.is_some() {}
    let detail = client
        .assistant_conversation(
            &conversation.id,
            &AssistantConversationDetailQuery::default(),
        )
        .await
        .unwrap();
    assert_eq!(
        detail.title,
        "Make me a moody portrait of a lighthouse keeper…"
    );

    let renamed = client
        .rename_assistant_conversation(
            &conversation.id,
            &RenameAssistantConversationRequest {
                title: "Keeper".into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(renamed.title, "Keeper");
    let mut stream = client
        .send_assistant_message(&conversation.id, &text_request("Another message"))
        .await
        .unwrap();
    while stream.next().await.is_some() {}
    let page = client
        .assistant_conversations(&AssistantConversationListQuery::default())
        .await
        .unwrap();
    assert_eq!(page.conversations[0].title, "Keeper");

    for title in ["   ", &"x".repeat(121)] {
        let error = client
            .rename_assistant_conversation(
                &conversation.id,
                &RenameAssistantConversationRequest {
                    title: title.to_string(),
                },
            )
            .await
            .unwrap_err();
        assert_problem(error, StatusCode::BAD_REQUEST);
    }
    let error = client
        .rename_assistant_conversation(
            "missing",
            &RenameAssistantConversationRequest { title: "x".into() },
        )
        .await
        .unwrap_err();
    assert_problem(error, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_rename_to_the_default_title_is_kept_when_the_first_message_arrives() {
    let (api, _llm) = configured(FakeLlmScript::default()).await;
    let client = client(&api);
    let conversation = create(&client, "Scratch").await;
    client
        .rename_assistant_conversation(
            &conversation.id,
            &RenameAssistantConversationRequest {
                title: "New conversation".into(),
            },
        )
        .await
        .unwrap();
    let mut stream = client
        .send_assistant_message(&conversation.id, &text_request("Draw a lighthouse"))
        .await
        .unwrap();
    while stream.next().await.is_some() {}
    let detail = client
        .assistant_conversation(
            &conversation.id,
            &AssistantConversationDetailQuery::default(),
        )
        .await
        .unwrap();
    assert_eq!(detail.title, "New conversation");
}

#[tokio::test]
async fn pagination_and_message_limits_are_bounded() {
    let (api, _llm) = configured(FakeLlmScript::default()).await;
    let client = client(&api);
    let mut conversations = Vec::new();
    for title in ["One", "Two", "Three"] {
        conversations.push(create(&client, title).await);
    }
    let first = client
        .assistant_conversations(&AssistantConversationListQuery {
            cursor: None,
            limit: Some(2),
        })
        .await
        .unwrap();
    assert_eq!(first.conversations.len(), 2);
    assert!(first.next_cursor.is_some());
    let second = client
        .assistant_conversations(&AssistantConversationListQuery {
            cursor: first.next_cursor,
            limit: Some(2),
        })
        .await
        .unwrap();
    assert_eq!(second.conversations.len(), 1);
    assert!(second.next_cursor.is_none());

    let error = client
        .assistant_conversations(&AssistantConversationListQuery {
            cursor: None,
            limit: Some(101),
        })
        .await
        .unwrap_err();
    assert_problem(error, StatusCode::BAD_REQUEST);
    let error = client
        .assistant_conversation(
            &conversations[0].id,
            &AssistantConversationDetailQuery {
                message_limit: Some(501),
            },
        )
        .await
        .unwrap_err();
    assert_problem(error, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_later_turn_uses_the_current_explicit_model_and_records_it() {
    let (api, llm) = configured(FakeLlmScript::text_chunks(["new model reply"])).await;
    let conversation = api
        .core
        .conversation_store()
        .create(NewAssistantConversation {
            title: "Old model".into(),
            model: "previous-model".into(),
            system_prompt_template: "system".into(),
            system_prompt_sha256: "test-snapshot".into(),
            system_prompt: "Explicit system prompt".into(),
        })
        .await
        .unwrap();
    let client = client(&api);
    let mut stream = client
        .send_assistant_message(&conversation.id, &text_request("Which model?"))
        .await
        .unwrap();
    let started = next_started(&mut stream).await;
    assert_eq!(started.0.model, "assistant");
    assert!(matches!(
        stream.next().await.unwrap().unwrap(),
        AssistantStreamEvent::Delta(event) if event.text == "new model reply"
    ));
    assert!(matches!(
        stream.next().await.unwrap().unwrap(),
        AssistantStreamEvent::Done(event) if event.model == "assistant"
    ));
    let detail = client
        .assistant_conversation(
            &conversation.id,
            &AssistantConversationDetailQuery::default(),
        )
        .await
        .unwrap();
    assert_eq!(detail.model, "previous-model");
    assert_eq!(detail.messages[1].model.as_deref(), Some("assistant"));
    assert_eq!(llm.recorded_requests()[0]["model"], "assistant");
}

#[tokio::test]
async fn dropping_the_sse_client_persists_a_cancelled_partial_message() {
    let (api, _llm) = configured(FakeLlmScript::default().with_events([
        FakeLlmEvent::text("disconnect partial"),
        FakeLlmEvent::Delay(Duration::from_secs(10)),
        FakeLlmEvent::finish("stop"),
        FakeLlmEvent::Done,
    ]))
    .await;
    let client = client(&api);
    let conversation = create(&client, "Disconnect").await;
    let mut stream = client
        .send_assistant_message(&conversation.id, &text_request("keep writing"))
        .await
        .unwrap();
    next_started(&mut stream).await;
    assert!(matches!(
        stream.next().await.unwrap().unwrap(),
        AssistantStreamEvent::Delta(event) if event.text == "disconnect partial"
    ));
    drop(stream);

    let detail = timeout(Duration::from_secs(3), async {
        loop {
            let detail = client
                .assistant_conversation(
                    &conversation.id,
                    &AssistantConversationDetailQuery::default(),
                )
                .await
                .unwrap();
            if detail.messages.len() == 2 {
                return detail;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("client disconnect should persist cancellation");
    assert_eq!(detail.messages[1].status, AssistantMessageStatus::Cancelled);
    assert!(matches!(
        &detail.messages[1].content,
        genaimage_api::AssistantChatMessage::Assistant { text, .. }
            if text == "disconnect partial"
    ));
}

struct ConfirmationOnlyTool;

#[genaimage_core::async_trait]
impl genaimage_core::AssistantTool for ConfirmationOnlyTool {
    fn name(&self) -> &str {
        "confirm_me"
    }
    fn description(&self) -> &str {
        "requires confirmation"
    }
    fn json_schema(&self) -> serde_json::Value {
        json!({
            "type":"object",
            "properties":{"value":{"type":"integer"}},
            "required":["value"],
            "additionalProperties":false
        })
    }
    fn requires_confirmation(&self) -> bool {
        true
    }
    async fn invoke(
        &self,
        _context: genaimage_core::ToolContext,
        _arguments: serde_json::Value,
    ) -> genaimage_core::Result<serde_json::Value> {
        panic!("confirmation-only test tool must not run")
    }
}

#[tokio::test]
async fn awaiting_confirmation_is_a_distinct_terminal_sse_event() {
    let llm = FakeLlmServer::start(
        FakeLlmScript::default()
            .with_events([
                FakeLlmEvent::tool_calls([FakeToolCallDelta::new(0)
                    .id("confirm-1")
                    .name("confirm_me")
                    .arguments("{\"value\":7}")]),
                FakeLlmEvent::finish("tool_calls"),
                FakeLlmEvent::Done,
            ])
            .with_models_response(json!({
                "object": "list",
                "data": [{
                    "id": "assistant",
                    "supports_tools": true,
                    "supports_vision": false
                }]
            })),
    )
    .await;
    let base_url = llm.base_url();
    let api = ApiHarness::start_with_assistant_tools(
        5,
        &[
            ("GENAIMAGE_LLM_URL", &base_url),
            ("GENAIMAGE_LLM_TEXT_MODEL", "assistant"),
        ],
        vec![std::sync::Arc::new(ConfirmationOnlyTool)],
    )
    .await;
    let client = client(&api);
    let conversation = create(&client, "Confirmation SSE").await;
    let mut stream = client
        .send_assistant_message(&conversation.id, &text_request("confirm"))
        .await
        .unwrap();
    next_started(&mut stream).await;
    assert!(matches!(
        stream.next().await.unwrap().unwrap(),
        AssistantStreamEvent::ToolCall(_)
    ));
    let required = match stream.next().await.unwrap().unwrap() {
        AssistantStreamEvent::ConfirmationRequired(event) => event,
        _ => panic!("expected confirmation_required"),
    };
    assert_eq!(
        required.status,
        genaimage_api::AssistantToolConfirmationStatus::Pending
    );
    let terminal = match stream.next().await.unwrap().unwrap() {
        AssistantStreamEvent::AwaitingConfirmation(event) => event,
        AssistantStreamEvent::Done(_) => panic!("awaiting confirmation must not be done"),
        _ => panic!("expected awaiting_confirmation"),
    };
    assert_eq!(terminal.confirmation_id, required.confirmation_id);
    assert_eq!(
        terminal.status,
        AssistantMessageStatus::AwaitingConfirmation
    );
    assert!(stream.next().await.is_none());
}
