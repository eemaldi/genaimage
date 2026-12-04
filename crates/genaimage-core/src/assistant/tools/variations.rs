//! `submit_variations`: many runs of one reviewed request that differ in
//! exactly one swept parameter, created through the batch engine. The
//! preview lists every item, and the confirmation ID is the batch's
//! idempotency key.
//!
//! Seeds asked for as a `count` are generated here, in the preview, from the
//! confirmation ID alone (see `derive_seeds`). The preview of a confirmation
//! is re-run for every edit and every decision, so the seeds the user saw are
//! the seeds that are submitted, and a new confirmation gives new seeds.

use std::{collections::BTreeMap, sync::Arc};

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use super::{
    bounded_tool_result,
    generation::{character_summary, run_schema, run_upload_references, RunArguments},
    load_workflow,
};
use crate::{
    batch::{
        BatchPlan, BatchRequest, BatchSummary, BatchSweep, BatchView, ItemSubmission, SeedSweep,
        BATCH_ITEM_CAP,
    },
    orchestrator::BatchDriver,
    AssistantTool, CharacterLink, Harness, HarnessError, LoadedWorkflow, ParameterKind, Result,
    ToolContext,
};

/// The most items one chat confirmation may create. The batch engine allows
/// more; a chat card has to be readable, and the HTTP API serves larger sweeps.
pub(super) const VARIATION_ITEM_CAP: usize = 16;

const SEED_DOMAIN: &str = "genaimage.variations.seed.v1";

pub(super) fn variation_tools(harness: &Arc<Harness>) -> Vec<Arc<dyn AssistantTool>> {
    vec![Arc::new(SubmitVariationsTool(Arc::clone(harness)))]
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct VariationArguments {
    workflow_id: String,
    workflow_revision: String,
    #[serde(default)]
    preset: Option<String>,
    parameters: BTreeMap<String, Value>,
    #[serde(default)]
    checkpoint_profile: Option<String>,
    #[serde(default)]
    checkpoint_profile_revision: Option<String>,
    #[serde(default)]
    character: Option<CharacterLink>,
    sweep: SweepArguments,
}

/// Exactly one of `seeds`, `count` or `parameter` with `values`.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct SweepArguments {
    #[serde(default)]
    seeds: Option<Vec<Value>>,
    #[serde(default)]
    count: Option<usize>,
    /// Which seed parameter `seeds` or `count` sets, when a workflow has several.
    #[serde(default)]
    seed_parameter: Option<String>,
    #[serde(default)]
    parameter: Option<String>,
    #[serde(default)]
    values: Option<Vec<Value>>,
}

enum SweepKind<'a> {
    Seeds(&'a [Value]),
    Count(usize),
    Grid(&'a str, &'a [Value]),
}

impl SweepKind<'_> {
    fn name(&self) -> &'static str {
        match self {
            Self::Seeds(_) => "seeds",
            Self::Count(_) => "count",
            Self::Grid(..) => "grid",
        }
    }
}

fn refuse(message: impl Into<String>) -> HarnessError {
    HarnessError::InvalidToolArguments(message.into())
}

impl SweepArguments {
    fn kind(&self) -> Result<SweepKind<'_>> {
        let grid = match (&self.parameter, &self.values) {
            (Some(parameter), Some(values)) => Some((parameter.as_str(), values.as_slice())),
            (None, None) => None,
            _ => {
                return Err(refuse(
                    "a grid sweep needs both parameter and values; give both or neither",
                ))
            }
        };
        let chosen = usize::from(self.seeds.is_some())
            + usize::from(self.count.is_some())
            + usize::from(grid.is_some());
        if chosen != 1 {
            return Err(refuse(format!(
                "sweep must name exactly one way to vary the runs: seeds [..], count N, or parameter with values; it names {chosen}"
            )));
        }
        if self.seed_parameter.is_some() && grid.is_some() {
            return Err(refuse(
                "seed_parameter applies only to seeds or count; a grid names its own parameter",
            ));
        }
        let (kind, size) = match (&self.seeds, self.count, grid) {
            (Some(seeds), _, _) => (SweepKind::Seeds(seeds), seeds.len()),
            (_, Some(count), _) => (SweepKind::Count(count), count),
            (_, _, Some((parameter, values))) => (SweepKind::Grid(parameter, values), values.len()),
            _ => unreachable!("exactly one sweep was chosen"),
        };
        if size == 0 {
            return Err(refuse(
                "the sweep has nothing to vary; it needs at least one item",
            ));
        }
        if size > VARIATION_ITEM_CAP {
            return Err(refuse(format!(
                "a chat confirmation creates at most {VARIATION_ITEM_CAP} variations, and the sweep asks for {size}. Nothing was truncated or submitted; ask for fewer, or use the batch API for a larger sweep."
            )));
        }
        Ok(kind)
    }
}

