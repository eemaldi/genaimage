//! Extension contracts and explicit application wiring. No runtime plugin loading.

use std::{collections::BTreeMap, pin::Pin, sync::Arc};

use async_trait::async_trait;
use futures_core::Stream;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use tokio_util::{sync::CancellationToken, task::TaskTracker};

use crate::{
    config::ComfyUiProfile,
    sinks::{spawn_sink, SinkRuntime, SinkStatus},
    Event, EventBus, EventEnvelope, HarnessError, ImageBackend, ResolvedConfig, Result,
    ResyncReason,
};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<ChatMessage>,
    pub tools: Vec<ToolDefinition>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatMessage {
    System(String),
    User(Vec<ChatContent>),
    Assistant {
        text: String,
        tool_calls: Vec<ToolCall>,
    },
    Tool {
        call_id: String,
        result: Value,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatContent {
    Text(String),
    Image { media_type: String, bytes: Vec<u8> },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ToolContext {
    pub conversation_id: String,
    pub tool_call_id: String,
    /// Stable confirmation identifier. Confirmed tools can use this as an
    /// idempotency key when resuming an interrupted invocation.
    pub confirmation_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatDelta {
    Text(String),
    /// A complete call with parsed arguments, not an incremental JSON fragment.
    ToolCall(ToolCall),
    ToolResult {
        tool_call_id: String,
        tool: String,
        ok: bool,
        result: Option<Value>,
        error: Option<String>,
    },
    ConfirmationRequired {
        confirmation_id: String,
        conversation_id: String,
        tool_call_id: String,
        tool: String,
        arguments: Value,
        json_schema: Value,
        preview: Option<Value>,
        preview_token: String,
        /// How the client renders the confirmation; the protocol is the same.
        tier: ConfirmationTier,
    },
}

/// Dropping the stream must cancel in-flight provider work and release its resources.
pub type ChatStream = Pin<Box<dyn Stream<Item = Result<ChatDelta>> + Send>>;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct LlmModel {
    pub id: String,
    /// `None` when no server, listing or override reports it: unknown, never assumed.
    pub supports_tools: Option<bool>,
    pub supports_vision: Option<bool>,
}

/// What a server affirmatively reports about a model; `None` means no evidence.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ReportedCapabilities {
    pub tools: Option<bool>,
    pub vision: Option<bool>,
}

/// Streams chat for the explicitly selected model, including tool proposals and
/// vision inputs. Unsupported capabilities must fail rather than silently
/// switch models or discard prompts, images or tools. Reject a request for
/// known unsupported capabilities with [`HarnessError::Configuration`] naming
/// the model and capability before returning a stream.
///
/// A request that [`crate::llm_context::required_tokens`] says cannot fit the
/// context window must fail with an actionable [`HarnessError::ContextWindow`]
/// rather than reach a server that would silently truncate it.
///
/// Tool calls are proposals, not confirmation or permission to submit a run.
#[async_trait]
pub trait LlmProvider: Send + Sync {
    async fn chat_stream(&self, request: ChatRequest) -> Result<ChatStream>;
    async fn list_models(&self) -> Result<Vec<LlmModel>>;
    /// Capabilities the server reports for one model, for diagnostics only.
    /// The default reports no evidence.
    async fn reported_capabilities(&self, _model: &str) -> Result<ReportedCapabilities> {
        Ok(ReportedCapabilities::default())
    }

    /// What the server reports about one model beyond the listing (Ollama's
    /// `/api/show`), without listing again. The default reports no evidence.
    async fn model_details(&self, _model: &str) -> Result<ReportedCapabilities> {
        Ok(ReportedCapabilities::default())
    }

    /// What the provider knows about the context window it will use for `model`.
    async fn context_window(&self, _model: &str) -> Result<ContextWindow> {
        Ok(ContextWindow::Unknown)
    }
}

/// The context window of a model, in tokens. Unknown is never guessed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContextWindow {
    Unknown,
    /// A window the provider was told or enforces.
    Fixed(u32),
    /// The provider sizes the window to each request, up to `max` tokens: the
    /// model's own maximum or a safety cap, whichever is lower. `model_max` is
    /// the model's own maximum, `None` when it is unknown.
    Sized {
        max: u32,
        model_max: Option<u32>,
    },
}

/// How a client renders a confirmation. The protocol never differs: both tiers
/// pause the call, bind the decision to the `preview_token` of a deterministic,
/// side-effect-free preview and use the confirmation ID as the idempotency key.
/// `Compact` is for edits that append a new version or record a decision, so a
/// client may offer one tap, with an undo where the operation has one. Runs,
/// batches, reruns and settings changes are `Full`.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfirmationTier {
    #[default]
    Full,
    Compact,
}

impl ConfirmationTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Compact => "compact",
        }
    }

    pub(crate) fn parse(value: &str) -> Result<Self> {
        match value {
            "full" => Ok(Self::Full),
            "compact" => Ok(Self::Compact),
            _ => Err(HarnessError::Database(format!(
                "unknown assistant confirmation tier '{value}'"
            ))),
        }
    }
}

