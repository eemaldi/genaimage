//! Shared wire types for the local API.

#[cfg(feature = "client")]
pub mod client;

mod assistant;
pub use assistant::*;

mod batches;
pub use batches::*;

mod characters;
pub use characters::*;

mod doctor;
pub use doctor::*;

mod events;
pub use events::*;

mod models;
pub use models::*;

pub mod build_info;
mod settings;
pub use settings::*;

mod setup;
pub use setup::*;

mod templates;
pub use templates::*;

mod workflow_import;
pub use workflow_import::*;

use serde::{Deserialize, Deserializer, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct HealthResponse {
    #[serde(rename = "self")]
    pub server: HealthStatus,
    pub image_backend: HealthStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_backend_reason: Option<ImageBackendHealthReason>,
    pub llm: HealthStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub llm_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub llm_text: Option<LlmRoleHealth>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub llm_vision: Option<LlmRoleHealth>,
    /// Recovery guidance for services; absent on older servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hints: Option<HealthHints>,
    /// The running build; absent on older servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<BuildInfo>,
}

/// Build identity; each field is the literal `unknown` when it was not available at build time.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
pub struct BuildInfo {
    pub version: String,
    /// Full git commit hash, or `unknown`.
    pub commit: String,
    /// UTC `SOURCE_DATE_EPOCH`, else the git commit time when the commit came from git, or `unknown`; never a wall-clock build time.
    pub commit_date: String,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct HealthHints {
    #[serde(rename = "self")]
    pub server: String,
    pub image_backend: String,
    pub llm: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum HealthStatus {
    Ok,
    Unavailable,
    NotConfigured,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
pub struct LlmRoleHealth {
    pub status: HealthStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
pub struct LlmModel {
    pub id: String,
    pub supports_tools: bool,
    pub supports_vision: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImageBackendHealthReason {
    ProbeFailed,
    Timeout,
}

/// RFC 9457 problem details with a GenAImage recovery hint.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct ProblemDetails {
    #[serde(rename = "type")]
    pub problem_type: String,
    pub title: String,
    pub status: u16,
    pub detail: String,
    pub recovery: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<SettingError>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_token: Option<String>,
    /// `workflow-exists`: an unused workflow ID to confirm with instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_id: Option<String>,
    /// `workflow-graph-mismatch`: the SHA-256 of the normalised graph that was sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_graph_sha256: Option<String>,
    /// `workflow-ambiguous` after an import: the workflow ID that was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// `workflow-ambiguous` after an import: the manifest that was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest_path: Option<String>,
    /// `batch-items-invalid`: the invalid items (at most 20) with every problem in each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub invalid_items: Vec<BatchItemProblem>,
    /// `batch-items-invalid`: how many items are invalid in total.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invalid_item_count: Option<usize>,
    /// `template-changed`: the SHA-256 of the template as it is now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_sha256: Option<String>,
    /// `character-spec-conflict`: the character's latest spec version now; absent
    /// when it has none yet. Re-read it and base the new version on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<u32>,
}

/// A workflow catalogue and non-fatal discovery errors.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct WorkflowListResponse {
    pub workflows: Vec<WorkflowSummary>,
    pub diagnostics: Vec<WorkflowDiagnostic>,
}

/// Descriptive catalogue information for one workflow.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct WorkflowSummary {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub tags: Option<Vec<String>>,
    pub category: Option<String>,
    pub thumbnail_url: Option<String>,
    pub version: String,
    /// `user` for the writable workflow root, or `pack:<id>` for a workflow pack.
    #[serde(default = "user_source")]
    #[schema(required = true)]
    pub source: String,
    /// `false` when another manifest claims the same ID, so it cannot be used.
    #[serde(default = "available_default")]
    #[schema(required = true)]
    pub available: bool,
    /// Why the workflow is unavailable, naming the other claimants.
    #[serde(default)]
    #[schema(required = true)]
    pub unavailable_reason: Option<String>,
    /// Opaque revision of the API graph and manifest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(required = true, value_type = String)]
    pub revision: Option<String>,
}

fn available_default() -> bool {
    true
}

fn user_source() -> String {
    "user".to_owned()
}

/// A manifest that could not be loaded during discovery.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct WorkflowDiagnostic {
    pub path: String,
    pub error: String,
}

/// A version 2 workflow manifest, including its parameter UI hints.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct WorkflowDetails {
    pub schema_version: u32,
    pub id: String,
    pub version: String,
    /// Opaque revision of the API graph and manifest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(required = true, value_type = String)]
    pub revision: Option<String>,
    pub title: String,
    pub workflow: String,
    pub description: Option<String>,
    pub tags: Option<Vec<String>>,
    pub category: Option<String>,
    pub thumbnail: Option<String>,
    pub parameters: std::collections::BTreeMap<String, WorkflowParameter>,
    pub presets:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, serde_json::Value>>,
    /// Optional labels for presets, keyed by preset name. Never changes values.
    #[serde(default)]
    pub preset_info: std::collections::BTreeMap<String, PresetInfo>,
    pub outputs: Vec<WorkflowOutput>,
    /// The parameter bound to the checkpoint loader, which a checkpoint profile
    /// is matched against. Absent when the workflow has none or several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint_parameter: Option<String>,
    /// Checkpoint profiles of the workflow's pack. Empty for a user workflow.
    /// A profile is applied only when a request names it.
    #[serde(default)]
    pub checkpoint_profiles: Vec<CheckpointProfileSummary>,
}

/// Presentation of one preset.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
pub struct PresetInfo {
    pub label: Option<String>,
    pub description: Option<String>,
    pub kind: Option<PresetKind>,
}

/// `layout` presets set the canvas size or arrangement.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PresetKind {
    Layout,
    Style,
    Quality,
}

