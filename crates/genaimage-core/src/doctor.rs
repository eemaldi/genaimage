//! Self-service diagnostics: one bounded, read-only report over configuration,
//! ComfyUI, workflows, the optional LLM, the GPU, disk space and ports.
//!
//! Probes only contact the configured endpoints and never mutate anything. An
//! unknown outcome (a timeout, an unparsable reply) is never `ok`, and a check
//! that depends on a failed one is `skipped`. Every non-ok check carries a
//! concrete `fix`.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::Duration,
};

use serde::Serialize;
use serde_json::Value;
use tokio::time::{timeout, Instant};
use url::Url;

use crate::{
    assistant::{inspect_shipped_templates, PromptStatus, PromptTemplateState},
    config::ResolvedConfig,
    image_backend::{parse_release, MIN_TARGETED_INTERRUPT},
    llm_context::required_tokens,
    AssistantUnavailable, ChatRequest, ContextWindow, Harness, LlmRole, LlmRoleBinding, LlmRoles,
    LoadedWorkflow,
};

pub const SERVER: &str = "server";
pub const CONFIG: &str = "config";
pub const COMFYUI_REACHABLE: &str = "comfyui.reachable";
pub const COMFYUI_VERSION: &str = "comfyui.version";
pub const COMFYUI_OBJECT_INFO: &str = "comfyui.object_info";
pub const WORKFLOWS_NODES: &str = "workflows.nodes";
pub const PACKS_REQUIREMENTS: &str = "packs.requirements";
pub const LLM_REACHABLE: &str = "llm.reachable";
pub const LLM_TEXT: &str = "llm.text";
pub const LLM_VISION: &str = "llm.vision";
pub const LLM_CONTEXT: &str = "llm.context";
pub const GPU: &str = "gpu";
pub const DISK: &str = "disk";
pub const PORTS: &str = "ports";
pub const EVENT_SINKS: &str = "event_sinks";
pub const ASSISTANT_PROMPTS: &str = "assistant_prompts";

/// Every check id, in report order. A report always contains each id once.
pub const CHECK_IDS: [&str; 16] = [
    SERVER,
    CONFIG,
    COMFYUI_REACHABLE,
    COMFYUI_VERSION,
    COMFYUI_OBJECT_INFO,
    WORKFLOWS_NODES,
    PACKS_REQUIREMENTS,
    LLM_REACHABLE,
    LLM_TEXT,
    LLM_VISION,
    LLM_CONTEXT,
    GPU,
    DISK,
    PORTS,
    EVENT_SINKS,
    ASSISTANT_PROMPTS,
];

