//! The loopback HTTP adapter for GenAImage.

mod listener;
mod portal;
mod problem;
mod routes;
mod security;
mod settings;
mod setup;
mod workflow_index;

use std::{
    collections::HashSet,
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    extract::DefaultBodyLimit,
    http::{HeaderName, Request},
    middleware, Router,
};
use genaimage_core::{
    assistant::{ConversationService, PromptTemplates},
    models::{LlmModelManager, PullRegistry},
    Event, Harness, HarnessError, LlmRoles, ReceiveError, RunRecord, RunStatus, TaskHost,
};
use genaimage_llm::{
    OllamaModelManager, OpenAiCompatibleProvider, OpenAiCompatibleProviderOptions,
};
use tokio::task::JoinHandle;
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use tower_http::{
    request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer},
    trace::{DefaultOnResponse, TraceLayer},
};
use tracing::Level;
use workflow_index::WorkflowIndexCache;

pub use listener::{serve, serve_on_listener};
pub use portal::PortalDevProxy;
pub use problem::Problem;
pub use routes::openapi;

const REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");

#[derive(Clone)]
pub struct AppState {
    settings: Arc<settings::SettingsState>,
    portal_dev: Option<PortalDevProxy>,
    workflow_index: Arc<WorkflowIndexCache>,
    llm_roles: LlmRoles,
    conversation_service: ConversationService,
    model_manager: Option<Arc<dyn LlmModelManager>>,
    /// Why the startup LLM configuration produced no model manager.
    model_manager_error: Option<String>,
    pulls: PullRegistry,
    // Shared by tasks from every active-harness generation.
    lifecycle: Arc<Lifecycle>,
}

impl std::fmt::Debug for AppState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AppState")
            .field("settings", &self.settings)
            .field("llm_roles", &self.llm_roles)
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct Lifecycle {
    admission: Mutex<()>,
    shutdown: CancellationToken,
    deadline: CancellationToken,
    tasks: TaskTracker,
    monitors: Mutex<HashSet<String>>,
}

impl Lifecycle {
    fn spawn_task<T: Send + 'static>(
        &self,
        future: impl Future<Output = T> + Send + 'static,
    ) -> Option<JoinHandle<T>> {
        let _admission = self.admission.lock().expect("task admission lock");
        if self.shutdown.is_cancelled() {
            return None;
        }
        Some(self.tasks.spawn(future))
    }
}

/// Lets core tools start work that the server tracks and drains at shutdown.
struct LifecycleHost(Arc<Lifecycle>);

impl TaskHost for LifecycleHost {
    fn shutdown(&self) -> CancellationToken {
        self.0.shutdown.clone()
    }

    fn deadline(&self) -> CancellationToken {
        self.0.deadline.clone()
    }

    fn spawn(&self, task: std::pin::Pin<Box<dyn Future<Output = ()> + Send>>) -> bool {
        self.0.spawn_task(task).is_some()
    }
}

struct MonitorRegistration(Arc<Lifecycle>, String);

impl Drop for MonitorRegistration {
    fn drop(&mut self) {
        self.0
            .monitors
            .lock()
            .expect("monitor lock")
            .remove(&self.1);
    }
}