impl VariationArguments {
    fn run_arguments(&self) -> RunArguments {
        RunArguments {
            workflow_id: self.workflow_id.clone(),
            workflow_revision: self.workflow_revision.clone(),
            preset: self.preset.clone(),
            parameters: self.parameters.clone(),
            checkpoint_profile: self.checkpoint_profile.clone(),
            checkpoint_profile_revision: self.checkpoint_profile_revision.clone(),
            character: self.character.clone(),
        }
    }
}

fn variations_schema() -> Value {
    let mut schema = run_schema();
    schema["properties"]["sweep"] = json!({
        "type": "object",
        "properties": {
            "seeds": {
                "type": "array",
                "items": {"type": "integer"},
                "minItems": 1,
                "maxItems": VARIATION_ITEM_CAP
            },
            "count": {"type": "integer", "minimum": 1, "maximum": VARIATION_ITEM_CAP},
            "seed_parameter": {"type": "string", "minLength": 1},
            "parameter": {"type": "string", "minLength": 1},
            "values": {"type": "array", "minItems": 1, "maxItems": VARIATION_ITEM_CAP}
        },
        "additionalProperties": false
    });
    schema["required"] = json!(["workflow_id", "workflow_revision", "parameters", "sweep"]);
    schema
}

/// The seed parameter that a seed or count sweep sets: the one named, or the
/// workflow's only seed parameter. Never a guess between several.
fn seed_parameter<'a>(workflow: &'a LoadedWorkflow, named: Option<&str>) -> Result<&'a str> {
    let seeds: Vec<&str> = workflow
        .manifest
        .parameters
        .iter()
        .filter(|(_, definition)| definition.kind == ParameterKind::Seed)
        .map(|(name, _)| name.as_str())
        .collect();
    match (named, seeds.as_slice()) {
        (Some(name), _) => seeds.iter().copied().find(|seed| *seed == name).ok_or_else(|| {
            refuse(format!(
                "'{name}' is not a seed parameter of workflow '{}'; its seed parameters are: {}",
                workflow.manifest.id,
                if seeds.is_empty() { "none".to_owned() } else { seeds.join(", ") }
            ))
        }),
        (None, [only]) => Ok(only),
        (None, []) => Err(refuse(format!(
            "workflow '{}' has no seed parameter, so seeds or count cannot vary its runs; sweep another parameter with parameter and values",
            workflow.manifest.id
        ))),
        (None, _) => Err(refuse(format!(
            "workflow '{}' has several seed parameters ({}); name the one to vary as seed_parameter",
            workflow.manifest.id,
            seeds.join(", ")
        ))),
    }
}

