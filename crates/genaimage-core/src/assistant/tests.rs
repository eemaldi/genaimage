use std::{
    pin::Pin,
    sync::{Arc, Mutex},
    task::Poll,
};

use async_trait::async_trait;
use futures_util::{stream, Stream, StreamExt};
use tempfile::TempDir;
use tokio::time::{timeout, Duration};

use crate::{
    assistant::{
        AssistantConversationListQuery, AssistantMessageStatus, ConversationService,
        ConversationStore, PromptTemplates,
    },
    ChatContent, ChatDelta, ChatRequest, ChatStream, HarnessError, LlmModel, LlmProvider, Result,
};

#[derive(Clone)]
enum Reply {
    Complete(Vec<String>),
    FirstThenPending(String),
    Pending,
    ErrorAfter(String),
    StartupError,
    StartupPanic,
    PanicAfterDelta,
}

struct FakeLlm {
    reply: Reply,
    requests: Mutex<Vec<ChatRequest>>,
}

impl FakeLlm {
    fn new(reply: Reply) -> Arc<Self> {
        Arc::new(Self {
            reply,
            requests: Mutex::new(Vec::new()),
        })
    }
}

#[async_trait]
impl LlmProvider for FakeLlm {
    async fn chat_stream(&self, request: ChatRequest) -> Result<ChatStream> {
        self.requests.lock().unwrap().push(request);
        match &self.reply {
            Reply::Complete(parts) => Ok(Box::pin(stream::iter(
                parts.clone().into_iter().map(ChatDelta::Text).map(Ok),
            ))),
            Reply::FirstThenPending(first) => Ok(Box::pin(FirstThenPending {
                first: Some(first.clone()),
            })),
            Reply::Pending => Ok(Box::pin(FirstThenPending { first: None })),
            Reply::ErrorAfter(text) => Ok(Box::pin(stream::iter([
                Ok(ChatDelta::Text(text.clone())),
                Err(HarnessError::Configuration("provider stream failed".into())),
            ]))),
            Reply::StartupError => Err(HarnessError::Configuration("provider unavailable".into())),
            Reply::StartupPanic => panic!("provider startup panicked"),
            Reply::PanicAfterDelta => {
                if self.requests.lock().unwrap().len() == 1 {
                    Ok(Box::pin(PanicStream { emitted: false }))
                } else {
                    Ok(Box::pin(stream::pending()))
                }
            }
        }
    }

    async fn list_models(&self) -> Result<Vec<LlmModel>> {
        Ok(vec![LlmModel {
            id: "text-model".into(),
            supports_tools: Some(false),
            supports_vision: Some(false),
        }])
    }
}

struct PanicStream {
    emitted: bool,
}

impl Stream for PanicStream {
    type Item = Result<ChatDelta>;

    fn poll_next(
        mut self: Pin<&mut Self>,
        _context: &mut std::task::Context<'_>,
    ) -> Poll<Option<Self::Item>> {
        if !self.emitted {
            self.emitted = true;
            return Poll::Ready(Some(Ok(ChatDelta::Text("partial".into()))));
        }
        panic!("provider stream panicked")
    }
}

struct FirstThenPending {
    first: Option<String>,
}

impl Stream for FirstThenPending {
    type Item = Result<ChatDelta>;

    fn poll_next(
        mut self: Pin<&mut Self>,
        _context: &mut std::task::Context<'_>,
    ) -> Poll<Option<Self::Item>> {
        match self.first.take() {
            Some(text) => Poll::Ready(Some(Ok(ChatDelta::Text(text)))),
            None => Poll::Pending,
        }
    }
}

fn workspace() -> TempDir {
    tempfile::Builder::new()
        .prefix(".assistant-test-")
        .tempdir_in(std::env::current_dir().unwrap())
        .unwrap()
}

async fn fixture(reply: Reply) -> (TempDir, ConversationService, Arc<FakeLlm>) {
    let root = workspace();
    let store = ConversationStore::open(&root.path().join("state.sqlite3"))
        .await
        .unwrap();
    let provider = FakeLlm::new(reply);
    let service = ConversationService::new(
        store,
        PromptTemplates::new(root.path().join("data")),
        Arc::clone(&provider) as Arc<dyn LlmProvider>,
        "text-model",
    )
    .unwrap();
    (root, service, provider)
}

fn user(text: &str) -> Vec<ChatContent> {
    vec![ChatContent::Text(text.into())]
}

#[tokio::test]
async fn streams_deltas_and_persists_the_completed_turn() {
    let (_root, service, provider) =
        fixture(Reply::Complete(vec!["Hello".into(), " world".into()])).await;
    let conversation = service
        .create_conversation("Greeting".into())
        .await
        .unwrap();
    let mut response = service
        .send_message(&conversation.id, user("Hello?"))
        .await
        .unwrap();
    let mut parts = Vec::new();
    while let Some(delta) = response.next().await {
        match delta.unwrap() {
            ChatDelta::Text(text) => parts.push(text),
            ChatDelta::ToolCall(_) => panic!("unexpected tool call"),
            ChatDelta::ToolResult { .. } | ChatDelta::ConfirmationRequired { .. } => {
                panic!("unexpected runtime event")
            }
        }
    }

    assert_eq!(parts, ["Hello", " world"]);
    let detail = service
        .get_conversation(&conversation.id, None)
        .await
        .unwrap();
    assert_eq!(detail.messages.len(), 2);
    assert_eq!(detail.messages[1].status, AssistantMessageStatus::Complete);
    assert!(matches!(
        &detail.messages[1].content,
        crate::ChatMessage::Assistant { text, tool_calls }
            if text == "Hello world" && tool_calls.is_empty()
    ));
    let request = &provider.requests.lock().unwrap()[0];
    assert_eq!(request.model, "text-model");
    assert!(matches!(
        &request.messages[0],
        crate::ChatMessage::System(text) if text.contains("local GenAImage assistant")
    ));
}

#[tokio::test]
async fn cancellation_stops_promptly_and_keeps_partial_content() {
    let (_root, service, _provider) = fixture(Reply::FirstThenPending("partial".into())).await;
    let conversation = service.create_conversation("Cancel".into()).await.unwrap();
    let mut response = service
        .send_message(&conversation.id, user("Keep going"))
        .await
        .unwrap();
    assert!(matches!(
        response.next().await.unwrap().unwrap(),
        ChatDelta::Text(text) if text == "partial"
    ));
    timeout(Duration::from_secs(1), service.cancel(&conversation.id))
        .await
        .unwrap()
        .unwrap();
    assert!(response.next().await.is_none());

    let detail = service
        .get_conversation(&conversation.id, None)
        .await
        .unwrap();
    assert_eq!(detail.messages.len(), 2);
    assert_eq!(detail.messages[1].status, AssistantMessageStatus::Cancelled);
    assert!(matches!(
        &detail.messages[1].content,
        crate::ChatMessage::Assistant { text, .. } if text == "partial"
    ));
}

#[tokio::test]
async fn rejects_a_second_in_flight_send_without_appending_another_user_message() {
    let (_root, service, _provider) = fixture(Reply::Pending).await;
    let conversation = service
        .create_conversation("One at a time".into())
        .await
        .unwrap();
    let _response = service
        .send_message(&conversation.id, user("first"))
        .await
        .unwrap();
    let error = service
        .send_message(&conversation.id, user("second"))
        .await
        .err()
        .expect("second send should conflict");
    assert!(matches!(error, HarnessError::ConversationConflict(_)));
    let detail = service
        .get_conversation(&conversation.id, None)
        .await
        .unwrap();
    assert_eq!(detail.messages.len(), 1);
    service.cancel(&conversation.id).await.unwrap();
}