const MAX_ITEMS: usize = 20;
const MAX_CLASSES_PER_WORKFLOW: usize = 10;
const MAX_WORKFLOWS: usize = 200;
const MAX_TEXT: usize = 240;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DoctorStatus {
    Ok,
    Warning,
    Error,
    Skipped,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct DoctorCheck {
    pub id: String,
    pub status: DoctorStatus,
    pub summary: String,
    /// Bounded detail lines, such as missing node classes per workflow.
    pub items: Vec<String>,
    /// Present for every check that is not `ok`.
    pub fix: Option<String>,
}

impl DoctorCheck {
    pub fn ok(id: &str, summary: impl Into<String>) -> Self {
        Self::new(id, DoctorStatus::Ok, summary, None)
    }

    pub fn warning(id: &str, summary: impl Into<String>, fix: impl Into<String>) -> Self {
        Self::new(id, DoctorStatus::Warning, summary, Some(fix.into()))
    }

    pub fn error(id: &str, summary: impl Into<String>, fix: impl Into<String>) -> Self {
        Self::new(id, DoctorStatus::Error, summary, Some(fix.into()))
    }

    pub fn skipped(id: &str, summary: impl Into<String>, fix: impl Into<String>) -> Self {
        Self::new(id, DoctorStatus::Skipped, summary, Some(fix.into()))
    }

    pub fn with_items(mut self, items: Vec<String>) -> Self {
        self.items = cap_items(items);
        self
    }

    fn new(
        id: &str,
        status: DoctorStatus,
        summary: impl Into<String>,
        fix: Option<String>,
    ) -> Self {
        Self {
            id: id.to_owned(),
            status,
            summary: summary.into(),
            items: Vec::new(),
            fix,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct DoctorReport {
    pub checks: Vec<DoctorCheck>,
}

impl DoctorReport {
    pub fn has_errors(&self) -> bool {
        self.checks
            .iter()
            .any(|check| check.status == DoctorStatus::Error)
    }
}

/// Deadlines and thresholds. Tests lower or raise them to provoke a status.
#[derive(Clone, Debug)]
pub struct DoctorOptions {
    pub comfyui_deadline: Duration,
    pub object_info_deadline: Duration,
    pub llm_deadline: Duration,
    pub workflow_deadline: Duration,
    pub disk_warning_bytes: u64,
    pub disk_error_bytes: u64,
    /// The assistant's first-turn request, which `llm.context` sizes. Without
    /// it the check is skipped.
    pub first_turn: Option<ChatRequest>,
    /// Why `first_turn` could not be built, reported by `llm.context`.
    pub first_turn_error: Option<String>,
}

impl Default for DoctorOptions {
    fn default() -> Self {
        Self {
            comfyui_deadline: Duration::from_secs(2),
            object_info_deadline: Duration::from_secs(5),
            llm_deadline: Duration::from_secs(3),
            workflow_deadline: Duration::from_secs(5),
            disk_warning_bytes: 5 * 1024 * 1024 * 1024,
            disk_error_bytes: 512 * 1024 * 1024,
            first_turn: None,
            first_turn_error: None,
        }
    }
}

/// Runs every check against the active harness and LLM roles. `restart_required`
/// lists settings whose saved value differs from the running one.
pub async fn run(
    harness: &Harness,
    llm_roles: &LlmRoles,
    restart_required: &[String],
    options: &DoctorOptions,
) -> DoctorReport {
    let config = harness.config();
    let secret = llm_roles.config().api_key.clone();
    let secret = secret.as_deref();
    let (comfy, llm, workflows, packs, disk) = tokio::join!(
        comfy_checks(harness, options),
        llm_checks(llm_roles, secret, options),
        discover_workflows(harness, options),
        discover_packs(harness, options),
        async { disk_check(&config.runs, options) },
    );
    let ComfyChecks {
        reachable,
        version,
        object_info,
        gpu,
        protocol_note,
        node_classes,
        object_info_value,
    } = comfy;
    let [llm_reachable, llm_text, llm_vision, llm_context] = llm;
    let prompts = prompts_check(inspect_prompts(config.data_dir()).await);
    let nodes = nodes_check(&config.workflows, workflows, node_classes.as_ref());
    let packs = packs_check(packs, object_info_value.as_ref());
    let ports = ports_check(config, llm_roles.config().base_url.as_str(), protocol_note);
    DoctorReport {
        checks: vec![
            DoctorCheck::ok(
                SERVER,
                format!(
                    "The GenAImage server answered on {}:{}.",
                    config.server.host, config.server.port
                ),
            ),
            config_check(config, restart_required),
            reachable,
            version,
            object_info,
            nodes,
            packs,
            llm_reachable,
            llm_text,
            llm_vision,
            llm_context,
            gpu,
            disk,
            ports,
            sinks_check(config, &harness.events().sink_statuses().snapshots()),
            prompts,
        ],
    }
}

fn cap_items(mut items: Vec<String>) -> Vec<String> {
    if items.len() > MAX_ITEMS {
        let more = items.len() - MAX_ITEMS;
        items.truncate(MAX_ITEMS);
        items.push(format!("...and {more} more."));
    }
    items
}

/// One line, bounded, with the LLM key removed in case a provider echoed it.
fn clean(text: &str, secret: Option<&str>) -> String {
    let mut text = text.to_owned();
    if let Some(secret) = secret.filter(|secret| !secret.is_empty()) {
        text = text.replace(secret, "<redacted>");
    }
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > MAX_TEXT {
        let mut truncated: String = line.chars().take(MAX_TEXT).collect();
        truncated.push_str("...");
        truncated
    } else {
        line
    }
}

fn config_check(config: &ResolvedConfig, restart_required: &[String]) -> DoctorCheck {
    let problems: Vec<String> = config
        .endpoint_errors()
        .iter()
        .map(ToString::to_string)
        .collect();
    let file = config.settings_file().display();
    if !problems.is_empty() {
        return DoctorCheck::error(
            CONFIG,
            "The configuration contains invalid settings.",
            format!("Correct the listed settings in {file} or on the Settings page, then restart `genaimage serve`."),
        )
        .with_items(problems);
    }
    if !restart_required.is_empty() {
        return DoctorCheck::warning(
            CONFIG,
            "Saved settings differ from the running server.",
            format!(
                "Restart `genaimage serve` to apply: {}.",
                restart_required.join(", ")
            ),
        )
        .with_items(restart_required.to_vec());
    }
    DoctorCheck::ok(
        CONFIG,
        format!("The configuration is valid (settings file {file})."),
    )
}

struct ComfyChecks {
    reachable: DoctorCheck,
    version: DoctorCheck,
    object_info: DoctorCheck,
    gpu: DoctorCheck,
    protocol_note: Option<String>,
    node_classes: Option<BTreeSet<String>>,
    /// The raw `/object_info` reply, for requirement checks.
    object_info_value: Option<Value>,
}

async fn comfy_checks(harness: &Harness, options: &DoctorOptions) -> ComfyChecks {
    let url = harness.config().comfyui.base_url.clone();
    let start_fix = "Start ComfyUI and check `comfyui.base_url` on the Settings page or in genaimage.toml; restart `genaimage serve` after changing it.";
    let backend = harness.backend();
    let stats = match timeout(options.comfyui_deadline, backend.health()).await {
        Ok(Ok(health)) => health.system,
        outcome => {
            let summary = match outcome {
                Ok(Err(error)) => {
                    format!(
                        "ComfyUI at {url} did not answer: {}",
                        clean(&error.to_string(), None)
                    )
                }
                _ => format!(
                    "ComfyUI at {url} did not answer within {} s.",
                    options.comfyui_deadline.as_secs_f64()
                ),
            };
            let dependent = |id: &str| {
                DoctorCheck::skipped(
                    id,
                    "Not run: ComfyUI is not reachable.",
                    "Fix `comfyui.reachable` first.",
                )
            };
            return ComfyChecks {
                reachable: DoctorCheck::error(COMFYUI_REACHABLE, summary, start_fix),
                version: dependent(COMFYUI_VERSION),
                object_info: dependent(COMFYUI_OBJECT_INFO),
                gpu: dependent(GPU),
                protocol_note: None,
                node_classes: None,
                object_info_value: None,
            };
        }
    };
    if !stats.get("system").is_some_and(Value::is_object) {
        let note = format!("{url} answered /system_stats but not in ComfyUI's format; another service may be using that port.");
        let dependent = |id: &str| {
            DoctorCheck::skipped(
                id,
                "Not run: the address did not answer as ComfyUI.",
                "Fix `comfyui.reachable` first.",
            )
        };
        return ComfyChecks {
            reachable: DoctorCheck::warning(
                COMFYUI_REACHABLE,
                format!("Something answered at {url}, but it is not ComfyUI."),
                "Check which program listens on that port, stop it or correct `comfyui.base_url`, and make sure ComfyUI is running there.",
            ),
            version: dependent(COMFYUI_VERSION),
            object_info: dependent(COMFYUI_OBJECT_INFO),
            gpu: dependent(GPU),
            protocol_note: Some(note),
            node_classes: None,
            object_info_value: None,
        };
    }
    let mut object_info_value = None;
    let (object_info, node_classes) =
        match timeout(options.object_info_deadline, backend.object_info()).await {
            Ok(Ok(Value::Object(classes))) if classes.is_empty() => (
                DoctorCheck::error(
                    COMFYUI_OBJECT_INFO,
                    "ComfyUI /object_info lists no node classes.",
                    "ComfyUI may still be starting or failed to load its nodes; check its console, restart it and run `genaimage doctor` again.",
                ),
                None,
            ),
            Ok(Ok(Value::Object(classes))) => {
                let listed = classes.keys().cloned().collect();
                let count = classes.len();
                object_info_value = Some(Value::Object(classes));
                (
                    DoctorCheck::ok(
                        COMFYUI_OBJECT_INFO,
                        format!("ComfyUI lists {count} node classes."),
                    ),
                    Some(listed),
                )
            }
            Ok(Ok(_)) => (
                DoctorCheck::error(
                    COMFYUI_OBJECT_INFO,
                    "ComfyUI /object_info did not return a JSON object.",
                    "Check that `comfyui.base_url` points at ComfyUI itself, not a proxy or another service, and update ComfyUI if it is very old.",
                ),
                None,
            ),
            Ok(Err(error)) => (
                DoctorCheck::error(
                    COMFYUI_OBJECT_INFO,
                    format!("Fetching ComfyUI /object_info failed: {}", clean(&error.to_string(), None)),
                    "Check the ComfyUI console for errors (a custom node may fail to load), restart ComfyUI and run `genaimage doctor` again.",
                ),
                None,
            ),
            Err(_) => (
                DoctorCheck::error(
                    COMFYUI_OBJECT_INFO,
                    format!(
                        "ComfyUI /object_info did not answer within {} s.",
                        options.object_info_deadline.as_secs_f64()
                    ),
                    "ComfyUI may be busy loading models or custom nodes; wait for it to finish, then run `genaimage doctor` again.",
                ),
                None,
            ),
        };
    ComfyChecks {
        reachable: DoctorCheck::ok(COMFYUI_REACHABLE, format!("ComfyUI answered at {url}.")),
        version: version_check(&stats),
        object_info,
        gpu: gpu_check(&stats),
        protocol_note: None,
        node_classes,
        object_info_value,
    }
}

fn version_check(stats: &Value) -> DoctorCheck {
    let fix = "Update ComfyUI to 0.3.57 or later; GenAImage relies on it to cancel a single job without interrupting others.";
    let Some(version) = stats
        .pointer("/system/comfyui_version")
        .and_then(Value::as_str)
    else {
        return DoctorCheck::warning(COMFYUI_VERSION, "ComfyUI did not report its version.", fix);
    };
    match parse_release(version) {
        Some(parsed) if parsed >= MIN_TARGETED_INTERRUPT => DoctorCheck::ok(
            COMFYUI_VERSION,
            format!("ComfyUI {}.", clean(version, None)),
        ),
        Some(_) => DoctorCheck::warning(
            COMFYUI_VERSION,
            format!("ComfyUI {} is older than 0.3.57.", clean(version, None)),
            fix,
        ),
        None => DoctorCheck::warning(
            COMFYUI_VERSION,
            format!(
                "ComfyUI reported an unrecognised version '{}'.",
                clean(version, None)
            ),
            fix,
        ),
    }
}

fn gpu_check(stats: &Value) -> DoctorCheck {
    let devices: Vec<&Value> = stats
        .get("devices")
        .and_then(Value::as_array)
        .map(|devices| devices.iter().collect())
        .unwrap_or_default();
    let name = |device: &Value| {
        clean(
            device
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("unnamed device"),
            None,
        )
    };
    let accelerators: Vec<String> = devices
        .iter()
        .filter(|device| device.get("type").and_then(Value::as_str) != Some("cpu"))
        .map(|device| name(device))
        .collect();
    if !accelerators.is_empty() {
        return DoctorCheck::ok(
            GPU,
            format!("ComfyUI sees {} GPU device(s).", accelerators.len()),
        )
        .with_items(accelerators);
    }
    let summary = if devices.is_empty() {
        "ComfyUI reported no compute devices."
    } else {
        "ComfyUI is running on the CPU only."
    };
    DoctorCheck::warning(
        GPU,
        summary,
        "Install a GPU build of PyTorch for ComfyUI (and start it without `--cpu`) so generation uses the GPU; check the ComfyUI start-up log for the device it selected.",
    )
}

struct DiscoveredGraphs {
    graphs: Result<Vec<(String, BTreeSet<String>)>, String>,
    /// One line per workflow that could not be checked, for any reason.
    unchecked: Vec<String>,
    /// Workflows beyond the cap, counted but not named.
    truncated: usize,
}

fn node_classes(workflow: &Value) -> Option<BTreeSet<String>> {
    Some(
        workflow
            .as_object()?
            .values()
            .filter_map(|node| node.get("class_type").and_then(Value::as_str))
            .map(str::to_owned)
            .collect(),
    )
}

async fn discover_workflows(harness: &Harness, options: &DoctorOptions) -> DiscoveredGraphs {
    let harness = harness.clone();
    let task = tokio::task::spawn_blocking(move || {
        let discovery = harness
            .discover_workflows()
            .map_err(|error| error.to_string())?;
        let mut unchecked: Vec<String> = discovery
            .diagnostics
            .iter()
            .map(|item| {
                format!(
                    "{}: {}",
                    item.path.display(),
                    clean(&item.error.to_string(), None)
                )
            })
            .collect();
        let mut graphs = Vec::new();
        let paths = &discovery.indexable_manifest_paths;
        for (id, path) in paths.iter().take(MAX_WORKFLOWS) {
            let classes = LoadedWorkflow::load(path)
                .map_err(|error| clean(&error.to_string(), None))
                .and_then(|loaded| {
                    node_classes(&loaded.workflow)
                        .ok_or_else(|| "the workflow is not a JSON object".to_owned())
                });
            match classes {
                Ok(classes) => graphs.push((id.clone(), classes)),
                Err(error) => unchecked.push(format!("{id}: {error}")),
            }
        }
        let truncated = paths.len().saturating_sub(MAX_WORKFLOWS);
        if truncated > 0 {
            unchecked.push(format!(
                "{truncated} workflows beyond the first {MAX_WORKFLOWS} were not checked."
            ));
        }
        Ok::<_, String>((graphs, unchecked, truncated))
    });
    match timeout(options.workflow_deadline, task).await {
        Ok(Ok(Ok((graphs, unchecked, truncated)))) => DiscoveredGraphs {
            graphs: Ok(graphs),
            unchecked,
            truncated,
        },
        Ok(Ok(Err(error))) => DiscoveredGraphs {
            graphs: Err(clean(&error, None)),
            unchecked: Vec::new(),
            truncated: 0,
        },
        _ => DiscoveredGraphs {
            graphs: Err(format!(
                "workflow discovery did not finish within {} s",
                options.workflow_deadline.as_secs_f64()
            )),
            unchecked: Vec::new(),
            truncated: 0,
        },
    }
}

fn nodes_check(
    directory: &Path,
    discovered: DiscoveredGraphs,
    available: Option<&BTreeSet<String>>,
) -> DoctorCheck {
    let Some(available) = available else {
        return DoctorCheck::skipped(
            WORKFLOWS_NODES,
            "Not run: ComfyUI node classes are unknown.",
            "Fix `comfyui.reachable` and `comfyui.object_info` first.",
        );
    };
    let directory = directory.display();
    let graphs = match discovered.graphs {
        Ok(graphs) => graphs,
        Err(error) => {
            return DoctorCheck::error(
                WORKFLOWS_NODES,
                format!("Workflows could not be discovered: {error}"),
                format!(
                "Check that `paths.workflows` ({directory}) exists and is readable by the server."
            ),
            )
        }
    };
    let unchecked = discovered.unchecked;
    let broken = unchecked.len() - usize::from(discovered.truncated > 0) + discovered.truncated;
    let missing: BTreeMap<&str, Vec<&String>> = graphs
        .iter()
        .filter_map(|(id, classes)| {
            let missing: Vec<&String> = classes.difference(available).collect();
            (!missing.is_empty()).then_some((id.as_str(), missing))
        })
        .collect();
    if !missing.is_empty() {
        let mut items: Vec<String> = missing
            .iter()
            .map(|(id, classes)| {
                let listed: Vec<&str> = classes
                    .iter()
                    .take(MAX_CLASSES_PER_WORKFLOW)
                    .map(|class| class.as_str())
                    .collect();
                let more = classes.len().saturating_sub(MAX_CLASSES_PER_WORKFLOW);
                let suffix = if more > 0 {
                    format!(" (+{more} more)")
                } else {
                    String::new()
                };
                format!("{id}: missing {}{suffix}", listed.join(", "))
            })
            .collect();
        let mut summary = format!(
            "{} of {} checked workflows need node classes that ComfyUI does not provide.",
            missing.len(),
            graphs.len()
        );
        if broken > 0 {
            summary.push_str(&format!(" {broken} more could not be checked."));
            items.extend(unchecked);
        }
        let fix = "Install the custom nodes that provide the missing classes in ComfyUI yourself (GenAImage never installs or substitutes nodes), restart ComfyUI and run `genaimage doctor` again; `genaimage workflow validate <ID>` rechecks one workflow.";
        let check = if missing.len() == graphs.len() {
            DoctorCheck::error(WORKFLOWS_NODES, summary, fix)
        } else {
            DoctorCheck::warning(WORKFLOWS_NODES, summary, fix)
        };
        return check.with_items(items);
    }
    if graphs.is_empty() {
        return DoctorCheck::warning(
            WORKFLOWS_NODES,
            format!("No usable workflows were found in {directory}."),
            format!("Add a *.genaimage.json manifest and its API-format workflow under {directory} (`paths.workflows`); see docs/workflow-manifest.md."),
        )
        .with_items(unchecked);
    }
    if broken > 0 {
        return DoctorCheck::warning(
            WORKFLOWS_NODES,
            format!(
                "{broken} of {} workflows could not be checked; the {} checked ones have every node they need.",
                graphs.len() + broken,
                graphs.len()
            ),
            "Repair or move the listed manifests (`genaimage workflow list` shows load diagnostics); with more than 200 workflows, `genaimage workflow validate <ID>` checks one.",
        )
        .with_items(unchecked);
    }
    DoctorCheck::ok(
        WORKFLOWS_NODES,
        format!(
            "All {} workflows have the node classes they need.",
            graphs.len()
        ),
    )
}

struct DiscoveredPacks {
    result: Result<crate::orchestrator::WorkflowDiscovery, String>,
}

async fn discover_packs(harness: &Harness, options: &DoctorOptions) -> DiscoveredPacks {
    let harness = harness.clone();
    let task = tokio::task::spawn_blocking(move || harness.discover_workflows());
    DiscoveredPacks {
        result: match timeout(options.workflow_deadline, task).await {
            Ok(Ok(Ok(discovery))) => Ok(discovery),
            Ok(Ok(Err(error))) => Err(clean(&error.to_string(), None)),
            Ok(Err(error)) => Err(clean(&error.to_string(), None)),
            Err(_) => Err(format!(
                "pack discovery did not finish within {} s",
                options.workflow_deadline.as_secs_f64()
            )),
        },
    }
}

/// Pack problems and requirements, from the same domain functions as the
/// validate endpoint. Pack problems are reported even when ComfyUI's node
/// classes are unknown; only the node and model part is skipped then.
fn packs_check(discovered: DiscoveredPacks, object_info: Option<&Value>) -> DoctorCheck {
    use crate::pack_requirements::{check_requirements, PackStatus, RequirementStatus::Missing};
    let discovery = match discovered.result {
        Ok(discovery) => discovery,
        Err(error) => {
            return DoctorCheck::error(
                PACKS_REQUIREMENTS,
                format!("Workflow packs could not be discovered: {error}"),
                "Check that the `paths.packs` directories are readable by the server.",
            )
        }
    };
    let mut items: Vec<String> = discovery
        .packs
        .diagnostics
        .iter()
        .map(|item| format!("{}: {}", item.path.display(), clean(&item.message, None)))
        .collect();
    let broken = items.len();
    let mut with_problems = 0;
    let mut missing_requirements = 0;
    let mut checked = 0;
    let mut unchecked = 0;
    for pack in &discovery.packs.packs {
        let requires = &pack.manifest.requires;
        let info = match (requires.is_empty(), object_info) {
            (false, Some(info)) => Ok(info),
            (false, None) => Err("ComfyUI node classes are unknown"),
            (true, _) => Err(""),
        };
        let validation = check_requirements(&pack.manifest.id, requires, info)
            .with_problems(discovery.pack_problems(pack));
        if !requires.is_empty() {
            checked += 1;
        }
        if !validation.diagnostics.is_empty() {
            with_problems += 1;
        }
        if validation
            .node_classes
            .iter()
            .any(|node| node.status == Missing)
            || validation
                .models
                .iter()
                .any(|model| model.status == Missing)
        {
            missing_requirements += 1;
        }
        if matches!(
            validation.status,
            PackStatus::Unknown | PackStatus::Unavailable
        ) {
            unchecked += 1;
        }
        if object_info.is_some() {
            items.extend(requirement_lines(&validation));
        }
        items.extend(
            validation
                .diagnostics
                .iter()
                .map(|problem| format!("{}: {}", validation.pack_id, clean(problem, None))),
        );
    }
    let fix = "Install the missing nodes and models in ComfyUI yourself (GenAImage never installs or substitutes them), restart ComfyUI and run `genaimage doctor` again; `genaimage packs validate <ID>` rechecks one pack.";
    let repair = "Repair or remove the listed packs and workflows; `genaimage packs validate <ID>` shows the same diagnostics. See docs/packs.md.";
    let problems = broken + with_problems;
    if object_info.is_none() && unchecked > 0 && problems == 0 && missing_requirements == 0 {
        return DoctorCheck::skipped(
            PACKS_REQUIREMENTS,
            "Not run: ComfyUI node classes are unknown.",
            "Fix `comfyui.reachable` and `comfyui.object_info` first.",
        );
    }
    if missing_requirements > 0 {
        let summary = format!(
            "{missing_requirements} of {checked} workflow packs need nodes or models that ComfyUI does not provide{}.",
            if problems > 0 {
                format!(", and {problems} have file or workflow problems")
            } else {
                String::new()
            }
        );
        let check = if missing_requirements == checked && problems == 0 {
            DoctorCheck::error(PACKS_REQUIREMENTS, summary, fix)
        } else {
            DoctorCheck::warning(PACKS_REQUIREMENTS, summary, fix)
        };
        return check.with_items(items);
    }
    if problems > 0 {
        let not_checked = if object_info.is_none() && unchecked > 0 {
            " Their requirements were not checked because ComfyUI node classes are unknown."
        } else {
            ""
        };
        return DoctorCheck::warning(
            PACKS_REQUIREMENTS,
            format!("{problems} workflow packs have file or workflow problems.{not_checked}"),
            repair,
        )
        .with_items(items);
    }
    if unchecked > 0 {
        return DoctorCheck::warning(
            PACKS_REQUIREMENTS,
            format!("{unchecked} workflow packs have requirements that could not be checked."),
            "Declare a model folder GenAImage can check (such as `checkpoints` or `loras`); see docs/packs.md.",
        )
        .with_items(items);
    }
    if checked == 0 {
        return DoctorCheck::ok(
            PACKS_REQUIREMENTS,
            format!(
                "{} workflow packs declare no requirements to check.",
                discovery.packs.packs.len()
            ),
        );
    }
    DoctorCheck::ok(
        PACKS_REQUIREMENTS,
        format!("All {checked} workflow packs have the nodes and models they require."),
    )
}

fn requirement_lines(validation: &crate::pack_requirements::PackValidation) -> Vec<String> {
    use crate::pack_requirements::RequirementStatus::{Available, Missing, Unknown};
    let mut lines = Vec::new();
    for node in &validation.node_classes {
        match node.status {
            Missing => lines.push(format!(
                "{}: missing node class {}",
                validation.pack_id, node.class
            )),
            Unknown => lines.push(format!(
                "{}: node class {} is unknown",
                validation.pack_id, node.class
            )),
            Available => {}
        }
    }
    for model in &validation.models {
        let label = match model.status {
            Missing => "missing",
            Unknown => "could not check",
            Available => continue,
        };
        lines.push(format!(
            "{}: {label} {}/{}",
            validation.pack_id, model.folder, model.name
        ));
    }
    lines
}

async fn llm_checks(
    roles: &LlmRoles,
    secret: Option<&str>,
    options: &DoctorOptions,
) -> [DoctorCheck; 4] {
    let config = roles.config();
    if config.base_url.is_empty() {
        let optional = "The assistant is optional. To enable it, set `llm.base_url` (and `llm.text_model`) on the Settings page or in genaimage.toml, then restart `genaimage serve`.";
        return [
            DoctorCheck::skipped(LLM_REACHABLE, "The LLM is not configured.", optional),
            DoctorCheck::skipped(LLM_TEXT, "No LLM endpoint is configured.", optional),
            DoctorCheck::skipped(
                LLM_VISION,
                "No LLM endpoint is configured.",
                "Optional: after setting `llm.base_url`, set `llm.vision_model` to enable vision review.",
            ),
            DoctorCheck::skipped(LLM_CONTEXT, "No LLM endpoint is configured.", optional),
        ];
    }
    let started = Instant::now();
    let models = match timeout(options.llm_deadline, roles.refresh(true)).await {
        Ok(Ok(models)) => models,
        outcome => {
            let summary = match outcome {
                Ok(Err(error)) => format!(
                    "The LLM at {} did not return a model list: {}",
                    config.base_url,
                    clean(&error.to_string(), secret)
                ),
                _ => format!(
                    "The LLM at {} did not answer within {} s.",
                    config.base_url,
                    options.llm_deadline.as_secs_f64()
                ),
            };
            let dependent = |id: &str| {
                DoctorCheck::skipped(
                    id,
                    "Not run: the LLM is not reachable.",
                    "Fix `llm.reachable` first.",
                )
            };
            return [
                DoctorCheck::error(
                    LLM_REACHABLE,
                    summary,
                    "Start your OpenAI-compatible server and check `llm.base_url` (it must answer GET /models with {\"data\": [...]}) and, if it requires one, the write-only `llm.api_key`; use Test LLM connection on the Settings page.",
                ),
                dependent(LLM_TEXT),
                dependent(LLM_VISION),
                dependent(LLM_CONTEXT),
            ];
        }
    };
    let listed: Vec<&str> = models.iter().map(|model| model.id.as_str()).collect();
    let reachable = DoctorCheck::ok(
        LLM_REACHABLE,
        format!("The LLM answered and lists {} models.", models.len()),
    );
    let (text, vision) = tokio::join!(roles.text(), roles.vision());
    let evidence = |role: LlmRole| async move {
        let model = roles.model(role);
        if model.is_empty() {
            return (None, None);
        }
        let remaining = options.llm_deadline.saturating_sub(started.elapsed());
        timeout(remaining, roles.capability_evidence(model))
            .await
            .unwrap_or((None, None))
    };
    let (text_evidence, vision_evidence) =
        tokio::join!(evidence(LlmRole::Text), evidence(LlmRole::Vision));
    let context = context_check(
        text.as_ref().ok(),
        options.first_turn.as_ref(),
        options.first_turn_error.as_deref(),
        options.llm_deadline.saturating_sub(started.elapsed()),
        secret,
    )
    .await;
    [
        reachable,
        role_check(
            LLM_TEXT,
            "llm.text_model",
            &config.text_model,
            text,
            text_evidence,
            &listed,
        ),
        role_check(
            LLM_VISION,
            "llm.vision_model",
            &config.vision_model,
            vision,
            vision_evidence,
            &listed,
        ),
        context,
    ]
}

/// Compares the context window the provider will use with the size of the
/// assistant's first turn, by the same estimate the provider refuses requests with.
async fn context_check(
    text: Option<&LlmRoleBinding>,
    first_turn: Option<&ChatRequest>,
    first_turn_error: Option<&str>,
    deadline: Duration,
    secret: Option<&str>,
) -> DoctorCheck {
    if let (Some(_), None, Some(cause)) = (text, first_turn, first_turn_error) {
        return DoctorCheck::error(
            LLM_CONTEXT,
            format!(
                "The assistant's first turn could not be sized: {}",
                clean(cause, secret)
            ),
            "Fix the assistant prompt files first (see the `assistant_prompts` check), then run `genaimage doctor` again.",
        );
    }
    let (Some(binding), Some(first_turn)) = (text, first_turn) else {
        return DoctorCheck::skipped(
            LLM_CONTEXT,
            "Not run: there is no usable text model or assistant request to size.",
            "Fix `llm.text` first.",
        );
    };
    let model = clean(binding.model(), None);
    let required = required_tokens(first_turn);
    let window = match timeout(deadline, binding.provider().context_window(binding.model())).await {
        Ok(Ok(window)) => window,
        Ok(Err(error)) => {
            return DoctorCheck::error(
                LLM_CONTEXT,
                format!("The context window for '{model}' is not usable: {}", clean(&error.to_string(), secret)),
                "Set `llm.context_window` to a value the model supports, or clear it so an Ollama endpoint sizes the window itself, then restart `genaimage serve`.",
            )
        }
        Err(_) => {
            let summary = if deadline.is_zero() {
                format!("There was no time left in the LLM check budget to read the context window of '{model}'.")
            } else {
                format!("The context window for '{model}' could not be read within {} s.", deadline.as_secs_f64())
            };
            return DoctorCheck::error(
                LLM_CONTEXT,
                summary,
                "Check that the LLM server is responsive and run `genaimage doctor` again.",
            )
        }
    };
    let need = format!(
        "The assistant's first turn (system prompt and {} tool schemas) needs about {required} tokens, including {} reserved for the answer.",
        first_turn.tools.len(),
        crate::llm_context::OUTPUT_RESERVE_TOKENS,
    );
    match window {
        ContextWindow::Unknown => DoctorCheck::warning(
            LLM_CONTEXT,
            format!("The context window of '{model}' is unknown. {need} A server whose window is smaller truncates the prompt silently."),
            "Set `llm.context_window` to the context length your server loads the model with (for example `--ctx-size` in llama.cpp) and restart `genaimage serve`; GenAImage then refuses a request that cannot fit instead of letting the server truncate it. On Ollama, point `llm.base_url` at its `/v1` URL and the window is sized automatically.",
        ),
        ContextWindow::Fixed(tokens) | ContextWindow::Sized { max: tokens, .. } if required > tokens => {
            let configured = matches!(window, ContextWindow::Fixed(_));
            DoctorCheck::error(
                LLM_CONTEXT,
                format!("The context window of '{model}' is {tokens} tokens, which cannot hold the first turn. {need}"),
                if configured {
                    "Raise `llm.context_window` and the server's own context length together (the model must support it), or choose a larger-context `llm.text_model`, then restart `genaimage serve`."
                } else {
                    "Set `llm.context_window` above the automatic limit if the model supports it and you have the memory, or choose a larger-context `llm.text_model`, then restart `genaimage serve`."
                },
            )
        }
        ContextWindow::Fixed(tokens) => DoctorCheck::ok(
            LLM_CONTEXT,
            format!("The context window of '{model}' is {tokens} tokens (llm.context_window) and holds the first turn. {need}"),
        ),
        ContextWindow::Sized {
            max,
            model_max: None,
        } => DoctorCheck::warning(
            LLM_CONTEXT,
            format!("Ollama did not report a maximum context length for '{model}': the model maximum is unknown, so GenAImage caps the window it sizes at {max} tokens. It fits the first turn at that cap. {need}"),
            "Check that Ollama knows the model (`ollama show <model>`), or set `llm.context_window` to a value you know the model supports, then restart `genaimage serve`.",
        ),
        ContextWindow::Sized {
            max,
            model_max: Some(limit),
        } => DoctorCheck::ok(
            LLM_CONTEXT,
            format!("The context window of '{model}' is sized to each request (Ollama `num_ctx`), up to {max} tokens (the model supports {limit}), and holds the first turn. {need}"),
        ),
    }
}

/// Reports exactly what the runtime role binding decides; the roles never fall back to each other.
fn role_check(
    id: &str,
    key: &str,
    model: &str,
    binding: Result<LlmRoleBinding, AssistantUnavailable>,
    (tools, vision): (Option<bool>, Option<bool>),
    listed: &[&str],
) -> DoctorCheck {
    let is_vision = id == LLM_VISION;
    let model = clean(model, None);
    let available = || {
        let shown: Vec<&str> = listed.iter().take(5).copied().collect();
        format!("available models: {}", shown.join(", "))
    };
    let table = format!("[llm.capabilities.\"{model}\"]");
    match binding {
        Err(AssistantUnavailable::NotConfigured { .. }) if is_vision => DoctorCheck::skipped(
            id,
            "No vision model is configured.",
            format!(
                "Optional: set `{key}` to a vision-capable model ({}) to enable vision review.",
                available()
            ),
        ),
        Err(AssistantUnavailable::NotConfigured { .. }) => DoctorCheck::warning(
            id,
            "No text model is configured, so the assistant cannot run.",
            format!("Set `{key}` on the Settings page or in genaimage.toml ({}) and restart `genaimage serve`.", available()),
        ),
        Err(AssistantUnavailable::ModelNotFound { .. }) => DoctorCheck::error(
            id,
            format!("The configured model '{model}' is not served by the LLM."),
            format!(
                "Load that model in the LLM server or set `{key}` to one it lists ({}).",
                available()
            ),
        ),
        Err(AssistantUnavailable::CapabilityUnsupported { .. }) => DoctorCheck::error(
            id,
            format!("Model '{model}' does not report image input support."),
            format!("Set `{key}` to a vision-capable model, or, if '{model}' does accept images, declare it with `vision = true` under {table} in genaimage.toml."),
        ),
        Err(AssistantUnavailable::Unreachable { reason }) => DoctorCheck::error(
            id,
            format!("The model list became unavailable: {}", clean(&reason, None)),
            "Check that the LLM server is still running and run `genaimage doctor` again.",
        ),
        Ok(_) if is_vision && vision == Some(false) => DoctorCheck::error(
            id,
            format!("Model '{model}' reports no image input support."),
            format!("Set `{key}` to a vision-capable model, or, if '{model}' does accept images, declare it with `vision = true` under {table} in genaimage.toml."),
        ),
        Ok(_) if is_vision && vision.is_none() => DoctorCheck::warning(
            id,
            format!("Whether model '{model}' supports image input is unknown: the server does not report it."),
            format!("Vision review will try the model and may fail. To confirm it, declare `vision = true` (or `false`) under {table} in genaimage.toml."),
        ),
        Ok(binding) if !is_vision && (binding.supports_tools() == Some(false) || tools == Some(false)) => DoctorCheck::warning(
            id,
            format!("Model '{model}' does not report tool-calling support."),
            format!("Assistant tools will be refused. Set `{key}` to a tool-capable model, or declare `tools = true` under {table} in genaimage.toml if it does support tools."),
        ),
        Ok(_) => DoctorCheck::ok(
            id,
            format!(
                "Model '{model}' is available (tools: {}, vision: {}).",
                evidence_word(tools),
                evidence_word(vision)
            ),
        ),
    }
}

fn evidence_word(evidence: Option<bool>) -> &'static str {
    match evidence {
        Some(true) => "yes",
        Some(false) => "no",
        None => "unknown",
    }
}

async fn inspect_prompts(data_dir: &Path) -> Result<Vec<PromptTemplateState>, String> {
    let data_dir = data_dir.to_path_buf();
    tokio::task::spawn_blocking(move || inspect_shipped_templates(&data_dir))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

/// Reports each editable assistant prompt template through the loader's own
/// inspection. A user-edited template is a warning with both hashes, because
/// the loader never touches it and new instructions may exist.
fn prompts_check(inspected: Result<Vec<PromptTemplateState>, String>) -> DoctorCheck {
    const FIX: &str = "To adopt the new default instructions, copy your edits aside, delete the file and let GenAImage rewrite it, then re-apply your edits (see troubleshooting: assistant prompt templates).";
    let states = match inspected {
        Ok(states) => states,
        Err(error) => {
            return DoctorCheck::error(
                ASSISTANT_PROMPTS,
                format!("The assistant prompt templates cannot be inspected: {}.", clean(&error, None)),
                "Make `assistant/prompts` in the data directory a regular directory of regular files inside the data directory.",
            )
        }
    };
    let blocked: Vec<String> = states
        .iter()
        .filter(|state| state.status == PromptStatus::UpgradePending)
        .filter_map(|state| state.previous_blocker.as_ref())
        .map(|path| {
            format!(
                "{}: not a regular file, so the pending upgrade of its template will fail",
                path.display()
            )
        })
        .collect();
    if !blocked.is_empty() {
        return DoctorCheck::warning(
            ASSISTANT_PROMPTS,
            format!(
                "{} assistant prompt template upgrade(s) will fail because the .previous path is not a regular file.",
                blocked.len()
            ),
            "Move or remove each listed path; the template keeps its old default until then.",
        )
        .with_items(blocked);
    }
    let edited: Vec<String> = states
        .iter()
        .filter(|state| state.status == PromptStatus::Edited)
        .map(|state| {
            format!(
                "{}: stored sha256 {} differs from current default sha256 {}",
                state.path.display(),
                state.stored_sha256.as_deref().unwrap_or("unknown"),
                state.current_sha256
            )
        })
        .collect();
    if !edited.is_empty() {
        return DoctorCheck::warning(
            ASSISTANT_PROMPTS,
            format!(
                "{} of {} assistant prompt templates are user-edited and differ from the current default, so newer default instructions do not apply to them.",
                edited.len(),
                states.len()
            ),
            FIX,
        )
        .with_items(edited);
    }
    let unshipped: Vec<String> = states
        .iter()
        .filter_map(|state| state.previous_unshipped.as_ref())
        .map(|path| {
            format!(
                "{}: holds text that is not a shipped default",
                path.display()
            )
        })
        .collect();
    if !unshipped.is_empty() {
        return DoctorCheck::warning(
            ASSISTANT_PROMPTS,
            format!(
                "{} .previous copy(ies) hold text that is not a shipped default, for example an edit preserved while a template was upgraded.",
                unshipped.len()
            ),
            "Re-apply anything you want to keep to the current template, then move the .previous file away.",
        )
        .with_items(unshipped);
    }
    let pending = states
        .iter()
        .filter(|state| state.status == PromptStatus::UpgradePending)
        .count();
    let note = if pending == 0 {
        String::new()
    } else {
        format!(" {pending} older default(s) are replaced on next use, keeping a .previous copy.")
    };
    DoctorCheck::ok(
        ASSISTANT_PROMPTS,
        format!(
            "Every assistant prompt template is the current default or has none stored yet.{note}"
        ),
    )
}

fn sinks_check(
    config: &ResolvedConfig,
    snapshots: &[crate::sinks::SinkStatusSnapshot],
) -> DoctorCheck {
    use crate::sinks::SinkState;

    if config.sinks.is_empty() && snapshots.is_empty() {
        return DoctorCheck::ok(EVENT_SINKS, "No event sinks are configured.");
    }
    let missing: Vec<String> = config
        .sinks
        .iter()
        .filter(|sink| !snapshots.iter().any(|status| status.name == sink.name))
        .map(|sink| format!("{}: configured but not running", sink.name))
        .collect();
    let items: Vec<String> = missing
        .iter()
        .cloned()
        .chain(snapshots.iter().map(|status| {
            let error = status
                .last_error
                .as_deref()
                .map(|error| {
                    let at = status
                        .last_error_at
                        .map(|at| format!(" at {}", at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)))
                        .unwrap_or_default();
                    format!("; last error{at}: {error}")
                })
                .unwrap_or_default();
            let retrying = if status.retrying {
                "; retrying the current event"
            } else {
                ""
            };
            format!(
                "{} ({}): {}, delivered {}, failed {}, retries {}, dropped {}, dead-lettered {}, resyncs {}{retrying}{error}",
                status.name,
                status.kind,
                status.state.as_str(),
                status.delivered,
                status.failed,
                status.retries,
                status.dropped,
                status.dead_lettered,
                status.resyncs,
            )
        }))
        .collect();
    let failing = snapshots
        .iter()
        .filter(|status| status.state == SinkState::Failing)
        .count();
    let degraded = snapshots
        .iter()
        .filter(|status| status.state == SinkState::Degraded)
        .count();
    if failing > 0 || !missing.is_empty() {
        return DoctorCheck::error(
            EVENT_SINKS,
            format!(
                "{} event sink(s) are failing or not running.",
                failing + missing.len()
            ),
            "Check the sink endpoint or file path named below, then restart the server; dead-lettered events stay in <data dir>/sinks.",
        )
        .with_items(items);
    }
    if degraded > 0 {
        return DoctorCheck::warning(
            EVENT_SINKS,
            format!(
                "{degraded} event sink(s) are retrying, or dropped, dead-lettered, failed or resynchronised events since the server started."
            ),
            "Inspect the dead-letter logs in <data dir>/sinks and the receiver; restart the server to reset the counters.",
        )
        .with_items(items);
    }
    DoctorCheck::ok(
        EVENT_SINKS,
        format!("{} event sink(s) are delivering.", snapshots.len()),
    )
    .with_items(items)
}

fn disk_check(runs: &Path, options: &DoctorOptions) -> DoctorCheck {
    let fix = format!(
        "Free space on the volume that holds {0}, or move `paths.runs` (and `paths.state_database`) to a larger disk and restart `genaimage serve`.",
        runs.display()
    );
    let existing: Option<PathBuf> = runs
        .ancestors()
        .find(|path| path.exists())
        .map(Path::to_path_buf);
    let free = existing
        .as_deref()
        .map(fs2::available_space)
        .and_then(Result::ok);
    let Some(free) = free else {
        return DoctorCheck::warning(
            DISK,
            format!("Free space for {} could not be determined.", runs.display()),
            format!(
                "Check that the directory for `paths.runs` ({}) exists and its volume is mounted.",
                runs.display()
            ),
        );
    };
    let gib = free as f64 / (1024.0 * 1024.0 * 1024.0);
    let summary = format!("{gib:.1} GiB free for {}.", runs.display());
    if free < options.disk_error_bytes {
        DoctorCheck::error(DISK, summary, fix)
    } else if free < options.disk_warning_bytes {
        DoctorCheck::warning(DISK, summary, fix)
    } else {
        DoctorCheck::ok(DISK, summary)
    }
}

fn endpoint_key(url: &str) -> Option<(String, u16)> {
    let url = Url::parse(url).ok()?;
    let host = url
        .host_str()?
        .trim_matches(['[', ']'])
        .to_ascii_lowercase();
    let host = match host.as_str() {
        "localhost" | "127.0.0.1" | "::1" | "0.0.0.0" | "::" => "loopback".to_owned(),
        _ => host,
    };
    Some((host, url.port_or_known_default()?))
}

fn ports_check(
    config: &ResolvedConfig,
    llm_url: &str,
    protocol_note: Option<String>,
) -> DoctorCheck {
    let services = [
        (
            "the GenAImage server (`server.host`/`server.port`)",
            endpoint_key(&format!(
                "http://{}:{}",
                config.server.host, config.server.port
            )),
        ),
        (
            "ComfyUI (`comfyui.base_url`)",
            endpoint_key(&config.comfyui.base_url),
        ),
        ("the LLM (`llm.base_url`)", endpoint_key(llm_url)),
    ];
    let mut conflicts = Vec::new();
    for (index, (left_name, left)) in services.iter().enumerate() {
        for (right_name, right) in &services[index + 1..] {
            if left.is_some() && left == right {
                conflicts.push(format!(
                    "{left_name} and {right_name} use the same host and port."
                ));
            }
        }
    }
    if !conflicts.is_empty() {
        return DoctorCheck::error(
            PORTS,
            "Two services are configured for the same address.",
            "Give each service its own port: change `server.port`, `comfyui.base_url` or `llm.base_url` on the Settings page or in genaimage.toml, then restart `genaimage serve`.",
        )
        .with_items(conflicts);
    }
    if let Some(note) = protocol_note {
        return DoctorCheck::warning(
            PORTS,
            "The ComfyUI address answers, but not as ComfyUI.",
            "Check which program listens on that port, stop it or correct `comfyui.base_url`, and make sure ComfyUI is running on the configured port.",
        )
        .with_items(vec![note]);
    }
    DoctorCheck::ok(
        PORTS,
        "No port conflicts among the server, ComfyUI and the LLM.",
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::extensions::{ChatStream, LlmModel};
    use crate::{async_trait, LlmProvider};
    use serde_json::json;

    struct HangingWindow;

    #[async_trait]
    impl LlmProvider for HangingWindow {
        async fn chat_stream(&self, _request: ChatRequest) -> crate::Result<ChatStream> {
            unreachable!("the doctor never chats")
        }

        async fn list_models(&self) -> crate::Result<Vec<LlmModel>> {
            Ok(vec![LlmModel {
                id: "m".into(),
                supports_tools: Some(true),
                supports_vision: Some(false),
            }])
        }

        async fn context_window(&self, _model: &str) -> crate::Result<ContextWindow> {
            std::future::pending().await
        }
    }

    #[tokio::test]
    async fn an_exhausted_budget_is_not_reported_as_a_zero_second_wait() {
        let config = crate::config::LlmConfig {
            base_url: "http://127.0.0.1:1/v1".into(),
            text_model: "m".into(),
            ..Default::default()
        };
        let roles = LlmRoles::new(&config, Some(Arc::new(HangingWindow)));
        let binding = roles.text().await.unwrap();
        let request = ChatRequest {
            model: "m".into(),
            messages: Vec::new(),
            tools: Vec::new(),
        };
        let exhausted =
            context_check(Some(&binding), Some(&request), None, Duration::ZERO, None).await;
        assert_eq!(exhausted.status, DoctorStatus::Error);
        assert!(exhausted
            .summary
            .contains("no time left in the LLM check budget"));
        assert!(!exhausted.summary.contains(" 0 s"));
        let slow = context_check(
            Some(&binding),
            Some(&request),
            None,
            Duration::from_millis(20),
            None,
        )
        .await;
        assert!(slow.summary.contains("within 0.02 s"), "{}", slow.summary);
    }

    #[test]
    fn versions_below_targeted_interrupt_warn_with_an_upgrade_fix() {
        for stats in [
            json!({"system": {"comfyui_version": "0.3.10"}}),
            json!({"system": {"comfyui_version": "nightly"}}),
            json!({"system": {}}),
        ] {
            let check = version_check(&stats);
            assert_eq!(check.status, DoctorStatus::Warning, "{stats}");
            assert!(check.fix.unwrap().contains("0.3.57"));
        }
        let ok = version_check(&json!({"system": {"comfyui_version": "v0.4.0"}}));
        assert_eq!(ok.status, DoctorStatus::Ok);
        assert!(ok.fix.is_none());
    }

    #[test]
    fn cpu_only_and_missing_devices_warn() {
        let cpu = gpu_check(&json!({"devices": [{"name": "cpu", "type": "cpu"}]}));
        assert_eq!(cpu.status, DoctorStatus::Warning);
        assert!(cpu.summary.contains("CPU only") && cpu.fix.unwrap().contains("PyTorch"));
        assert_eq!(
            gpu_check(&json!({"devices": []})).status,
            DoctorStatus::Warning
        );
        let gpu = gpu_check(&json!({"devices": [{"name": "cuda:0 Test", "type": "cuda"}]}));
        assert_eq!(
            (gpu.status, gpu.items),
            (DoctorStatus::Ok, vec!["cuda:0 Test".to_owned()])
        );
    }

    #[test]
    fn disk_thresholds_set_the_status_and_name_the_path() {
        let directory = tempfile::tempdir().unwrap();
        let runs = directory.path().join("runs");
        let options = |warning, error| DoctorOptions {
            disk_warning_bytes: warning,
            disk_error_bytes: error,
            ..DoctorOptions::default()
        };
        assert_eq!(disk_check(&runs, &options(0, 0)).status, DoctorStatus::Ok);
        let warning = disk_check(&runs, &options(u64::MAX, 0));
        assert_eq!(warning.status, DoctorStatus::Warning);
        let error = disk_check(&runs, &options(u64::MAX, u64::MAX));
        assert_eq!(error.status, DoctorStatus::Error);
        assert!(error.fix.unwrap().contains(&runs.display().to_string()));
    }

    #[test]
    fn endpoints_compare_by_normalised_host_and_port() {
        assert_eq!(
            endpoint_key("http://localhost:8188"),
            endpoint_key("http://127.0.0.1:8188/")
        );
        assert_ne!(
            endpoint_key("http://127.0.0.1:8188"),
            endpoint_key("http://127.0.0.1:8189")
        );
        assert_eq!(
            endpoint_key("http://[::1]:80"),
            endpoint_key("http://localhost")
        );
    }

    #[test]
    fn provider_text_is_bounded_and_loses_the_key() {
        let echoed = format!("bad key sk-secret-123\n{}", "x".repeat(1000));
        let cleaned = clean(&echoed, Some("sk-secret-123"));
        assert!(!cleaned.contains("sk-secret-123") && cleaned.contains("<redacted>"));
        assert!(cleaned.chars().count() <= MAX_TEXT + 3 && !cleaned.contains('\n'));
    }

    #[test]
    fn long_item_lists_are_capped_with_a_count() {
        let items = (0..50).map(|n| n.to_string()).collect();
        let check = DoctorCheck::ok("x", "y").with_items(items);
        assert_eq!(check.items.len(), MAX_ITEMS + 1);
        assert_eq!(check.items.last().unwrap(), "...and 30 more.");
    }

    fn config_with(toml: &str) -> (tempfile::TempDir, ResolvedConfig) {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("genaimage.toml");
        std::fs::write(&file, toml).unwrap();
        let root = directory.path().display().to_string();
        let config = crate::HarnessConfig::load_with(
            directory.path(),
            Some(&file),
            directory.path(),
            |key| matches!(key, "HOME" | "XDG_CONFIG_HOME" | "XDG_DATA_HOME").then(|| root.clone()),
        )
        .unwrap();
        (directory, config)
    }

    fn sha2_hex(bytes: &[u8]) -> String {
        use sha2::Digest;
        hex::encode(sha2::Sha256::digest(bytes))
    }

    #[test]
    fn edited_prompt_templates_warn_with_the_path_and_both_hashes() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("assistant/prompts");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("system.md"), "my own prompt\n").unwrap();
        let inspected = crate::assistant::inspect_shipped_templates(root.path()).unwrap();
        let check = prompts_check(Ok(inspected));
        assert_eq!(check.id, ASSISTANT_PROMPTS);
        assert_eq!(check.status, DoctorStatus::Warning);
        assert!(check.fix.is_some());
        let stored = sha2_hex(b"my own prompt\n");
        let current = sha2_hex(crate::assistant::DEFAULT_SYSTEM_PROMPT.as_bytes());
        let path = root
            .path()
            .canonicalize()
            .unwrap()
            .join("assistant/prompts/system.md");
        assert_eq!(
            check.items,
            [format!(
                "{}: stored sha256 {stored} differs from current default sha256 {current}",
                path.display()
            )]
        );
    }

    #[test]
    fn current_missing_and_pending_prompt_templates_are_ok() {
        let root = tempfile::tempdir().unwrap();
        let check = prompts_check(
            crate::assistant::inspect_shipped_templates(root.path()).map_err(|e| e.to_string()),
        );
        assert_eq!(check.status, DoctorStatus::Ok);
        assert!(check.fix.is_none() && check.items.is_empty());
    }

    fn prompt_state(status: PromptStatus) -> PromptTemplateState {
        PromptTemplateState {
            name: "system".into(),
            path: "/data/assistant/prompts/system.md".into(),
            status,
            stored_sha256: Some("old".into()),
            current_sha256: "new".into(),
            previous_blocker: None,
            previous_unshipped: None,
        }
    }

    #[test]
    fn a_pending_prompt_upgrade_is_ok_with_a_note() {
        let check = prompts_check(Ok(vec![prompt_state(PromptStatus::UpgradePending)]));
        assert_eq!(check.status, DoctorStatus::Ok);
        assert!(
            check
                .summary
                .contains("1 older default(s) are replaced on next use, keeping a .previous copy."),
            "{}",
            check.summary
        );
    }

    #[test]
    fn a_current_prompt_template_is_ok_without_a_note() {
        let check = prompts_check(Ok(vec![prompt_state(PromptStatus::Current)]));
        assert_eq!(check.status, DoctorStatus::Ok);
        assert_eq!(
            check.summary,
            "Every assistant prompt template is the current default or has none stored yet."
        );
    }

    #[test]
    fn a_blocked_prompt_upgrade_warns_with_the_path() {
        let mut state = prompt_state(PromptStatus::UpgradePending);
        state.previous_blocker = Some("/data/assistant/prompts/system.md.previous".into());
        let check = prompts_check(Ok(vec![state]));
        assert_eq!(check.status, DoctorStatus::Warning);
        assert!(check.items[0].contains("system.md.previous"));
        assert!(check.items[0].contains("upgrade of its template will fail"));
    }

    #[test]
    fn an_unshipped_previous_copy_warns_with_the_path() {
        let mut state = prompt_state(PromptStatus::Current);
        state.previous_unshipped = Some("/data/assistant/prompts/system.md.previous".into());
        let check = prompts_check(Ok(vec![state]));
        assert_eq!(check.status, DoctorStatus::Warning);
        assert!(check.items[0].contains("system.md.previous"));
    }

    #[test]
    fn an_uninspectable_prompt_directory_is_an_error() {
        let check = prompts_check(Err("not a regular directory".into()));
        assert_eq!(check.status, DoctorStatus::Error);
        assert!(check.summary.contains("not a regular directory"));
    }

    #[test]
    fn event_sink_statuses_map_to_check_statuses() {
        use crate::sinks::{SinkStatus, FAILING_THRESHOLD};

        let (_dir, none) = config_with("");
        assert_eq!(sinks_check(&none, &[]).status, DoctorStatus::Ok);
        let (_dir, config) =
            config_with("[[sinks]]\nname = 'audit'\nkind = 'jsonl'\npath = 'a.jsonl'\n");
        let missing = sinks_check(&config, &[]);
        assert_eq!(missing.status, DoctorStatus::Error);
        assert!(missing.items[0].contains("audit: configured but not running"));

        let status = SinkStatus::new("audit", "jsonl");
        let check = |status: &SinkStatus| sinks_check(&config, &[status.snapshot()]);
        assert_eq!(check(&status).status, DoctorStatus::Ok);
        status.record_dropped(2);
        let warning = check(&status);
        assert_eq!(warning.status, DoctorStatus::Warning);
        assert!(warning.items[0].contains("dropped 2"));
        for _ in 0..FAILING_THRESHOLD {
            status.record_failure("disk full");
        }
        let error = check(&status);
        assert_eq!(error.status, DoctorStatus::Error);
        assert!(error.items[0].contains("last error at "));
        assert!(error.items[0].contains(": disk full"));
        assert!(error.fix.is_some());

        let retrying = SinkStatus::new("audit", "jsonl");
        retrying.record_retry("HTTP 503");
        let warning = check(&retrying);
        assert_eq!(warning.status, DoctorStatus::Warning);
        assert!(warning.items[0].contains("degraded"));
        assert!(
            warning.items[0].contains("retries 1,")
                && warning.items[0].contains("; retrying the current event")
        );
    }

    #[test]
    fn services_sharing_an_address_are_a_port_error_naming_the_settings() {
        let (_dir, config) =
            config_with("[server]\nport = 8188\n[comfyui]\nbase_url = \"http://localhost:8188\"\n");
        let check = ports_check(&config, "", None);
        assert_eq!(check.status, DoctorStatus::Error);
        assert!(check.items[0].contains("server") && check.items[0].contains("ComfyUI"));
        assert!(check.fix.unwrap().contains("server.port"));

        let (_dir, config) =
            config_with("[server]\nport = 3000\n[comfyui]\nbase_url = \"http://127.0.0.1:8188\"\n");
        let clash = ports_check(&config, "http://127.0.0.1:8188/v1", None);
        assert_eq!(clash.status, DoctorStatus::Error);
        assert!(clash.items[0].contains("ComfyUI") && clash.items[0].contains("LLM"));
        assert_eq!(
            ports_check(&config, "http://127.0.0.1:1234/v1", None).status,
            DoctorStatus::Ok
        );
    }

    #[test]
    fn a_comfyui_port_that_speaks_another_protocol_is_a_warning() {
        let (_dir, config) = config_with("");
        let check = ports_check(&config, "", Some("answered in another format".into()));
        assert_eq!(check.status, DoctorStatus::Warning);
        assert!(check.fix.unwrap().contains("comfyui.base_url"));
    }

    #[test]
    fn invalid_endpoint_settings_are_a_config_error() {
        let (_dir, mut config) = config_with("");
        config.llm.base_url = "http://example.com/v1".into();
        let check = config_check(&config, &[]);
        assert_eq!(check.status, DoctorStatus::Error);
        assert!(check.items[0].contains("llm.base_url"));
        assert!(check.fix.unwrap().contains("Settings page"));
    }
}