/// A pack's checkpoint profile as it applies to one workflow.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, ToSchema)]
pub struct CheckpointProfileSummary {
    pub id: String,
    /// `sha256:<hex>` over the whole profile entry; send it back when submitting.
    pub revision: String,
    pub label: String,
    /// Exact checkpoint names the profile matches.
    pub checkpoints: Vec<String>,
    pub note: Option<String>,
    /// Values for the parameters this workflow defines, exactly as declared.
    pub values: std::collections::BTreeMap<String, serde_json::Value>,
    /// Names of profile values this workflow does not define; not applied.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignored: Vec<String>,
}

fn present_nullable<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// A workflow parameter, its binding constraints and advisory UI hints.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct WorkflowParameter {
    pub node: String,
    pub input: String,
    pub kind: String,
    pub required: bool,
    /// Absent if unknown, null if defaulted, or the value declared in the manifest.
    #[serde(
        default,
        deserialize_with = "present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub declared_required: Option<Option<bool>>,
    pub description: String,
    pub default: Option<serde_json::Value>,
    pub allowed_values: Option<Vec<serde_json::Value>>,
    #[schema(value_type = f64, required = false, nullable = true)]
    pub minimum: Option<serde_json::Value>,
    #[schema(value_type = f64, required = false, nullable = true)]
    pub maximum: Option<serde_json::Value>,
    pub widget: Option<String>,
    pub step: Option<f64>,
    pub options: Option<Vec<serde_json::Value>>,
    pub group: Option<String>,
    pub advanced: Option<bool>,
    pub placeholder: Option<String>,
}

/// A declared workflow output.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct WorkflowOutput {
    pub node: String,
    pub kind: String,
    /// Absent if unknown, null if defaulted, or the value declared in the manifest.
    #[serde(
        default,
        deserialize_with = "present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub declared_kind: Option<Option<String>>,
}

/// Parameter overrides and an optional manifest preset to validate.
#[derive(Debug, Default, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkflowValidationRequest {
    /// Revision from the reviewed workflow. Omit for unpinned validation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_revision: Option<String>,
    #[serde(default)]
    pub preset: Option<String>,
    /// Checkpoint profile to layer beneath the preset. Never implied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint_profile: Option<String>,
    /// Revision (`sha256:<hex>`) of the reviewed profile, from the workflow
    /// details or the validate response. Send it with `checkpoint_profile`;
    /// a changed profile is refused with 409 and nothing is written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint_profile_revision: Option<String>,
    #[serde(default)]
    pub parameters: std::collections::BTreeMap<String, serde_json::Value>,
}

/// The result of validating bindings and checking backend node availability.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct WorkflowValidationResponse {
    /// Opaque revision of the API graph and manifest that were validated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(required = true, value_type = String)]
    pub revision: Option<String>,
    pub valid: bool,
    pub parameter_errors: Vec<WorkflowParameterError>,
    /// Graph inputs left untouched by binding, not submitted parameter values.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inherited_inputs: Vec<WorkflowInheritedInput>,
    /// Every parameter with a value, and where it comes from, in the order
    /// default, checkpoint profile, preset, user value (later wins).
    #[serde(default)]
    pub effective_values: Vec<WorkflowEffectiveValue>,
    /// Revision of the named checkpoint profile that these values were resolved from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint_profile_revision: Option<String>,
    /// Profile values naming parameters this workflow does not define. They
    /// are not applied; other workflows of the pack may define them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignored_profile_values: Vec<String>,
    pub node_check: WorkflowNodeCheck,
}

/// One submitted value and its source.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct WorkflowEffectiveValue {
    pub parameter: String,
    pub value: serde_json::Value,
    pub source: WorkflowValueSource,
    /// The profile ID when `source` is `checkpoint_profile`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint_profile: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowValueSource {
    Default,
    CheckpointProfile,
    Preset,
    User,
}

/// The graph value an unbound optional parameter leaves in place.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct WorkflowInheritedInput {
    pub parameter: String,
    pub node: String,
    pub input: String,
    pub source: WorkflowInheritedSource,
}

/// The exact graph literal (JSON text), or a ComfyUI node output connection.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkflowInheritedSource {
    Literal { json: String },
    Connection { node: String, output: u64 },
}

/// A parameter binding failure.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct WorkflowParameterError {
    pub parameter: String,
    pub reason: String,
}

/// Node check state. An unavailable check never implies a valid workflow.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct WorkflowNodeCheck {
    pub status: WorkflowNodeCheckStatus,
    pub missing_classes: Vec<String>,
    pub reason: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowNodeCheckStatus {
    Available,
    Missing,
    Unavailable,
}

mod outputs;
pub use outputs::*;

mod packs;
pub use packs::*;

mod runs;
pub use runs::*;

/// Metadata for a stored reference image. Use `upload_id` as the string value
/// of an `image_upload` workflow parameter in the runs and validation APIs.
#[derive(Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
pub struct UploadResponse {
    /// Content-addressed identifier in the form `sha256:<lowercase hex digest>`.
    pub upload_id: String,
    pub sha256: String,
    pub byte_size: u64,
    /// Media type detected from the file signature, not supplied by the client.
    pub media_type: String,
    /// Sanitised basename from the first accepted upload of these bytes.
    pub original_filename: String,
}