/// The seeds of a `count` sweep, which depend on nothing but the confirmation ID.
///
/// Candidate `j` is the first eight bytes, as a big-endian `u64`, of
/// `SHA-256("genaimage.variations.seed.v1" 0x00 confirmation_id 0x00 j)` with
/// `j` in decimal. A candidate is reduced into the seed parameter's
/// `minimum..=maximum` by remainder, with a missing minimum taken as 0 and a
/// missing maximum as `u64::MAX`; only the full `0..=u64::MAX` range keeps the
/// raw candidate. The seeds are the first `count`
/// distinct candidates, in order of `j`, so asking for fewer gives a prefix and
/// a different confirmation gives different seeds.
fn derive_seeds(
    confirmation_id: &str,
    count: usize,
    bounds: (u64, Option<u64>),
) -> Result<Vec<Value>> {
    let (low, high) = bounds;
    // `None` is the whole `u64` range, whose span does not fit a `u64`.
    let span = (high.unwrap_or(u64::MAX) - low).checked_add(1);
    if span.is_some_and(|span| span < count as u64) {
        return Err(refuse(format!(
            "the seed parameter allows only {} values, fewer than the {count} variations asked for; ask for fewer or give explicit seeds",
            span.unwrap_or_default()
        )));
    }
    let mut seeds: Vec<u64> = Vec::with_capacity(count);
    for candidate in 0..count * 64 {
        let digest = Sha256::digest(format!("{SEED_DOMAIN}\0{confirmation_id}\0{candidate}"));
        let mut raw = u64::from_be_bytes(digest[..8].try_into().expect("a digest has 32 bytes"));
        if let Some(span) = span {
            raw = low + raw % span;
        }
        if !seeds.contains(&raw) {
            seeds.push(raw);
            if seeds.len() == count {
                return Ok(seeds.into_iter().map(Value::from).collect());
            }
        }
    }
    Err(refuse(
        "could not derive distinct seeds within the seed parameter's bounds; give explicit seeds",
    ))
}

fn seed_bounds(workflow: &LoadedWorkflow, parameter: &str) -> Result<(u64, Option<u64>)> {
    let definition = &workflow.manifest.parameters[parameter];
    let unsupported = || {
        refuse(format!(
            "seed parameter '{parameter}' has bounds that generated seeds cannot honour; give explicit seeds"
        ))
    };
    let low = match &definition.minimum {
        None => 0,
        Some(minimum) => minimum.as_u64().ok_or_else(unsupported)?,
    };
    let high = match &definition.maximum {
        None => None,
        Some(maximum) => Some(maximum.as_u64().ok_or_else(unsupported)?),
    };
    if high.is_some_and(|high| high < low) {
        return Err(unsupported());
    }
    Ok((low, high))
}

struct Derivation {
    request: BatchRequest,
    kind: &'static str,
    parameter: String,
    generated: bool,
}

/// Builds the batch exactly as it will be created. The seeds of a `count`
/// sweep need `confirmation_id`.
fn batch_request(
    workflow: &LoadedWorkflow,
    arguments: &VariationArguments,
    confirmation_id: Option<&str>,
) -> Result<Derivation> {
    let kind = arguments.sweep.kind()?;
    let kind_name = kind.name();
    let named = arguments.sweep.seed_parameter.as_deref();
    let (sweep, parameter, count, generated) = match kind {
        SweepKind::Seeds(seeds) => {
            let parameter = seed_parameter(workflow, named)?.to_owned();
            let sweep = BatchSweep::Seeds(SeedSweep {
                parameter: parameter.clone(),
                values: seeds.to_vec(),
            });
            (sweep, parameter, seeds.len(), false)
        }
        SweepKind::Count(count) => {
            let confirmation_id = confirmation_id.ok_or_else(|| {
                refuse(
                    "seeds for a count are derived from the confirmation, which this call does not have; give explicit seeds or confirm the proposal",
                )
            })?;
            let parameter = seed_parameter(workflow, named)?.to_owned();
            let values = derive_seeds(confirmation_id, count, seed_bounds(workflow, &parameter)?)?;
            let sweep = BatchSweep::Seeds(SeedSweep {
                parameter: parameter.clone(),
                values,
            });
            (sweep, parameter, count, true)
        }
        SweepKind::Grid(parameter, values) => {
            let sweep = BatchSweep::Grid(BTreeMap::from([(parameter.to_owned(), values.to_vec())]));
            (sweep, parameter.to_owned(), values.len(), false)
        }
    };
    if arguments.parameters.contains_key(&parameter) {
        return Err(refuse(format!(
            "'{parameter}' is the parameter the variations sweep, and it is also set in parameters, where its value would be overwritten for every item. Remove it from parameters (its value comes from the sweep), or sweep another parameter. Nothing was done."
        )));
    }
    Ok(Derivation {
        kind: kind_name,
        request: BatchRequest {
            workflow: arguments.workflow_id.clone(),
            workflow_revision: arguments.workflow_revision.clone(),
            preset: arguments.preset.clone(),
            parameters: arguments.parameters.clone(),
            sweep,
            max_items: count.min(BATCH_ITEM_CAP),
            checkpoint_profile: arguments.checkpoint_profile.clone(),
            checkpoint_profile_revision: arguments.checkpoint_profile_revision.clone(),
            character: arguments.character.clone(),
        },
        parameter,
        generated,
    })
}