impl AppState {
    pub fn new(harness: Arc<Harness>) -> Self {
        let llm_roles = LlmRoles::new(&harness.config().llm, None);
        let conversation_service = ConversationService::unbound(
            harness.conversation_store(),
            PromptTemplates::new(harness.config().data_dir()),
        )
        .with_uploads(harness.uploads());
        let lifecycle = Arc::<Lifecycle>::default();
        harness.set_task_host(Arc::new(LifecycleHost(lifecycle.clone())));
        // LLM endpoint settings need a restart, so the startup configuration is the live one.
        let llm = &harness.config().llm;
        let (model_manager, model_manager_error) = if llm.base_url.is_empty() {
            (None, None)
        } else {
            match OpenAiCompatibleProvider::new(OpenAiCompatibleProviderOptions::from_config(llm)) {
                Ok(provider) => (
                    Some(Arc::new(OllamaModelManager::new(provider)) as Arc<dyn LlmModelManager>),
                    None,
                ),
                Err(error) => {
                    let message = error.to_string().replace(
                        llm.api_key
                            .as_deref()
                            .filter(|key| !key.is_empty())
                            .unwrap_or("\0"),
                        "<redacted>",
                    );
                    (None, Some(message.chars().take(300).collect()))
                }
            }
        };
        Self {
            settings: Arc::new(settings::SettingsState::new(harness)),
            model_manager,
            model_manager_error,
            pulls: PullRegistry::new(lifecycle.shutdown.clone()),
            lifecycle,
            portal_dev: None,
            workflow_index: Arc::default(),
            llm_roles,
            conversation_service,
        }
    }

    pub fn with_llm_roles(mut self, llm_roles: LlmRoles) -> Self {
        self.llm_roles = llm_roles;
        self
    }

    /// Replaces the model manager built from the startup `llm` configuration.
    pub fn with_model_manager(mut self, manager: Arc<dyn LlmModelManager>) -> Self {
        self.model_manager = Some(manager);
        self.model_manager_error = None;
        self
    }

    pub fn with_assistant_tools(
        mut self,
        tools: Vec<Arc<dyn genaimage_core::AssistantTool>>,
    ) -> Result<Self, HarnessError> {
        self.conversation_service = self.conversation_service.with_assistant_tools(tools)?;
        Ok(self)
    }

    /// Serve the portal through Vite instead of using embedded assets.
    pub fn with_portal_dev(mut self, proxy: PortalDevProxy) -> Self {
        self.portal_dev = Some(proxy);
        self
    }

    /// Snapshot the active harness once per request or background operation.
    pub fn harness(&self) -> Arc<Harness> {
        self.settings.harness()
    }

    pub fn llm_roles(&self) -> &LlmRoles {
        &self.llm_roles
    }

    pub(crate) fn conversation_service(&self) -> ConversationService {
        self.conversation_service.clone()
    }

    /// Starts graceful draining and notifies long-lived handlers. Idempotent.
    pub fn begin_shutdown(&self) {
        let _admission = self
            .lifecycle
            .admission
            .lock()
            .expect("task admission lock");
        self.lifecycle.shutdown.cancel();
        self.lifecycle.tasks.close();
    }

    /// Resolves when graceful draining starts, even if it has already started.
    /// Long-lived response streams (such as SSE) should await this to close
    /// without holding up server shutdown.
    pub async fn wait_for_shutdown(&self) {
        self.lifecycle.shutdown.cancelled().await;
    }