#[tokio::test]
async fn provider_stream_errors_are_persisted_and_forwarded() {
    let (_root, service, _provider) = fixture(Reply::ErrorAfter("partial".into())).await;
    let conversation = service.create_conversation("Failure".into()).await.unwrap();
    let mut response = service
        .send_message(&conversation.id, user("fail"))
        .await
        .unwrap();
    assert!(matches!(
        response.next().await.unwrap().unwrap(),
        ChatDelta::Text(text) if text == "partial"
    ));
    let error = response.next().await.unwrap().unwrap_err();
    assert!(error.to_string().contains("provider stream failed"));
    assert!(response.next().await.is_none());

    let detail = service
        .get_conversation(&conversation.id, None)
        .await
        .unwrap();
    assert_eq!(detail.messages.len(), 2);
    assert_eq!(detail.messages[1].status, AssistantMessageStatus::Failed);
    assert!(detail.messages[1]
        .error
        .as_deref()
        .is_some_and(|reason| reason.contains("provider stream failed")));
}

#[tokio::test]
async fn startup_provider_errors_are_persisted_and_forwarded() {
    let (_root, service, _provider) = fixture(Reply::StartupError).await;
    let conversation = service.create_conversation("Failure".into()).await.unwrap();
    let mut response = service
        .send_message(&conversation.id, user("fail"))
        .await
        .unwrap();
    let error = response.next().await.unwrap().unwrap_err();
    assert!(error.to_string().contains("provider unavailable"));
    let detail = service
        .get_conversation(&conversation.id, None)
        .await
        .unwrap();
    assert_eq!(detail.messages[1].status, AssistantMessageStatus::Failed);
}

#[tokio::test]
async fn prompt_templates_are_created_once_and_user_edits_are_preserved() {
    let root = workspace();
    let templates = PromptTemplates::new(root.path().join("data"));
    let first = templates.load("system").await.unwrap();
    assert!(first.content.contains("local GenAImage assistant"));
    let edited = "A user-edited prompt.\n";
    std::fs::write(root.path().join("data/assistant/prompts/system.md"), edited).unwrap();
    let second = templates.load("system").await.unwrap();
    assert_eq!(second.content, edited);
    use sha2::{Digest, Sha256};
    assert_eq!(
        second.sha256,
        hex::encode(Sha256::digest(edited.as_bytes()))
    );
}

#[tokio::test]
async fn concurrent_first_load_creates_one_complete_template() {
    let root = workspace();
    let templates = PromptTemplates::new(root.path().join("data"));
    let mut tasks = Vec::new();
    for _ in 0..16 {
        let templates = templates.clone();
        tasks.push(tokio::spawn(async move { templates.load("system").await }));
    }
    let mut loaded = Vec::new();
    for task in tasks {
        loaded.push(task.await.unwrap().unwrap());
    }
    assert!(loaded.iter().all(|template| template == &loaded[0]));
    assert!(loaded[0].content.contains("local GenAImage assistant"));
}