/// The tool runtime validates arguments against the schema and obtains any
/// required user confirmation before invoking the tool. `requires_confirmation`
/// is metadata, not enforcement. An assistant must never submit a run without
/// explicit user approval of the effective proposal, regardless of tool metadata.
/// A confirmation tool may implement the read-only `preview` hook so the pause
/// payload can show values resolved from presets, defaults and inherited inputs.
/// The runtime supplies the invocation context after approval; tools must treat
/// `confirmation_id` as an idempotency key for confirmed operations.
///
/// `confirmation_tier` only selects how a client renders the pause of a tool
/// whose `requires_confirmation` is true; it never relaxes the protocol.
/// `referenced_uploads` names every upload the arguments use. The runtime
/// refuses, before any preview or invocation, an upload that the user did not
/// attach to a message of the same conversation, because the assistant never
/// chooses image inputs. It also scans every string in the arguments, so a tool
/// that does not declare an upload is still refused one; declare it for a clear
/// message, and a tool whose schema can carry an upload must (a conformance test
/// checks the built-in tools).
#[async_trait]
pub trait AssistantTool: Send + Sync {
    fn name(&self) -> &str;
    fn description(&self) -> &str;
    fn json_schema(&self) -> Value;
    fn requires_confirmation(&self) -> bool;
    fn confirmation_tier(&self) -> ConfirmationTier {
        ConfirmationTier::Full
    }
    async fn referenced_uploads(&self, _arguments: &Value) -> Result<Vec<String>> {
        Ok(Vec::new())
    }
    async fn preview(&self, _arguments: &Value) -> Result<Option<Value>> {
        Ok(None)
    }
    /// The preview for one confirmation. A tool that derives a value from the
    /// confirmation ID, such as the seeds of a variation batch, overrides this;
    /// the runtime uses it for every preview of that confirmation (the card,
    /// each edit and every decision), so the derived value never changes. The
    /// default ignores the ID.
    async fn preview_for(
        &self,
        _confirmation_id: &str,
        arguments: &Value,
    ) -> Result<Option<Value>> {
        self.preview(arguments).await
    }
    async fn invoke(&self, context: ToolContext, arguments: Value) -> Result<Value>;
}

/// A sink must resynchronise its state when delivery reports a gap.
#[derive(Clone, Debug)]
pub enum SinkNotification {
    Event(Box<EventEnvelope>),
    ResyncRequired(ResyncReason),
}

/// Consumes bus notifications away from the publisher's execution path.
#[async_trait]
pub trait EventSink: Send + Sync {
    async fn handle(&self, notification: &SinkNotification) -> Result<()>;
}

/// Holds application-supplied extensions without depending on concrete adapters.
/// The current configuration selects a single image backend; other extension
/// kinds are available for explicit registration, not configured yet.
#[derive(Default)]
pub struct ExtensionRegistry {
    image_backends: BTreeMap<String, Arc<dyn ImageBackend>>,
    llm_providers: BTreeMap<String, Arc<dyn LlmProvider>>,
    assistant_tools: BTreeMap<String, Arc<dyn AssistantTool>>,
    event_sinks: BTreeMap<String, RegisteredSink>,
}

struct RegisteredSink {
    sink: Arc<dyn EventSink>,
    status: Arc<SinkStatus>,
    wants: EventFilter,
}

/// Chooses which events a sink receives.
pub type EventFilter = Arc<dyn Fn(&Event) -> bool + Send + Sync>;

pub const COMFYUI_BACKEND: &str = "comfyui";