/// Turns a batch refusal into arguments the model can correct. State that moved
/// on keeps its own error, so a decision reports a conflict.
fn batch_error(error: HarnessError) -> HarnessError {
    match error {
        HarnessError::BatchItemsInvalid { total, items } => refuse(format!(
            "{total} of the variations are invalid, so nothing can be submitted: {}",
            items
                .iter()
                .map(|item| format!(
                    "item {}: {}",
                    item.index,
                    item.errors
                        .iter()
                        .map(|error| format!("{}: {}", error.parameter, error.reason))
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
                .collect::<Vec<_>>()
                .join("; ")
        )),
        HarnessError::InvalidBatchRequest(message)
        | HarnessError::BatchTooLarge(message)
        | HarnessError::InvalidRunRequest(message) => refuse(message),
        other => other,
    }
}

async fn resolve(
    harness: &Arc<Harness>,
    arguments: &VariationArguments,
    confirmation_id: Option<&str>,
) -> Result<(Derivation, BatchPlan, Value)> {
    arguments.run_arguments().check_profile_pairing()?;
    let workflow = load_workflow(
        harness,
        &arguments.workflow_id,
        Some(&arguments.workflow_revision),
    )?;
    let derivation = batch_request(&workflow, arguments, confirmation_id)?;
    let plan = harness
        .preview_batch(&derivation.request)
        .await
        .map_err(batch_error)?;
    let model_check =
        super::generation::check_model_files(harness, plan.model_files.clone()).await?;
    let character = match &arguments.character {
        Some(link) => Some(character_summary(harness, link).await?),
        None => None,
    };
    let mut preview = preview_value(&derivation, &plan, character);
    preview["model_check"] = json!(model_check);
    Ok((derivation, plan, preview))
}

fn preview_value(derivation: &Derivation, plan: &BatchPlan, character: Option<Value>) -> Value {
    let request = &derivation.request;
    let swept: Vec<&str> = request.sweep_names();
    let values: Vec<&Value> = plan
        .items
        .iter()
        .filter_map(|item| item.sweep_values.get(&derivation.parameter))
        .collect();
    let first = plan.items.first();
    let profile_id = plan
        .checkpoint_profile
        .as_ref()
        .map(|profile| profile.id.as_str());
    let shared_values: Vec<Value> = first
        .into_iter()
        .flat_map(|item| {
            item.effective_parameters
                .iter()
                .map(move |value| (item, value))
        })
        .filter(|(_, (name, _))| !swept.contains(&name.as_str()))
        .map(|(item, (name, value))| {
            let source = item.value_sources.get(name);
            let mut row = json!({"parameter": name, "value": value, "source": source});
            if source == Some(&crate::workflow::ValueSource::CheckpointProfile) {
                row["checkpoint_profile"] = json!(profile_id);
            }
            row
        })
        .collect();
    let derivation_note = derivation.generated.then(|| {
        format!(
            "{} seeds generated from this confirmation's ID with SHA-256 over \"{SEED_DOMAIN}\", the confirmation ID and an index; the same confirmation always gives the same seeds, and asking for fewer gives a prefix",
            plan.items.len()
        )
    });
    json!({
        "workflow_id": request.workflow,
        "workflow_revision": plan.workflow_revision,
        "preset": request.preset,
        "checkpoint_profile": plan.checkpoint_profile.as_ref().map(|profile| json!({
            "id": profile.id,
            "revision": profile.revision,
            "ignored": profile.ignored
        })),
        "character": character,
        "sweep": {
            "kind": derivation.kind,
            "parameter": derivation.parameter,
            "values": values,
            "generated": derivation.generated,
            "derivation": derivation_note
        },
        "item_count": plan.items.len(),
        "max_items": VARIATION_ITEM_CAP,
        "items": plan.items.iter().map(|item| json!({
            "index": item.index,
            "differs": item.sweep_values
        })).collect::<Vec<_>>(),
        "shared_values": shared_values,
        "inherited_inputs": plan.inherited_inputs.iter().map(|input| json!({
            "parameter": input.parameter,
            "node": input.node,
            "input": input.input,
            "value": input.value,
            "source": "workflow"
        })).collect::<Vec<_>>(),
        "issues": []
    })
}

fn submission_name(submission: ItemSubmission) -> &'static str {
    match submission {
        ItemSubmission::Pending => "pending",
        ItemSubmission::Submitted => "submitted",
        ItemSubmission::Failed => "failed",
        ItemSubmission::NotSubmitted => "not_submitted",
        ItemSubmission::OutcomeUnknown => "outcome_unknown",
    }
}

fn summary_name(summary: BatchSummary) -> &'static str {
    match summary {
        BatchSummary::Submitting => "submitting",
        BatchSummary::Interrupted => "interrupted",
        BatchSummary::Submitted => "submitted",
        BatchSummary::Partial => "partial",
        BatchSummary::Failed => "failed",
    }
}