    fn spawn_run_task<T: Send + 'static>(
        &self,
        future: impl Future<Output = T> + Send + 'static,
    ) -> Option<JoinHandle<T>> {
        self.lifecycle.spawn_task(future)
    }

    fn ensure_run_monitor(&self, harness: Arc<Harness>, id: String) {
        if !self
            .lifecycle
            .monitors
            .lock()
            .expect("monitor lock")
            .insert(id.clone())
        {
            return;
        }
        let registration = MonitorRegistration(self.lifecycle.clone(), id);
        self.spawn_run_task(async move {
            let MonitorRegistration(lifecycle, id) = &registration;
            if let Err(error) = harness.monitor_run(id, &lifecycle.shutdown, &lifecycle.deadline).await {
                tracing::warn!(run_id = id, %error, "Run monitoring stopped; reconcile to refresh the state");
            }
        });
    }

    /// Monitors every run that reaches the queue, whoever submitted it. A run
    /// submitted by the assistant, which has no HTTP handler of its own, is
    /// otherwise never polled to its end. The subscription is taken before this
    /// returns, so no event after it is missed, and the task is tracked so that
    /// shutdown drains it. After a lagged or invalidated stream the runs still in
    /// flight are scanned, since events were dropped.
    pub(crate) fn start_run_monitor_bridge(&self) {
        let state = self.clone();
        let mut events = state.harness().events().subscribe();
        let admitted = self.spawn_run_task(async move {
            // Runs an earlier process left in flight, with the stream already subscribed.
            state.monitor_in_flight_runs().await;
            loop {
                let received = tokio::select! {
                    biased;
                    () = state.lifecycle.shutdown.cancelled() => return,
                    received = events.recv() => received,
                };
                match received {
                    Ok(envelope) => match envelope.event {
                        Event::RunQueued { run } | Event::RunStarted { run } => {
                            state.monitor_if_still_in_flight(&run.id).await;
                        }
                        _ => {}
                    },
                    Err(ReceiveError::ResyncRequired(_)) => {
                        events = state.harness().events().subscribe();
                        state.monitor_in_flight_runs().await;
                    }
                    Err(ReceiveError::Closed) => return,
                }
            }
        });
        if admitted.is_none() {
            tracing::warn!("Run monitoring was not started because the server is shutting down");
        }
    }

    fn monitor_if_in_flight(&self, run: &RunRecord) {
        if matches!(
            run.status,
            RunStatus::Queued | RunStatus::Running | RunStatus::Cancelling
        ) {
            self.ensure_run_monitor(self.harness(), run.id.clone());
        }
    }

    /// An event describes the run as it was when it was published, and may
    /// reach this task after the run finished, so the stored status decides.
    async fn monitor_if_still_in_flight(&self, run_id: &str) {
        match self.harness().repository().as_async().get(run_id).await {
            Ok(run) => self.monitor_if_in_flight(&run),
            Err(error) => {
                tracing::warn!(run_id, %error, "Could not re-read a run that needs monitoring");
            }
        }
    }

    /// Scans only the runs that have not finished, however many runs exist.
    async fn monitor_in_flight_runs(&self) {
        match self.harness().repository().as_async().active().await {
            Ok(runs) => runs.iter().for_each(|run| self.monitor_if_in_flight(run)),
            Err(error) => {
                tracing::warn!(%error, "Could not scan for runs that need monitoring");
            }
        }
    }

    async fn drain_run_tasks(&self, timeout: Duration) {
        if tokio::time::timeout(timeout, self.lifecycle.tasks.wait())
            .await
            .is_err()
        {
            tracing::warn!("Run task drain timed out; recording unconfirmed submissions");
            self.lifecycle.deadline.cancel();
            // Do not abort the SQLite finalisation: the reservation must reflect
            // the unknown outcome before the server returns.
            self.lifecycle.tasks.wait().await;
        }
    }
}

/// Builds the application without opening a socket or installing signal handlers.
/// `port` must be the actual listener port (or the intended port for in-process callers).
pub fn build_app(state: AppState, port: u16) -> Router {
    let harness = state.harness();
    let security = security::SecurityConfig {
        port,
        bind_host: harness.config().server.host.parse().ok(),
        app_state: state.clone(),
        max_upload_bytes: harness.config().server.max_upload_bytes,
    };
    let (router, _) = routes::router_and_openapi();
    router
        .fallback(portal::fallback)
        .with_state(state)
        .layer(DefaultBodyLimit::disable())
        .layer(middleware::from_fn_with_state(security, security::protect))
        .layer(PropagateRequestIdLayer::new(REQUEST_ID))
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(|request: &Request<_>| {
                    tracing::info_span!(
                        "http.request",
                        method = %request.method(),
                        path = request.uri().path(),
                        request_id = ?request.headers().get(REQUEST_ID),
                    )
                })
                .on_response(DefaultOnResponse::new().level(Level::INFO)),
        )
        .layer(SetRequestIdLayer::new(REQUEST_ID, MakeRequestUuid))
        .layer(middleware::from_fn(security::response_headers))
}