#[tokio::test]
async fn dropping_send_during_setup_releases_the_in_flight_lease() {
    let root = workspace();
    let database = root.path().join("state.sqlite3");
    let store = ConversationStore::open(&database).await.unwrap();
    let service = ConversationService::new(
        store,
        PromptTemplates::new(root.path().join("data")),
        FakeLlm::new(Reply::Pending),
        "text-model",
    )
    .unwrap();
    let conversation = service
        .create_conversation("Setup drop".into())
        .await
        .unwrap();

    let mut writer = rusqlite::Connection::open(&database).unwrap();
    writer.busy_timeout(Duration::from_secs(10)).unwrap();
    let (append_started, append_gate) = service.test_append_controls();
    let append_permit = append_gate.acquire().await.unwrap();
    let task_service = service.clone();
    let id = conversation.id.clone();
    let task = tokio::spawn(async move { task_service.send_message(&id, user("first")).await });
    timeout(Duration::from_secs(1), append_started.notified())
        .await
        .unwrap();
    let transaction = writer.transaction().unwrap();
    transaction
        .execute_batch("UPDATE assistant_conversations SET title = title;")
        .unwrap();
    drop(append_permit);
    tokio::time::sleep(Duration::from_millis(20)).await;
    task.abort();
    let _ = task.await;
    assert!(service.has_in_flight(&conversation.id));
    let interleaved = service
        .send_message(&conversation.id, user("interleaved"))
        .await
        .err();
    assert!(
        matches!(interleaved, Some(HarnessError::ConversationConflict(_))),
        "unexpected interleaved outcome: {interleaved:?}"
    );

    drop(transaction);
    timeout(Duration::from_secs(1), async {
        while service.has_in_flight(&conversation.id) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let detail = service
        .get_conversation(&conversation.id, None)
        .await
        .unwrap();
    assert_eq!(detail.messages.len(), 2);
    assert!(matches!(
        detail.messages[0].content,
        crate::ChatMessage::User(_)
    ));
    assert_eq!(detail.messages[1].status, AssistantMessageStatus::Cancelled);

    let _stream = service
        .send_message(&conversation.id, user("second"))
        .await
        .unwrap();
    timeout(Duration::from_secs(1), service.cancel(&conversation.id))
        .await
        .unwrap()
        .unwrap();
    service.delete_conversation(&conversation.id).await.unwrap();
}

#[tokio::test]
async fn provider_startup_panic_is_persisted_and_forwarded() {
    let (_root, service, _provider) = fixture(Reply::StartupPanic).await;
    let conversation = service
        .create_conversation("Startup panic".into())
        .await
        .unwrap();
    let mut response = service
        .send_message(&conversation.id, user("panic"))
        .await
        .unwrap();
    let error = response.next().await.unwrap().unwrap_err();
    assert!(error.to_string().contains("provider startup panicked"));
    let detail = service
        .get_conversation(&conversation.id, None)
        .await
        .unwrap();
    assert_eq!(detail.messages.len(), 2);
    assert_eq!(detail.messages[1].status, AssistantMessageStatus::Failed);
    assert!(detail.messages[1]
        .error
        .as_deref()
        .is_some_and(|reason| reason.contains("provider startup panicked")));
}

#[tokio::test]
async fn provider_stream_panic_releases_the_in_flight_lease() {
    let (_root, service, _provider) = fixture(Reply::PanicAfterDelta).await;
    let conversation = service.create_conversation("Panic".into()).await.unwrap();
    let mut response = service
        .send_message(&conversation.id, user("panic"))
        .await
        .unwrap();
    assert!(matches!(
        response.next().await.unwrap().unwrap(),
        ChatDelta::Text(text) if text == "partial"
    ));
    let error = timeout(Duration::from_secs(1), response.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert!(error.to_string().contains("provider stream panicked"));
    assert!(!service.has_in_flight(&conversation.id));
    let detail = service
        .get_conversation(&conversation.id, None)
        .await
        .unwrap();
    assert_eq!(detail.messages[1].status, AssistantMessageStatus::Failed);
    assert!(matches!(
        &detail.messages[1].content,
        crate::ChatMessage::Assistant { text, .. } if text == "partial"
    ));

    let _retry = service
        .send_message(&conversation.id, user("retry"))
        .await
        .unwrap();
    timeout(Duration::from_secs(1), service.cancel(&conversation.id))
        .await
        .unwrap()
        .unwrap();
    service.delete_conversation(&conversation.id).await.unwrap();
}

#[tokio::test]
async fn cancellation_is_not_blocked_by_a_full_output_channel() {
    let parts = (0..100).map(|value| value.to_string()).collect();
    let (_root, service, _provider) = fixture(Reply::Complete(parts)).await;
    let conversation = service
        .create_conversation("Full stream".into())
        .await
        .unwrap();
    let _response = service
        .send_message(&conversation.id, user("start"))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    timeout(Duration::from_secs(1), service.cancel(&conversation.id))
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn an_explicit_model_is_required() {
    let root = workspace();
    let store = ConversationStore::open(&root.path().join("state.sqlite3"))
        .await
        .unwrap();
    let result = ConversationService::new(
        store,
        PromptTemplates::new(root.path().join("data")),
        FakeLlm::new(Reply::Pending),
        "",
    );
    assert!(matches!(
        result,
        Err(HarnessError::AssistantNotConfigured(_))
    ));
}

#[tokio::test]
async fn conversation_pagination_and_message_limits_are_bounded() {
    let (_root, service, _provider) = fixture(Reply::Pending).await;
    for title in ["One", "Two", "Three"] {
        service.create_conversation(title.into()).await.unwrap();
    }
    let first = service
        .list_conversations(AssistantConversationListQuery {
            cursor: None,
            limit: Some(2),
        })
        .await
        .unwrap();
    assert_eq!(first.conversations.len(), 2);
    assert_eq!(first.conversations[0].title, "Three");
    let cursor = first
        .next_cursor
        .expect("three conversations have a second page");
    let second = service
        .list_conversations(AssistantConversationListQuery {
            cursor: Some(cursor),
            limit: Some(2),
        })
        .await
        .unwrap();
    assert_eq!(second.conversations.len(), 1);
    assert!(second.next_cursor.is_none());
    let ids: Vec<_> = first
        .conversations
        .iter()
        .chain(&second.conversations)
        .map(|conversation| conversation.id.as_str())
        .collect();
    assert_eq!(
        ids.iter().collect::<std::collections::HashSet<_>>().len(),
        3
    );
    assert!(matches!(
        service
            .list_conversations(AssistantConversationListQuery {
                cursor: None,
                limit: Some(0),
            })
            .await,
        Err(HarnessError::InvalidConversationRequest(_))
    ));
    assert!(matches!(
        service
            .get_conversation(&first.conversations[0].id, Some(501))
            .await,
        Err(HarnessError::InvalidConversationRequest(_))
    ));
}

#[derive(Clone)]
struct FakeTool {
    name: &'static str,
    schema: serde_json::Value,
    confirmation: bool,
    calls: Arc<Mutex<Vec<(crate::ToolContext, serde_json::Value)>>>,
    result: serde_json::Value,
}

#[async_trait]
impl crate::AssistantTool for FakeTool {
    fn name(&self) -> &str {
        self.name
    }
    fn description(&self) -> &str {
        "test tool"
    }
    fn json_schema(&self) -> serde_json::Value {
        self.schema.clone()
    }
    fn requires_confirmation(&self) -> bool {
        self.confirmation
    }
    async fn invoke(
        &self,
        context: crate::ToolContext,
        arguments: serde_json::Value,
    ) -> Result<serde_json::Value> {
        self.calls.lock().unwrap().push((context, arguments));
        Ok(self.result.clone())
    }
}

struct ScriptedLlm {
    scripts: Mutex<std::collections::VecDeque<Vec<ChatDelta>>>,
    requests: Mutex<Vec<ChatRequest>>,
}

#[async_trait]
impl LlmProvider for ScriptedLlm {
    async fn chat_stream(&self, request: ChatRequest) -> Result<ChatStream> {
        self.requests.lock().unwrap().push(request);
        let script = self.scripts.lock().unwrap().pop_front().unwrap_or_default();
        Ok(Box::pin(stream::iter(script.into_iter().map(Ok))))
    }
    async fn list_models(&self) -> Result<Vec<LlmModel>> {
        Ok(vec![LlmModel {
            id: "text-model".into(),
            supports_tools: Some(true),
            supports_vision: Some(false),
        }])
    }
}

async fn runtime_fixture(
    scripts: Vec<Vec<ChatDelta>>,
    tools: Vec<Arc<dyn crate::AssistantTool>>,
) -> (TempDir, ConversationService, Arc<ScriptedLlm>) {
    let root = workspace();
    let store = ConversationStore::open(&root.path().join("state.sqlite3"))
        .await
        .unwrap();
    let llm = Arc::new(ScriptedLlm {
        scripts: Mutex::new(scripts.into()),
        requests: Mutex::new(Vec::new()),
    });
    let service = ConversationService::new(
        store,
        PromptTemplates::new(root.path().join("data")),
        llm.clone(),
        "text-model",
    )
    .unwrap()
    .with_assistant_tools(tools)
    .unwrap();
    (root, service, llm)
}

fn tool_call(id: &str, name: &str, arguments: serde_json::Value) -> ChatDelta {
    ChatDelta::ToolCall(crate::ToolCall {
        id: id.into(),
        name: name.into(),
        arguments,
    })
}

fn object_schema() -> serde_json::Value {
    serde_json::json!({"type":"object","required":["value"],"properties":{"value":{"type":"integer"}},"additionalProperties":false})
}

async fn collect(mut stream: crate::assistant::AssistantStream) -> Vec<ChatDelta> {
    let mut events = Vec::new();
    while let Some(event) = stream.next().await {
        events.push(event.unwrap());
    }
    events
}

type FakeToolCalls = Arc<Mutex<Vec<(crate::ToolContext, serde_json::Value)>>>;

fn fake_tool(
    name: &'static str,
    confirmation: bool,
) -> (Arc<dyn crate::AssistantTool>, FakeToolCalls) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let tool = Arc::new(FakeTool {
        name,
        schema: object_schema(),
        confirmation,
        calls: calls.clone(),
        result: serde_json::json!({"answer":42}),
    });
    (tool, calls)
}

#[tokio::test]
async fn executes_a_multi_step_tool_loop_and_audits_each_call() {
    let (tool, calls) = fake_tool("calculate", false);
    let (_root, service, llm) = runtime_fixture(
        vec![
            vec![tool_call(
                "call-1",
                "calculate",
                serde_json::json!({"value":4}),
            )],
            vec![ChatDelta::Text("done".into())],
        ],
        vec![tool],
    )
    .await;
    let conversation = service.create_conversation("Tools".into()).await.unwrap();
    let events = collect(
        service
            .send_message(&conversation.id, user("go"))
            .await
            .unwrap(),
    )
    .await;
    assert!(events
        .iter()
        .any(|event| matches!(event, ChatDelta::ToolResult { ok: true, .. })));
    assert_eq!(calls.lock().unwrap().len(), 1);
    {
        let requests = llm.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[1].messages.iter().any(
        |message| matches!(message, crate::ChatMessage::Tool { call_id, .. } if call_id == "call-1")
        ));
    }
    assert_eq!(
        service
            .list_tool_audit(&conversation.id, None)
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn invalid_and_unknown_calls_are_returned_to_model_without_invocation() {
    let (tool, calls) = fake_tool("calculate", false);
    let (_root, service, llm) = runtime_fixture(
        vec![
            vec![
                tool_call("bad", "calculate", serde_json::json!({"value":"x"})),
                tool_call("unknown", "missing", serde_json::json!({})),
            ],
            vec![ChatDelta::Text("handled".into())],
        ],
        vec![tool],
    )
    .await;
    let conversation = service.create_conversation("Errors".into()).await.unwrap();
    collect(
        service
            .send_message(&conversation.id, user("go"))
            .await
            .unwrap(),
    )
    .await;
    assert!(calls.lock().unwrap().is_empty());
    {
        let requests = llm.requests.lock().unwrap();
        let tool_errors = requests[1].messages.iter().filter(|message| matches!(message, crate::ChatMessage::Tool { result, .. } if result.get("ok") == Some(&serde_json::json!(false)))).count();
        assert_eq!(tool_errors, 2);
    }
    let audit = service
        .list_tool_audit(&conversation.id, None)
        .await
        .unwrap();
    assert_eq!(audit.len(), 2);
    assert!(audit.iter().any(|row| row.validation_outcome == "invalid"));
    assert!(audit
        .iter()
        .any(|row| row.validation_outcome == "unknown_tool"));
}

#[tokio::test]
async fn loop_guard_persists_a_failed_terminal_state() {
    let (tool, _calls) = fake_tool("calculate", false);
    let scripts = (0..3)
        .map(|index| {
            vec![tool_call(
                &format!("call-{index}"),
                "calculate",
                serde_json::json!({"value":index}),
            )]
        })
        .collect();
    let (_root, service, _) = runtime_fixture(scripts, vec![tool]).await;
    let conversation = service.create_conversation("Loop".into()).await.unwrap();
    let service = service.with_max_tool_steps(2).unwrap();
    let stream = service
        .send_message(&conversation.id, user("loop"))
        .await
        .unwrap();
    collect(stream).await;
    let detail = service
        .get_conversation(&conversation.id, None)
        .await
        .unwrap();
    assert_eq!(
        detail.messages.last().unwrap().status,
        AssistantMessageStatus::Failed
    );
    assert!(detail
        .messages
        .last()
        .unwrap()
        .error
        .as_deref()
        .unwrap()
        .contains("maximum of 2"));
}

#[tokio::test]
async fn confirmation_pause_confirm_and_double_decision_are_enforced() {
    let (tool, calls) = fake_tool("submit", true);
    let (_root, service, _) = runtime_fixture(
        vec![
            vec![tool_call(
                "confirmed",
                "submit",
                serde_json::json!({"value":7}),
            )],
            vec![ChatDelta::Text("submitted".into())],
        ],
        vec![tool],
    )
    .await;
    let conversation = service.create_conversation("Confirm".into()).await.unwrap();
    let paused = collect(
        service
            .send_message(&conversation.id, user("submit"))
            .await
            .unwrap(),
    )
    .await;
    let (confirmation_id, preview_token) = paused
        .iter()
        .find_map(|event| match event {
            ChatDelta::ConfirmationRequired {
                confirmation_id,
                preview_token,
                ..
            } => Some((confirmation_id.clone(), preview_token.clone())),
            _ => None,
        })
        .unwrap();
    assert!(calls.lock().unwrap().is_empty());
    assert_eq!(
        service
            .get_conversation(&conversation.id, None)
            .await
            .unwrap()
            .messages
            .last()
            .unwrap()
            .status,
        AssistantMessageStatus::AwaitingConfirmation
    );
    collect(
        service
            .decide_confirmation(
                &conversation.id,
                &confirmation_id,
                crate::assistant::AssistantConfirmationDecision::Confirm {
                    preview_token: preview_token.clone(),
                },
            )
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(calls.lock().unwrap().len(), 1);
    {
        let recorded_calls = calls.lock().unwrap();
        let recorded = &recorded_calls[0];
        assert_eq!(
            recorded.0.confirmation_id.as_deref(),
            Some(confirmation_id.as_str())
        );
        assert_eq!(recorded.1, serde_json::json!({"value":7}));
    }
    let duplicate = service
        .decide_confirmation(
            &conversation.id,
            &confirmation_id,
            crate::assistant::AssistantConfirmationDecision::Confirm {
                preview_token: preview_token.clone(),
            },
        )
        .await
        .err()
        .unwrap();
    assert!(matches!(
        duplicate,
        HarnessError::ToolConfirmationConflict(_)
    ));
    assert_eq!(calls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn edit_validates_arguments_and_reject_does_not_invoke() {
    let (tool, calls) = fake_tool("submit", true);
    let (_root, service, _) = runtime_fixture(
        vec![
            vec![tool_call("edit", "submit", serde_json::json!({"value":1}))],
            vec![ChatDelta::Text("edited".into())],
        ],
        vec![tool],
    )
    .await;
    let conversation = service.create_conversation("Edit".into()).await.unwrap();
    let events = collect(
        service
            .send_message(&conversation.id, user("edit"))
            .await
            .unwrap(),
    )
    .await;
    let (id, _preview_token) = events
        .iter()
        .find_map(|event| match event {
            ChatDelta::ConfirmationRequired {
                confirmation_id,
                preview_token,
                ..
            } => Some((confirmation_id.clone(), preview_token.clone())),
            _ => None,
        })
        .unwrap();
    let invalid = service
        .decide_confirmation(
            &conversation.id,
            &id,
            crate::assistant::AssistantConfirmationDecision::Edit {
                arguments: serde_json::json!({"value":"bad"}),
                preview_token: "not-used-for-schema-invalid".into(),
            },
        )
        .await
        .err()
        .unwrap();
    assert!(matches!(invalid, HarnessError::InvalidToolArguments(_)));
    assert!(calls.lock().unwrap().is_empty());
    let edited = serde_json::json!({"value":9});
    let edited_token = service
        .preview_confirmation(&conversation.id, &id, edited.clone())
        .await
        .unwrap()
        .preview_token;
    collect(
        service
            .decide_confirmation(
                &conversation.id,
                &id,
                crate::assistant::AssistantConfirmationDecision::Edit {
                    arguments: edited,
                    preview_token: edited_token,
                },
            )
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(calls.lock().unwrap()[0].1, serde_json::json!({"value":9}));

    let (reject_tool, reject_calls) = fake_tool("rejectable", true);
    let (_root2, reject_service, _) = runtime_fixture(
        vec![
            vec![tool_call(
                "reject",
                "rejectable",
                serde_json::json!({"value":2}),
            )],
            vec![ChatDelta::Text("rejected".into())],
        ],
        vec![reject_tool],
    )
    .await;
    let rejected_conversation = reject_service
        .create_conversation("Reject".into())
        .await
        .unwrap();
    let events = collect(
        reject_service
            .send_message(&rejected_conversation.id, user("reject"))
            .await
            .unwrap(),
    )
    .await;
    let (id, _preview_token) = events
        .iter()
        .find_map(|event| match event {
            ChatDelta::ConfirmationRequired {
                confirmation_id,
                preview_token,
                ..
            } => Some((confirmation_id.clone(), preview_token.clone())),
            _ => None,
        })
        .unwrap();
    collect(
        reject_service
            .decide_confirmation(
                &rejected_conversation.id,
                &id,
                crate::assistant::AssistantConfirmationDecision::Reject(Some("not now".into())),
            )
            .await
            .unwrap(),
    )
    .await;
    assert!(reject_calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn cancellation_during_tool_invocation_is_terminal() {
    #[derive(Clone)]
    struct BlockingTool;
    #[async_trait]
    impl crate::AssistantTool for BlockingTool {
        fn name(&self) -> &str {
            "block"
        }
        fn description(&self) -> &str {
            "block"
        }
        fn json_schema(&self) -> serde_json::Value {
            object_schema()
        }
        fn requires_confirmation(&self) -> bool {
            false
        }
        async fn invoke(
            &self,
            _context: crate::ToolContext,
            _arguments: serde_json::Value,
        ) -> Result<serde_json::Value> {
            futures_util::future::pending().await
        }
    }
    let (_root, service, _) = runtime_fixture(
        vec![vec![tool_call(
            "block",
            "block",
            serde_json::json!({"value":1}),
        )]],
        vec![Arc::new(BlockingTool)],
    )
    .await;
    let conversation = service
        .create_conversation("Cancel tool".into())
        .await
        .unwrap();
    let mut stream = service
        .send_message(&conversation.id, user("go"))
        .await
        .unwrap();
    assert!(matches!(
        stream.next().await.unwrap().unwrap(),
        ChatDelta::ToolCall(_)
    ));
    timeout(Duration::from_secs(1), service.cancel(&conversation.id))
        .await
        .unwrap()
        .unwrap();
    let detail = service
        .get_conversation(&conversation.id, None)
        .await
        .unwrap();
    assert_eq!(
        detail.messages.last().unwrap().status,
        AssistantMessageStatus::Cancelled
    );
}

#[tokio::test]
async fn a_model_without_tool_support_fails_without_dropping_the_tool_list() {
    use crate::config::LlmConfig;
    use crate::LlmRoles;

    let root = workspace();
    let store = ConversationStore::open(&root.path().join("state.sqlite3"))
        .await
        .unwrap();
    let provider = Arc::new(ScriptedLlm {
        scripts: Mutex::new(std::collections::VecDeque::new()),
        requests: Mutex::new(Vec::new()),
    });
    struct NoTools(Arc<ScriptedLlm>);
    #[async_trait]
    impl LlmProvider for NoTools {
        async fn chat_stream(&self, request: ChatRequest) -> Result<ChatStream> {
            self.0.chat_stream(request).await
        }
        async fn list_models(&self) -> Result<Vec<LlmModel>> {
            Ok(vec![LlmModel {
                id: "text-model".into(),
                supports_tools: Some(false),
                supports_vision: Some(false),
            }])
        }
    }
    let provider: Arc<dyn LlmProvider> = Arc::new(NoTools(provider.clone()));
    let config = LlmConfig {
        base_url: "http://127.0.0.1:1".into(),
        text_model: "text-model".into(),
        ..LlmConfig::default()
    };
    let binding = LlmRoles::new(&config, Some(provider.clone()))
        .text()
        .await
        .unwrap();
    let (tool, calls) = fake_tool("requires_tools", false);
    let service =
        ConversationService::unbound(store, PromptTemplates::new(root.path().join("data")))
            .with_assistant_tools(vec![tool])
            .unwrap();
    let conversation = service
        .create_conversation_with_model("No tools".into(), "text-model".into())
        .await
        .unwrap();
    let error = service
        .send_message_with_binding(&conversation.id, user("go"), binding)
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("text-model"));
    assert!(error.to_string().contains("tools"));
    assert!(calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_model_that_loses_tool_support_cannot_claim_confirmation() {
    use crate::{config::LlmConfig, LlmRoles};

    let (tool, calls) = fake_tool("requires_tools", true);
    let (_root, service, provider) = runtime_fixture(
        vec![vec![tool_call(
            "confirm-lost-tools",
            "requires_tools",
            serde_json::json!({"value":7}),
        )]],
        vec![tool],
    )
    .await;
    let conversation = service
        .create_conversation("Lost tools".into())
        .await
        .unwrap();
    let events = collect(
        service
            .send_message(&conversation.id, user("submit"))
            .await
            .unwrap(),
    )
    .await;
    let (confirmation_id, preview_token) = events
        .iter()
        .find_map(|event| match event {
            ChatDelta::ConfirmationRequired {
                confirmation_id,
                preview_token,
                ..
            } => Some((confirmation_id.clone(), preview_token.clone())),
            _ => None,
        })
        .unwrap();

    struct NoTools(Arc<ScriptedLlm>);
    #[async_trait]
    impl LlmProvider for NoTools {
        async fn chat_stream(&self, request: ChatRequest) -> Result<ChatStream> {
            self.0.chat_stream(request).await
        }
        async fn list_models(&self) -> Result<Vec<LlmModel>> {
            Ok(vec![LlmModel {
                id: "text-model".into(),
                supports_tools: Some(false),
                supports_vision: Some(false),
            }])
        }
    }
    let no_tools: Arc<dyn LlmProvider> = Arc::new(NoTools(provider));
    let config = LlmConfig {
        base_url: "http://127.0.0.1:1".into(),
        text_model: "text-model".into(),
        ..LlmConfig::default()
    };
    let binding = LlmRoles::new(&config, Some(no_tools)).text().await.unwrap();
    let error = service
        .decide_confirmation_with_binding(
            &conversation.id,
            &confirmation_id,
            crate::assistant::AssistantConfirmationDecision::Confirm {
                preview_token: preview_token.clone(),
            },
            binding,
        )
        .await
        .err()
        .expect("unsupported model must fail before claiming");
    assert!(error.to_string().contains("text-model"));
    assert!(error.to_string().contains("tools"));
    assert!(calls.lock().unwrap().is_empty());
    let pending = service
        .pending_confirmation(&conversation.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pending.id, confirmation_id);
    assert_eq!(
        pending.status,
        crate::assistant::AssistantToolConfirmationStatus::Pending
    );
}

#[tokio::test]
async fn a_crash_after_claim_recovers_as_outcome_unknown_without_reinvocation() {
    let (tool, calls) = fake_tool("durable", true);
    let (_root, service, _) = runtime_fixture(
        vec![vec![tool_call(
            "crash",
            "durable",
            serde_json::json!({"value":1}),
        )]],
        vec![tool],
    )
    .await;
    let conversation = service
        .create_conversation("Crash recovery".into())
        .await
        .unwrap();
    let events = collect(
        service
            .send_message(&conversation.id, user("submit"))
            .await
            .unwrap(),
    )
    .await;
    let (confirmation_id, preview_token) = events
        .iter()
        .find_map(|event| match event {
            ChatDelta::ConfirmationRequired {
                confirmation_id,
                preview_token,
                ..
            } => Some((confirmation_id.clone(), preview_token.clone())),
            _ => None,
        })
        .unwrap();
    let claimed = service
        .test_claim_confirmation(&conversation.id, &confirmation_id)
        .await
        .unwrap();
    assert_eq!(
        claimed.status,
        crate::assistant::AssistantToolConfirmationStatus::Invoking
    );

    let detail = service
        .get_conversation(&conversation.id, None)
        .await
        .unwrap();
    let tool_message = detail.messages.last().unwrap();
    assert!(matches!(
        &tool_message.content,
        crate::ChatMessage::Tool { result, .. }
            if result["ok"] == false && result["error"].as_str().unwrap().contains("Outcome unknown")
    ));
    assert!(calls.lock().unwrap().is_empty());
    let audit = service
        .list_tool_audit(&conversation.id, None)
        .await
        .unwrap();
    assert!(audit.iter().any(|row| {
        row.decision == "outcome_unknown"
            && row.confirmation_status.as_deref() == Some("outcome_unknown")
    }));
    let retry = service
        .decide_confirmation(
            &conversation.id,
            &confirmation_id,
            crate::assistant::AssistantConfirmationDecision::Confirm {
                preview_token: preview_token.clone(),
            },
        )
        .await
        .err()
        .expect("outcome-unknown confirmations must not be replayed");
    assert!(matches!(retry, HarnessError::ToolConfirmationConflict(_)));
    assert!(calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn cancellation_during_confirmed_invocation_still_records_the_outcome() {
    struct CompletingTool {
        started: tokio::sync::Notify,
        release: tokio::sync::Notify,
        calls: std::sync::atomic::AtomicUsize,
    }
    #[async_trait]
    impl crate::AssistantTool for CompletingTool {
        fn name(&self) -> &str {
            "complete_after_cancel"
        }
        fn description(&self) -> &str {
            "completes after cancellation"
        }
        fn json_schema(&self) -> serde_json::Value {
            object_schema()
        }
        fn requires_confirmation(&self) -> bool {
            true
        }
        async fn invoke(
            &self,
            _context: crate::ToolContext,
            _arguments: serde_json::Value,
        ) -> Result<serde_json::Value> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.started.notify_one();
            self.release.notified().await;
            Ok(serde_json::json!({"completed":true}))
        }
    }
    let tool = Arc::new(CompletingTool {
        started: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
        calls: std::sync::atomic::AtomicUsize::new(0),
    });
    let (_root, service, _) = runtime_fixture(
        vec![vec![tool_call(
            "cancel-confirmed",
            "complete_after_cancel",
            serde_json::json!({"value":1}),
        )]],
        vec![tool.clone()],
    )
    .await;
    let conversation = service
        .create_conversation("Cancel confirmed".into())
        .await
        .unwrap();
    let events = collect(
        service
            .send_message(&conversation.id, user("submit"))
            .await
            .unwrap(),
    )
    .await;
    let (confirmation_id, preview_token) = events
        .iter()
        .find_map(|event| match event {
            ChatDelta::ConfirmationRequired {
                confirmation_id,
                preview_token,
                ..
            } => Some((confirmation_id.clone(), preview_token.clone())),
            _ => None,
        })
        .unwrap();
    let _stream = service
        .decide_confirmation(
            &conversation.id,
            &confirmation_id,
            crate::assistant::AssistantConfirmationDecision::Confirm {
                preview_token: preview_token.clone(),
            },
        )
        .await
        .unwrap();
    timeout(Duration::from_secs(1), tool.started.notified())
        .await
        .unwrap();
    let cancel_service = service.clone();
    let cancel_id = conversation.id.clone();
    let cancel = tokio::spawn(async move { cancel_service.cancel(&cancel_id).await });
    tokio::task::yield_now().await;
    tool.release.notify_one();
    timeout(Duration::from_secs(1), cancel)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(tool.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    let audit = service
        .list_tool_audit(&conversation.id, None)
        .await
        .unwrap();
    assert!(audit.iter().any(|row| {
        row.decision == "invocation_succeeded"
            && row.confirmation_status.as_deref() == Some("succeeded")
            && row.invocation_result == Some(serde_json::json!({"completed":true}))
    }));
}

#[tokio::test]
async fn conversation_service_rejects_unsupported_app_state_tool_schemas() {
    struct AppTool;
    #[async_trait]
    impl crate::AssistantTool for AppTool {
        fn name(&self) -> &str {
            "app_tool"
        }
        fn description(&self) -> &str {
            "invalid app tool"
        }
        fn json_schema(&self) -> serde_json::Value {
            serde_json::json!({"type":"string","format":"uuid"})
        }
        fn requires_confirmation(&self) -> bool {
            false
        }
        async fn invoke(
            &self,
            _context: crate::ToolContext,
            _arguments: serde_json::Value,
        ) -> Result<serde_json::Value> {
            unreachable!()
        }
    }

    let root = workspace();
    let store = ConversationStore::open(&root.path().join("state.sqlite3"))
        .await
        .unwrap();
    let service =
        ConversationService::unbound(store, PromptTemplates::new(root.path().join("data")));
    let error = service
        .with_assistant_tools(vec![Arc::new(AppTool)])
        .err()
        .expect("unsupported AppState tool schema must fail registration");
    assert!(matches!(
        error,
        HarnessError::Configuration(ref reason)
            if reason.contains("app_tool") && reason.contains("unsupported keyword 'format'")
    ));
}

#[derive(Clone)]
struct TierTool {
    name: &'static str,
    tier: crate::ConfirmationTier,
    confirmation: bool,
    calls: FakeToolCalls,
}

#[async_trait]
impl crate::AssistantTool for TierTool {
    fn name(&self) -> &str {
        self.name
    }
    fn description(&self) -> &str {
        "tiered test tool"
    }
    fn json_schema(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "upload_id": {"type": "string"},
                "note": {"type": "string"},
                "value": {"type": "integer"}
            },
            "required": [],
            "additionalProperties": false
        })
    }
    fn requires_confirmation(&self) -> bool {
        self.confirmation
    }
    fn confirmation_tier(&self) -> crate::ConfirmationTier {
        self.tier
    }
    async fn referenced_uploads(&self, arguments: &serde_json::Value) -> Result<Vec<String>> {
        Ok(arguments["upload_id"]
            .as_str()
            .map(str::to_owned)
            .into_iter()
            .collect())
    }
    async fn preview(&self, arguments: &serde_json::Value) -> Result<Option<serde_json::Value>> {
        Ok(Some(serde_json::json!({"echo": arguments})))
    }
    async fn invoke(
        &self,
        context: crate::ToolContext,
        arguments: serde_json::Value,
    ) -> Result<serde_json::Value> {
        self.calls.lock().unwrap().push((context, arguments));
        Ok(serde_json::json!({"written": true}))
    }
}

fn tier_tool(
    name: &'static str,
    tier: crate::ConfirmationTier,
    confirmation: bool,
) -> (Arc<dyn crate::AssistantTool>, FakeToolCalls) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    (
        Arc::new(TierTool {
            name,
            tier,
            confirmation,
            calls: calls.clone(),
        }),
        calls,
    )
}

async fn publish_upload(service: &ConversationService, marker: u8) -> String {
    let store = service.uploads.clone().expect("the fixture has uploads");
    let mut staged = store.stage("sketch.png").await.unwrap();
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend([marker; 16]);
    staged.write_chunk(&bytes).await.unwrap();
    staged.publish().await.unwrap().upload_id
}

async fn upload_fixture(
    scripts: Vec<Vec<ChatDelta>>,
    tools: Vec<Arc<dyn crate::AssistantTool>>,
) -> (TempDir, ConversationService, Arc<ScriptedLlm>) {
    let (root, service, llm) = runtime_fixture(scripts, tools).await;
    let uploads = crate::uploads::UploadStore::new(&root.path().join("uploads"), 1024 * 1024);
    (root, service.with_uploads(uploads), llm)
}

fn confirmation_event(events: &[ChatDelta]) -> (String, String, crate::ConfirmationTier) {
    events
        .iter()
        .find_map(|event| match event {
            ChatDelta::ConfirmationRequired {
                confirmation_id,
                preview_token,
                tier,
                ..
            } => Some((confirmation_id.clone(), preview_token.clone(), *tier)),
            _ => None,
        })
        .expect("a confirmation was requested")
}

#[tokio::test]
async fn the_tier_reaches_the_event_the_pending_record_and_the_audit_after_a_reload() {
    use crate::assistant::AssistantToolConfirmationStatus as Status;
    use crate::ConfirmationTier::{Compact, Full};

    let (compact, compact_calls) = tier_tool("compact", Compact, true);
    let (full, _) = tier_tool("full", Full, true);
    let (root, service, _) = runtime_fixture(
        vec![
            vec![tool_call("c1", "compact", serde_json::json!({"value": 1}))],
            vec![tool_call("f1", "full", serde_json::json!({"value": 2}))],
        ],
        vec![compact, full],
    )
    .await;
    let compact_conversation = service.create_conversation("Compact".into()).await.unwrap();
    let events = collect(
        service
            .send_message(&compact_conversation.id, user("edit"))
            .await
            .unwrap(),
    )
    .await;
    let (confirmation_id, preview_token, tier) = confirmation_event(&events);
    assert_eq!(tier, Compact);
    let full_conversation = service.create_conversation("Full".into()).await.unwrap();
    let events = collect(
        service
            .send_message(&full_conversation.id, user("run"))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(confirmation_event(&events).2, Full);

    // A reload is a new service over the same database.
    let reloaded_store = ConversationStore::open(&root.path().join("state.sqlite3"))
        .await
        .unwrap();
    let reloaded = ConversationService::unbound(
        reloaded_store,
        PromptTemplates::new(root.path().join("data")),
    );
    let pending = reloaded
        .pending_confirmation(&compact_conversation.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (pending.id.as_str(), pending.tier, pending.status),
        (confirmation_id.as_str(), Compact, Status::Pending)
    );
    let audit = reloaded
        .list_tool_audit(&compact_conversation.id, None)
        .await
        .unwrap();
    assert!(audit
        .iter()
        .all(|row| row.confirmation_tier == Some(Compact)));
    assert!(compact_calls.lock().unwrap().is_empty());

    collect(
        service
            .decide_confirmation(
                &compact_conversation.id,
                &confirmation_id,
                crate::assistant::AssistantConfirmationDecision::Confirm { preview_token },
            )
            .await
            .unwrap(),
    )
    .await;
    let audit = reloaded
        .list_tool_audit(&compact_conversation.id, None)
        .await
        .unwrap();
    assert!(audit.iter().any(
        |row| row.confirmation_status.as_deref() == Some("succeeded")
            && row.confirmation_tier == Some(Compact)
    ));
    let calls = compact_calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].0.confirmation_id.as_deref(),
        Some(confirmation_id.as_str())
    );
}

#[tokio::test]
async fn a_compact_confirmation_rejects_a_stale_token_and_a_second_decision() {
    use crate::assistant::AssistantConfirmationDecision as Decision;

    let (tool, calls) = tier_tool("compact", crate::ConfirmationTier::Compact, true);
    let (_root, service, _) = runtime_fixture(
        vec![
            vec![tool_call("c1", "compact", serde_json::json!({"value": 1}))],
            vec![ChatDelta::Text("done".into())],
        ],
        vec![tool],
    )
    .await;
    let conversation = service.create_conversation("Compact".into()).await.unwrap();
    let events = collect(
        service
            .send_message(&conversation.id, user("edit"))
            .await
            .unwrap(),
    )
    .await;
    let (id, token, _) = confirmation_event(&events);

    let stale = service
        .decide_confirmation(
            &conversation.id,
            &id,
            Decision::Confirm {
                preview_token: "0".repeat(64),
            },
        )
        .await
        .err()
        .expect("a stale token is refused");
    assert!(matches!(
        stale,
        HarnessError::ToolConfirmationPreviewMismatch { .. }
    ));
    let edited = service
        .decide_confirmation(
            &conversation.id,
            &id,
            Decision::Edit {
                arguments: serde_json::json!({"value": 2}),
                preview_token: token.clone(),
            },
        )
        .await
        .err()
        .expect("a token for other arguments is refused");
    assert!(matches!(
        edited,
        HarnessError::ToolConfirmationPreviewMismatch { .. }
    ));
    assert!(calls.lock().unwrap().is_empty(), "nothing was written");
    assert!(service
        .pending_confirmation(&conversation.id)
        .await
        .unwrap()
        .is_some());

    collect(
        service
            .decide_confirmation(
                &conversation.id,
                &id,
                Decision::Confirm {
                    preview_token: token.clone(),
                },
            )
            .await
            .unwrap(),
    )
    .await;
    let again = service
        .decide_confirmation(
            &conversation.id,
            &id,
            Decision::Confirm {
                preview_token: token,
            },
        )
        .await
        .err()
        .unwrap();
    assert!(matches!(again, HarnessError::ToolConfirmationConflict(_)));
    assert_eq!(calls.lock().unwrap().len(), 1, "one invocation");
}

#[tokio::test]
async fn an_interrupted_compact_invocation_settles_as_outcome_unknown_and_is_not_repeated() {
    let (tool, calls) = tier_tool("compact", crate::ConfirmationTier::Compact, true);
    let (_root, service, _) = runtime_fixture(
        vec![vec![tool_call(
            "c1",
            "compact",
            serde_json::json!({"value": 1}),
        )]],
        vec![tool],
    )
    .await;
    let conversation = service.create_conversation("Crash".into()).await.unwrap();
    let events = collect(
        service
            .send_message(&conversation.id, user("edit"))
            .await
            .unwrap(),
    )
    .await;
    let (id, token, tier) = confirmation_event(&events);
    assert_eq!(tier, crate::ConfirmationTier::Compact);
    service
        .test_claim_confirmation(&conversation.id, &id)
        .await
        .unwrap();
    let detail = service
        .get_conversation(&conversation.id, None)
        .await
        .unwrap();
    assert!(matches!(
        &detail.messages.last().unwrap().content,
        crate::ChatMessage::Tool { result, .. }
            if result["ok"] == false && result["error"].as_str().unwrap().contains("Outcome unknown")
    ));
    let audit = service
        .list_tool_audit(&conversation.id, None)
        .await
        .unwrap();
    assert!(audit.iter().any(|row| row.decision == "outcome_unknown"
        && row.confirmation_tier == Some(crate::ConfirmationTier::Compact)));
    let retry = service
        .decide_confirmation(
            &conversation.id,
            &id,
            crate::assistant::AssistantConfirmationDecision::Confirm {
                preview_token: token,
            },
        )
        .await
        .err()
        .unwrap();
    assert!(matches!(retry, HarnessError::ToolConfirmationConflict(_)));
    assert!(calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn attachments_are_persisted_and_described_to_the_model_without_their_pixels() {
    let (_root, service, llm) = upload_fixture(
        vec![
            vec![ChatDelta::Text("seen".into())],
            vec![ChatDelta::Text("again".into())],
        ],
        Vec::new(),
    )
    .await;
    let upload = publish_upload(&service, 1).await;
    let conversation = service.create_conversation("Attach".into()).await.unwrap();
    collect(
        service
            .send_message_with_attachments(
                &conversation.id,
                user("my sketch"),
                std::slice::from_ref(&upload),
            )
            .await
            .unwrap(),
    )
    .await;
    let detail = service
        .get_conversation(&conversation.id, None)
        .await
        .unwrap();
    let message = &detail.messages[0];
    assert_eq!(message.attachments.len(), 1);
    assert_eq!(message.attachments[0].upload_id, upload);
    assert_eq!(message.attachments[0].media_type, "image/png");
    assert_eq!(message.attachments[0].byte_size, 24);
    assert!(
        matches!(&message.content, crate::ChatMessage::User(content) if content.len() == 1),
        "the stored content is exactly what the user wrote"
    );

    collect(
        service
            .send_message(&conversation.id, user("and now?"))
            .await
            .unwrap(),
    )
    .await;
    for request in llm.requests.lock().unwrap().iter() {
        let first = request
            .messages
            .iter()
            .find_map(|message| match message {
                crate::ChatMessage::User(content) => Some(content),
                _ => None,
            })
            .unwrap();
        assert!(
            first
                .iter()
                .all(|part| matches!(part, ChatContent::Text(_))),
            "no image bytes reach the text role"
        );
        let note = first
            .iter()
            .filter_map(|part| match part {
                ChatContent::Text(text) => Some(text.as_str()),
                ChatContent::Image { .. } => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(note.contains(&upload) && note.contains("image/png") && note.contains("24 bytes"));
        assert!(note.contains("never invent, guess or choose"));
    }
}

#[tokio::test]
async fn attachments_must_exist_be_distinct_and_bounded() {
    let (_root, service, _) = upload_fixture(Vec::new(), Vec::new()).await;
    let conversation = service.create_conversation("Bad".into()).await.unwrap();
    let upload = publish_upload(&service, 2).await;
    let attempt = |ids: Vec<String>| {
        let service = service.clone();
        let id = conversation.id.clone();
        async move {
            service
                .send_message_with_attachments(&id, user("hi"), &ids)
                .await
                .err()
                .expect("refused")
                .to_string()
        }
    };
    assert!(attempt(vec![format!("sha256:{}", "0".repeat(64))])
        .await
        .contains("not an existing upload"));
    assert!(attempt(vec!["../../etc/passwd".into()])
        .await
        .contains("not an existing upload"));
    assert!(attempt(vec![upload.clone(), upload.clone()])
        .await
        .contains("more than once"));
    assert!(attempt(vec![upload.clone(); 9]).await.contains("at most 8"));
    let detail = service
        .get_conversation(&conversation.id, None)
        .await
        .unwrap();
    assert!(
        detail.messages.is_empty(),
        "a refused message writes nothing"
    );
}

fn script(llm: &ScriptedLlm, deltas: Vec<ChatDelta>) {
    llm.scripts.lock().unwrap().push_back(deltas);
}

#[tokio::test]
async fn a_tool_may_name_only_an_upload_attached_in_this_conversation() {
    use crate::ConfirmationTier::Compact;

    let (tool, calls) = tier_tool("attach", Compact, true);
    let (auto, auto_calls) = tier_tool("auto", Compact, false);
    let (_root, service, llm) = upload_fixture(Vec::new(), vec![tool, auto]).await;
    let mine = publish_upload(&service, 3).await;
    let theirs = publish_upload(&service, 4).await;

    // Never attached anywhere: refused before a preview, with no card.
    script(
        &llm,
        vec![tool_call(
            "a1",
            "attach",
            serde_json::json!({"upload_id": theirs}),
        )],
    );
    script(&llm, vec![ChatDelta::Text("noted".into())]);
    let conversation = service.create_conversation("Own".into()).await.unwrap();
    collect(
        service
            .send_message_with_attachments(
                &conversation.id,
                user("attach it"),
                std::slice::from_ref(&mine),
            )
            .await
            .unwrap(),
    )
    .await;
    assert!(service
        .pending_confirmation(&conversation.id)
        .await
        .unwrap()
        .is_none());
    assert!(calls.lock().unwrap().is_empty());
    let detail = service
        .get_conversation(&conversation.id, None)
        .await
        .unwrap();
    let refusal = detail
        .messages
        .iter()
        .find_map(|message| match &message.content {
            crate::ChatMessage::Tool { result, .. } => Some(result.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(refusal["ok"], false);
    let error = refusal["error"].as_str().unwrap();
    assert!(
        error.contains("not attached by the user in this conversation"),
        "{error}"
    );
    assert!(error.contains("nothing was done"));
    let audit = service
        .list_tool_audit(&conversation.id, None)
        .await
        .unwrap();
    assert!(audit
        .iter()
        .any(|row| row.validation_outcome == "invalid" && row.tool == "attach"));

    // Attached in another conversation is not attached here.
    let other = service.create_conversation("Other".into()).await.unwrap();
    script(&llm, vec![ChatDelta::Text("ok".into())]);
    collect(
        service
            .send_message_with_attachments(&other.id, user("here"), std::slice::from_ref(&theirs))
            .await
            .unwrap(),
    )
    .await;
    let third = service.create_conversation("Third".into()).await.unwrap();
    script(
        &llm,
        vec![tool_call(
            "a2",
            "attach",
            serde_json::json!({"upload_id": theirs}),
        )],
    );
    script(&llm, vec![ChatDelta::Text("noted".into())]);
    collect(
        service
            .send_message(&third.id, user("use the other conversation's image"))
            .await
            .unwrap(),
    )
    .await;
    assert!(service
        .pending_confirmation(&third.id)
        .await
        .unwrap()
        .is_none());
    assert!(calls.lock().unwrap().is_empty());

    // An automatic tool is held to the same rule.
    script(
        &llm,
        vec![tool_call(
            "a3",
            "auto",
            serde_json::json!({"upload_id": theirs}),
        )],
    );
    script(&llm, vec![ChatDelta::Text("noted".into())]);
    collect(
        service
            .send_message(&third.id, user("run it"))
            .await
            .unwrap(),
    )
    .await;
    assert!(auto_calls.lock().unwrap().is_empty());

    // Where the user did attach it, the same call goes ahead.
    script(
        &llm,
        vec![tool_call(
            "a4",
            "auto",
            serde_json::json!({"upload_id": theirs}),
        )],
    );
    script(&llm, vec![ChatDelta::Text("done".into())]);
    collect(
        service
            .send_message(&other.id, user("run it"))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(auto_calls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn an_attached_upload_is_accepted_and_an_edit_cannot_swap_in_another_one() {
    use crate::{assistant::AssistantConfirmationDecision as Decision, ConfirmationTier::Compact};

    let (tool, calls) = tier_tool("attach", Compact, true);
    let (_root, service, llm) = upload_fixture(
        vec![vec![tool_call(
            "a1",
            "attach",
            serde_json::json!({"upload_id": "PLACEHOLDER"}),
        )]],
        vec![tool],
    )
    .await;
    let attached = publish_upload(&service, 4).await;
    let other = publish_upload(&service, 5).await;
    llm.scripts.lock().unwrap().clear();
    llm.scripts.lock().unwrap().push_back(vec![tool_call(
        "a1",
        "attach",
        serde_json::json!({"upload_id": attached}),
    )]);
    llm.scripts
        .lock()
        .unwrap()
        .push_back(vec![ChatDelta::Text("done".into())]);
    let conversation = service.create_conversation("Mine".into()).await.unwrap();
    let events = collect(
        service
            .send_message_with_attachments(
                &conversation.id,
                user("my sketch"),
                std::slice::from_ref(&attached),
            )
            .await
            .unwrap(),
    )
    .await;
    let (id, token, tier) = confirmation_event(&events);
    assert_eq!(tier, Compact);
    let preview = service
        .preview_confirmation(
            &conversation.id,
            &id,
            serde_json::json!({"upload_id": other}),
        )
        .await
        .expect_err("an edit to another upload is refused before a preview");
    assert!(
        matches!(preview, HarnessError::InvalidToolArguments(_)),
        "{preview:?}"
    );
    let edit = service
        .decide_confirmation(
            &conversation.id,
            &id,
            Decision::Edit {
                arguments: serde_json::json!({"upload_id": other}),
                preview_token: token.clone(),
            },
        )
        .await
        .err()
        .unwrap();
    assert!(matches!(edit, HarnessError::InvalidToolArguments(_)));
    assert!(calls.lock().unwrap().is_empty());
    assert!(service
        .pending_confirmation(&conversation.id)
        .await
        .unwrap()
        .is_some());

    collect(
        service
            .decide_confirmation(
                &conversation.id,
                &id,
                Decision::Confirm {
                    preview_token: token,
                },
            )
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(calls.lock().unwrap().len(), 1);
}

/// Whether the note became a pending card, and the refusal the model was told.
async fn pending_after_a_note(
    service: &ConversationService,
    llm: &ScriptedLlm,
    note: &str,
) -> (bool, Option<String>) {
    llm.scripts.lock().unwrap().clear();
    script(
        llm,
        vec![tool_call("n1", "note", serde_json::json!({"note": note}))],
    );
    script(llm, vec![ChatDelta::Text("noted".into())]);
    let conversation = service.create_conversation("Note".into()).await.unwrap();
    collect(
        service
            .send_message(&conversation.id, user("note it"))
            .await
            .unwrap(),
    )
    .await;
    let pending = service
        .pending_confirmation(&conversation.id)
        .await
        .unwrap()
        .is_some();
    let detail = service
        .get_conversation(&conversation.id, None)
        .await
        .unwrap();
    let refusal = detail
        .messages
        .iter()
        .find_map(|message| match &message.content {
            crate::ChatMessage::Tool { result, .. } => result["error"].as_str().map(str::to_owned),
            _ => None,
        });
    (pending, refusal)
}

#[tokio::test]
async fn an_undeclared_digest_is_enforced_only_when_it_is_or_may_be_a_stored_upload() {
    use crate::ConfirmationTier::Compact;

    let digest = format!("sha256:{}", "cd".repeat(32));
    let hash = digest.strip_prefix("sha256:").unwrap();

    // The store reports it absent: a lookalike such as a profile revision.
    let (tool, _) = tier_tool("note", Compact, true);
    let (_root, service, llm) = upload_fixture(Vec::new(), vec![tool]).await;
    let (pending, refusal) = pending_after_a_note(&service, &llm, &digest).await;
    assert!(
        pending && refusal.is_none(),
        "an absent upload is not enforced"
    );

    // The store holds a readable upload the user never attached.
    let stored = publish_upload(&service, 8).await;
    let (pending, events) = pending_after_a_note(&service, &llm, &stored).await;
    assert!(!pending && events.unwrap().contains("not attached by the user"));

    // The store cannot read the entry: fail closed.
    let (tool, _) = tier_tool("note", Compact, true);
    let (root, service, llm) = upload_fixture(Vec::new(), vec![tool]).await;
    let entry = root.path().join("uploads").join(hash);
    std::fs::create_dir_all(&entry).unwrap();
    std::fs::write(entry.join("metadata.json"), "{").unwrap();
    let (pending, events) = pending_after_a_note(&service, &llm, &digest).await;
    assert!(!pending && events.unwrap().contains("not attached by the user"));

    // No upload store: nothing can be resolved, so every candidate is enforced.
    let (tool, _) = tier_tool("note", Compact, true);
    let (_root, service, llm) = runtime_fixture(Vec::new(), vec![tool]).await;
    let (pending, events) = pending_after_a_note(&service, &llm, &digest).await;
    assert!(!pending && events.unwrap().contains("not attached by the user"));
}