/// A batch whose every item was accepted is not a finished batch: the runs are
/// queued. Anything less than accepted everywhere is an error that names what
/// was written, so that nothing is submitted a second time.
fn batch_result(view: &BatchView, replayed: bool) -> Result<Value> {
    let items: Vec<Value> = view
        .items
        .iter()
        .map(|item| {
            json!({
                "index": item.index,
                "run_id": item.run_id,
                "status": item.run_status.map_or_else(|| submission_name(item.submission), |status| status.as_str()),
                "submission": submission_name(item.submission),
                "differs": item.sweep_values,
                "error": item.error
            })
        })
        .collect();
    let batch_id = &view.record.id;
    match view.state {
        BatchSummary::Submitted | BatchSummary::Submitting => {
            let in_progress = view.state == BatchSummary::Submitting;
            Ok(bounded_tool_result(json!({
                "batch_id": batch_id,
                "state": summary_name(view.state),
                "in_progress": in_progress,
                "item_count": view.record.item_count,
                "items": items,
                "character": view.request.character,
                "replayed": replayed,
                "note": if in_progress {
                    "Some items are still being submitted and are not confirmed as queued. Check run_status for each run_id; do not submit again and do not call them queued or started."
                } else {
                    "Every item was accepted by ComfyUI. Check each run's status with run_status before saying whether any is queued, running or done."
                }
            })))
        }
        state => {
            let written: Vec<String> = view
                .items
                .iter()
                .filter_map(|item| {
                    item.run_id.as_ref().map(|run| {
                        format!(
                            "item {} run '{run}' ({})",
                            item.index,
                            submission_name(item.submission)
                        )
                    })
                })
                .collect();
            Err(HarnessError::RunConflict(format!(
                "batch '{batch_id}' was recorded with state {}: {}. {} Do not retry with a new confirmation without asking the user, and never submit the same variations again; check run_status for each run.",
                summary_name(state),
                if written.is_empty() {
                    "no item has a run".to_owned()
                } else {
                    written.join(", ")
                },
                view.items
                    .iter()
                    .filter(|item| item.run_id.is_none() || item.error.is_some())
                    .filter_map(|item| item.error.as_ref().map(|error| format!("Item {}: {error}.", item.index)))
                    .collect::<Vec<_>>()
                    .join(" ")
            )))
        }
    }
}

struct SubmitVariationsTool(Arc<Harness>);

#[async_trait]
impl AssistantTool for SubmitVariationsTool {
    fn name(&self) -> &str {
        "submit_variations"
    }