impl ExtensionRegistry {
    /// Build the configured ComfyUI backend with the supplied adapter factory.
    /// A factory failure is returned, never replaced by a default.
    pub fn from_config<B: ImageBackend + 'static>(
        config: &ResolvedConfig,
        connect: impl FnOnce(&ComfyUiProfile) -> Result<B>,
    ) -> Result<Self> {
        let mut registry = Self::default();
        registry.register_image_backend(COMFYUI_BACKEND, Arc::new(connect(&config.comfyui)?))?;
        Ok(registry)
    }

    pub fn register_image_backend(
        &mut self,
        name: &str,
        backend: Arc<dyn ImageBackend>,
    ) -> Result<()> {
        register(&mut self.image_backends, "image backend", name, backend)
    }

    pub fn image_backend(&self, name: &str) -> Option<Arc<dyn ImageBackend>> {
        self.image_backends.get(name).cloned()
    }

    pub fn register_llm_provider(
        &mut self,
        name: &str,
        provider: Arc<dyn LlmProvider>,
    ) -> Result<()> {
        register(&mut self.llm_providers, "LLM provider", name, provider)
    }

    pub fn llm_provider(&self, name: &str) -> Option<Arc<dyn LlmProvider>> {
        self.llm_providers.get(name).cloned()
    }

    pub fn register_assistant_tool(&mut self, tool: Arc<dyn AssistantTool>) -> Result<()> {
        let name = tool.name().to_owned();
        let schema = tool.json_schema();
        crate::tool_schema::validate_schema(&schema).map_err(|error| {
            HarnessError::Configuration(format!(
                "assistant tool '{name}' has an unsupported JSON schema: {error}"
            ))
        })?;
        register(&mut self.assistant_tools, "assistant tool", &name, tool)
    }

    pub fn assistant_tool(&self, name: &str) -> Option<Arc<dyn AssistantTool>> {
        self.assistant_tools.get(name).cloned()
    }

    pub fn assistant_tools(&self) -> Vec<Arc<dyn AssistantTool>> {
        self.assistant_tools.values().cloned().collect()
    }

    /// Register a sink that receives every event, reported with kind
    /// `extension`.
    pub fn register_event_sink(&mut self, name: &str, sink: Arc<dyn EventSink>) -> Result<()> {
        let status = SinkStatus::new(name, "extension");
        self.register_event_sink_with(name, sink, status, Arc::new(|_| true))
    }

    /// Register a sink with its own status, shared with the sink if it records
    /// delivery detail, and an event filter.
    pub fn register_event_sink_with(
        &mut self,
        name: &str,
        sink: Arc<dyn EventSink>,
        status: Arc<SinkStatus>,
        wants: EventFilter,
    ) -> Result<()> {
        if self.event_sinks.contains_key(name) {
            return Err(HarnessError::Configuration(format!(
                "event sink '{name}' is already registered"
            )));
        }
        self.event_sinks.insert(
            name.to_owned(),
            RegisteredSink {
                sink,
                status,
                wants,
            },
        );
        Ok(())
    }

    pub fn event_sink(&self, name: &str) -> Option<Arc<dyn EventSink>> {
        self.event_sinks
            .get(name)
            .map(|registered| Arc::clone(&registered.sink))
    }

    /// Start the bounded queue and delivery loop of every registered sink
    /// through [`crate::sinks::spawn_sink`], the only forwarding path. Call once
    /// per bus after registration, from a Tokio runtime. Cancel `shutdown` and
    /// wait on `tracker` to stop; read delivery state from
    /// `EventBus::sink_statuses`.
    pub fn forward_event_sinks(
        &self,
        bus: &EventBus,
        runtime: SinkRuntime,
        shutdown: &CancellationToken,
        tracker: &TaskTracker,
    ) {
        for registered in self.event_sinks.values() {
            let wants = Arc::clone(&registered.wants);
            spawn_sink(
                bus,
                Arc::clone(&registered.sink),
                Arc::clone(&registered.status),
                move |event| wants(event),
                runtime,
                shutdown,
                tracker,
            );
        }
    }
}

fn register<T: ?Sized>(
    entries: &mut BTreeMap<String, Arc<T>>,
    kind: &str,
    name: &str,
    extension: Arc<T>,
) -> Result<()> {
    use std::collections::btree_map::Entry;

    match entries.entry(name.to_owned()) {
        Entry::Vacant(entry) => {
            entry.insert(extension);
            Ok(())
        }
        Entry::Occupied(_) => Err(HarnessError::Configuration(format!(
            "{kind} '{name}' is already registered"
        ))),
    }
}