    fn description(&self) -> &str {
        "Create up to 16 variations of one exactly reviewed run after the user confirms them: the same workflow revision, preset, checkpoint profile, character link and shared parameters, differing only in one swept parameter. Give sweep exactly one of: seeds [explicit integers], count N (the server generates N distinct seeds from the confirmation, so the seeds the user sees on the card are the seeds that run), or parameter with values (a one-parameter grid, for example cfg or a prompt). Name seed_parameter only when the workflow has several seed parameters. Do not set the swept parameter in parameters. The card lists every item and the shared values with their sources. The workflow revision, profile revision and character link are re-checked at submission, and the confirmation ID is the idempotency key. The result lists each item's run_id and status; each item is accepted by ComfyUI, not finished: check run_status before calling any of them queued, running or done. A failure or partial result names what was written: never resubmit it. Pin workflow_revision from inspect_workflow. Name a checkpoint_profile only with its checkpoint_profile_revision. Pass character {id, spec_version} only for a spec version you read to complete: true. Never choose image inputs: they are the user's. An unknown workflow_id is refused with the installed workflow IDs (\"workflow changed\" means a known workflow has a new revision). A checkpoint or other model file ComfyUI does not list is refused with the installed choices. The result's model_check is verified, not_applicable or not_performed; not_performed means ComfyUI could not be asked, so the files are unchecked, never passed."
    }

    fn json_schema(&self) -> Value {
        variations_schema()
    }

    fn requires_confirmation(&self) -> bool {
        true
    }

    async fn referenced_uploads(&self, arguments: &Value) -> Result<Vec<String>> {
        let mut uploads = run_upload_references(&self.0, arguments)?;
        let sweep = arguments.get("sweep");
        let parameter = sweep
            .and_then(|sweep| sweep.get("parameter"))
            .and_then(Value::as_str);
        let values = sweep
            .and_then(|sweep| sweep.get("values"))
            .and_then(Value::as_array);
        let workflow_id = arguments.get("workflow_id").and_then(Value::as_str);
        let revision = arguments.get("workflow_revision").and_then(Value::as_str);
        if let (Some(parameter), Some(values), Some(workflow_id)) = (parameter, values, workflow_id)
        {
            let loaded = self
                .0
                .load_api_workflow(workflow_id, revision)
                .or_else(|_| self.0.load_api_workflow(workflow_id, None));
            if let Ok(Some(workflow)) = loaded {
                if workflow
                    .manifest
                    .parameters
                    .get(parameter)
                    .is_some_and(|definition| definition.kind == ParameterKind::ImageUpload)
                {
                    for value in values {
                        match value {
                            Value::String(id) => uploads.push(id.clone()),
                            other => {
                                return Err(refuse(format!(
                                    "sweep values for the image parameter '{parameter}' must be upload_id strings of images the user attached; one is {}. Nothing was done.",
                                    super::generation::json_kind(other)
                                )))
                            }
                        }
                    }
                }
            }
        }
        Ok(uploads)
    }

    async fn preview(&self, arguments: &Value) -> Result<Option<Value>> {
        let arguments: VariationArguments = serde_json::from_value(arguments.clone())?;
        resolve(&self.0, &arguments, None)
            .await
            .map(|(_, _, preview)| Some(preview))
    }

    async fn preview_for(&self, confirmation_id: &str, arguments: &Value) -> Result<Option<Value>> {
        let arguments: VariationArguments = serde_json::from_value(arguments.clone())?;
        resolve(&self.0, &arguments, Some(confirmation_id))
            .await
            .map(|(_, _, preview)| Some(preview))
    }

    async fn invoke(&self, context: ToolContext, arguments: Value) -> Result<Value> {
        let confirmation_id = context.confirmation_id.ok_or_else(|| {
            HarnessError::ToolConfirmationConflict(
                "submit_variations requires a confirmation ID and cannot be invoked automatically"
                    .into(),
            )
        })?;
        let arguments: VariationArguments = serde_json::from_value(arguments)?;
        let derivation = match resolve(&self.0, &arguments, Some(&confirmation_id)).await {
            Ok((derivation, _, _)) => derivation,
            Err(error) => {
                // A batch already recorded under this confirmation is returned
                // as recorded, even if the workflow or profile changed since,
                // but only for the request it was recorded for.
                return match self.0.batch_for_submission_key(&confirmation_id).await? {
                    Some(view) if is_state_change(&error) => {
                        if !recorded_for(&arguments, &view.request) {
                            return Err(HarnessError::IdempotencyConflict);
                        }
                        batch_result(&view, true)
                    }
                    Some(_) => Err(self.name_written_batch(&confirmation_id, error).await),
                    None => Err(error),
                };
            }
        };
        let creation = match self
            .0
            .create_batch(confirmation_id.clone(), derivation.request)
            .await
        {
            Ok(creation) => creation,
            Err(error) => return Err(self.name_written_batch(&confirmation_id, error).await),
        };
        let (replayed, id) = (creation.replayed, creation.batch.record.id.clone());
        if let Some(driver) = creation.driver {
            if let Err(error) = self.drive(driver).await {
                return Err(self.name_written_batch(&confirmation_id, error).await);
            }
        }
        match self.0.get_batch(&id).await {
            Ok(view) => batch_result(&view, replayed),
            Err(error) => Err(self.name_written_batch(&confirmation_id, error).await),
        }
    }
}

/// Whether a recorded batch is the one these arguments describe. A `count`
/// sweep was recorded as the seeds derived from the confirmation, which cannot
/// be derived again without the workflow, so only its size is compared.
fn recorded_for(arguments: &VariationArguments, recorded: &BatchRequest) -> bool {
    let same_sweep = match (&recorded.sweep, arguments.sweep.kind()) {
        (BatchSweep::Seeds(seeds), Ok(SweepKind::Seeds(wanted))) => {
            seeds.values.as_slice() == wanted
                && arguments
                    .sweep
                    .seed_parameter
                    .as_ref()
                    .map_or(true, |named| *named == seeds.parameter)
        }
        (BatchSweep::Seeds(seeds), Ok(SweepKind::Count(count))) => seeds.values.len() == count,
        (BatchSweep::Grid(grid), Ok(SweepKind::Grid(parameter, values))) => {
            grid.len() == 1
                && grid
                    .get(parameter)
                    .is_some_and(|recorded| recorded == values)
        }
        _ => false,
    };
    same_sweep
        && recorded.workflow == arguments.workflow_id
        && recorded.workflow_revision == arguments.workflow_revision
        && recorded.preset == arguments.preset
        && recorded.parameters == arguments.parameters
        && recorded.checkpoint_profile == arguments.checkpoint_profile
        && recorded.checkpoint_profile_revision == arguments.checkpoint_profile_revision
        && recorded.character == arguments.character
}

/// Whether a refusal says the world moved on, not that the arguments are wrong.
fn is_state_change(error: &HarnessError) -> bool {
    matches!(
        error,
        HarnessError::WorkflowChanged
            | HarnessError::WorkflowNotFound { .. }
            | HarnessError::ModelFilesMissing(_)
            | HarnessError::CheckpointProfileChanged
            | HarnessError::SourceWorkflowChanged { .. }
    )
}

impl SubmitVariationsTool {
    /// Submits the batch's items on a task of its own, so that dropping this
    /// call cannot abandon a batch half sent. Under the server the task is
    /// tracked and drained at shutdown and honours its shutdown and deadline
    /// tokens, as the batch API's driver does; a host that is already shutting
    /// down leaves the items unsent and marked so. Runs reaching the queue are
    /// monitored by the server's event bridge.
    async fn drive(&self, driver: BatchDriver) -> Result<()> {
        let stopped =
            || HarnessError::RunConflict("the submission driver stopped unexpectedly".into());
        let (done, finished) = tokio::sync::oneshot::channel();
        let Some(host) = self.0.task_host() else {
            let task = tokio::spawn(driver.run(
                CancellationToken::new(),
                CancellationToken::new(),
                Arc::new(|_| {}),
            ));
            return task.await.map_err(|_| stopped());
        };
        let slot = Arc::new(std::sync::Mutex::new(Some(driver)));
        let (stop, deadline) = (host.shutdown(), host.deadline());
        let task_slot = Arc::clone(&slot);
        let admitted = host.spawn(Box::pin(async move {
            let driver = task_slot.lock().expect("driver slot").take();
            if let Some(driver) = driver {
                driver.run(stop, deadline, Arc::new(|_| {})).await;
            }
            let _ = done.send(());
        }));
        if admitted {
            return finished.await.map_err(|_| stopped());
        }
        let driver = slot.lock().expect("driver slot").take();
        if let Some(driver) = driver {
            driver
                .abandon("The server was shutting down before this item was submitted.")
                .await?;
        }
        Ok(())
    }

    /// A failure after the batch was reserved must say which batch was written,
    /// so that nothing is submitted a second time.
    async fn name_written_batch(&self, confirmation_id: &str, error: HarnessError) -> HarnessError {
        match self.0.batch_for_submission_key(confirmation_id).await {
            Ok(Some(view)) => HarnessError::RunConflict(format!(
                "batch '{}' was written (state {}) but the submission failed: {error}. Do not resubmit; check run_status for its runs.",
                view.record.id,
                summary_name(view.state)
            )),
            _ => error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_seeds_depend_only_on_the_confirmation_and_form_a_prefix() {
        let full = (0, None);
        let four = derive_seeds("confirmation-a", 4, full).unwrap();
        assert_eq!(four, derive_seeds("confirmation-a", 4, full).unwrap());
        assert_eq!(
            &four[..2],
            derive_seeds("confirmation-a", 2, full).unwrap().as_slice()
        );
        assert_ne!(four, derive_seeds("confirmation-b", 4, full).unwrap());
        // Pinned, so the documented derivation cannot drift unnoticed.
        let digest = Sha256::digest(format!("{SEED_DOMAIN}\0{}\0{}", "confirmation-a", 0));
        assert_eq!(
            four[0],
            Value::from(u64::from_be_bytes(digest[..8].try_into().unwrap()))
        );
    }

    #[test]
    fn a_minimum_without_a_maximum_is_honoured_and_the_full_range_is_not_reduced() {
        for (bounds, low) in [((10, None), 10), ((u64::MAX - 40, None), u64::MAX - 40)] {
            let seeds = derive_seeds("c", 16, bounds).unwrap();
            let values: Vec<u64> = seeds.iter().map(|seed| seed.as_u64().unwrap()).collect();
            assert!(values.iter().all(|seed| *seed >= low), "{values:?}");
            let mut distinct = values.clone();
            distinct.sort_unstable();
            distinct.dedup();
            assert_eq!(distinct.len(), 16);
        }
        // Too small a range for the count is refused, not wrapped.
        assert!(derive_seeds("c", 16, (u64::MAX - 5, None)).is_err());
        let full = derive_seeds("c", 3, (0, None)).unwrap();
        let digest = Sha256::digest(format!("{SEED_DOMAIN}\0{}\0{}", "c", 0));
        assert_eq!(
            full[0],
            Value::from(u64::from_be_bytes(digest[..8].try_into().unwrap())),
            "the full range keeps the raw candidate"
        );
    }

    #[test]
    fn bounded_seed_parameters_stay_inside_their_bounds_and_distinct() {
        let seeds = derive_seeds("c", 8, (10, Some(17))).unwrap();
        let mut values: Vec<u64> = seeds.iter().map(|seed| seed.as_u64().unwrap()).collect();
        values.sort_unstable();
        assert_eq!(values, (10..=17).collect::<Vec<_>>());
        assert!(derive_seeds("c", 9, (10, Some(17))).is_err());
    }

    #[test]
    fn the_sweep_names_exactly_one_way_and_is_capped() {
        let sweep = |value: Value| -> Result<()> {
            serde_json::from_value::<SweepArguments>(value)
                .unwrap()
                .kind()
                .map(|_| ())
        };
        assert!(sweep(json!({"count": 16})).is_ok());
        assert!(sweep(json!({"seeds": [1, 2]})).is_ok());
        assert!(sweep(json!({"parameter": "cfg", "values": [1]})).is_ok());
        for bad in [
            json!({}),
            json!({"count": 0}),
            json!({"count": 17}),
            json!({"seeds": [], "count": 2}),
            json!({"seeds": [1], "count": 1}),
            json!({"parameter": "cfg"}),
            json!({"values": [1]}),
            json!({"parameter": "cfg", "values": [1], "seed_parameter": "seed"}),
            json!({"seeds": (0..17).collect::<Vec<_>>()}),
        ] {
            assert!(sweep(bad.clone()).is_err(), "{bad}");
        }
    }
}
