//! `rerun_with_changes`: a new run that is an earlier run with some values
//! changed ("make it darker"). It is a new, ordinary, keyed submission that
//! records the source in `derived_from`; it is not the identical re-run of
//! `POST /runs/{id}/rerun`, which stays `rerun_of`.
//!
//! Nothing is rebuilt from current workflow data. The request starts from the
//! source run's verified recorded request (workflow revision, preset, the
//! resolved values, profile and revision, character), pins the source's own
//! workflow revision, and refuses if that revision is no longer current.

use std::{collections::BTreeMap, sync::Arc};

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};

use super::generation::{
    layer, name_written_run, resolve_run, run_schema, submission_result, RunArguments,
};
use crate::{
    orchestrator::RecordedRun, AssistantTool, CharacterLink, Harness, HarnessError, LoadedWorkflow,
    ParameterKind, Result, ToolContext,
};

pub(super) fn rerun_tools(harness: &Arc<Harness>) -> Vec<Arc<dyn AssistantTool>> {
    vec![Arc::new(RerunWithChangesTool(Arc::clone(harness)))]
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RerunArguments {
    run_id: String,
    changes: BTreeMap<String, Value>,
    #[serde(default)]
    character: Option<CharacterLink>,
}

fn refuse(message: impl Into<String>) -> HarnessError {
    HarnessError::InvalidToolArguments(message.into())
}

fn rerun_schema() -> Value {
    let mut character = run_schema()["properties"]["character"].clone();
    character["properties"]["spec_version"]["minimum"] = json!(1);
    json!({
        "type": "object",
        "properties": {
            "run_id": {"type": "string", "minLength": 1},
            "changes": {"type": "object"},
            "character": character
        },
        "required": ["run_id", "changes"],
        "additionalProperties": false
    })
}

/// The source run's workflow at the revision the run recorded. A workflow that
/// has moved on is not a reason to rebuild the run from the new one.
fn source_workflow(harness: &Harness, recorded: &RecordedRun) -> Result<LoadedWorkflow> {
    let run = &recorded.run;
    harness
        .load_api_workflow(&run.workflow_id, Some(&recorded.workflow_revision))
        .map_err(|error| match error {
            HarnessError::WorkflowChanged | HarnessError::WorkflowNotFound { .. } => {
                HarnessError::SourceWorkflowChanged {
                    run_id: run.id.clone(),
                }
            }
            other => other,
        })?
        .ok_or_else(|| HarnessError::SourceWorkflowChanged {
            run_id: run.id.clone(),
        })
}

/// The values the source run set explicitly: those that preset, profile and
/// workflow defaults would not have given it. Layering the recorded profile at
/// its recorded revision refuses a profile that changed since.
async fn explicit_values(
    harness: &Arc<Harness>,
    workflow: &LoadedWorkflow,
    recorded: &RecordedRun,
) -> Result<BTreeMap<String, Value>> {
    let checkpoint = workflow.checkpoint_parameter().map(str::to_owned);
    let mut probe = BTreeMap::new();
    if let (Some(_), Some(name)) = (&recorded.checkpoint_profile, &checkpoint) {
        // Only so that the profile can be matched to the recorded checkpoint.
        if let Some(value) = recorded.parameters.get(name) {
            probe.insert(name.clone(), value.clone());
        }
    }
    let layered = layer(
        harness,
        workflow,
        &RunArguments {
            workflow_id: workflow.manifest.id.clone(),
            workflow_revision: recorded.workflow_revision.clone(),
            preset: recorded.preset.clone(),
            parameters: probe.clone(),
            checkpoint_profile: recorded.checkpoint_profile.clone(),
            checkpoint_profile_revision: recorded.checkpoint_profile_revision.clone(),
            character: None,
        },
    )
    .await?;
    // A required parameter without a default has no baseline: it is always explicit.
    let mut seeded = layered.overrides;
    let mut explicit_only: Vec<String> = probe.keys().cloned().collect();
    for (name, definition) in &workflow.manifest.parameters {
        if definition.required && definition.default.is_none() && !seeded.contains_key(name) {
            if let Some(value) = recorded.parameters.get(name) {
                seeded.insert(name.clone(), value.clone());
                explicit_only.push(name.clone());
            }
        }
    }
    let mut baseline = workflow
        .bind(recorded.preset.as_deref(), &seeded)?
        .parameters;
    for name in &explicit_only {
        baseline.remove(name);
    }
    Ok(recorded
        .parameters
        .iter()
        .filter(|(name, value)| baseline.get(*name) != Some(*value))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect())
}

struct Proposal {
    arguments: RunArguments,
    source: String,
    preview: Value,
}

async fn resolve(harness: &Arc<Harness>, arguments: &RerunArguments) -> Result<Proposal> {
    if arguments.changes.is_empty() && arguments.character.is_none() {
        return Err(refuse(
            "changes is empty, so this would run the source again unchanged; name at least one parameter to change",
        ));
    }
    let recorded = harness.recorded_run(&arguments.run_id).await?;
    if recorded.checkpoint_profile.is_some() && recorded.checkpoint_profile_revision.is_none() {
        return Err(HarnessError::RunConflict(format!(
            "run '{}' recorded checkpoint profile '{}' without its revision, so the profile cannot be carried exactly; propose a fresh run instead",
            recorded.run.id,
            recorded.checkpoint_profile.as_deref().unwrap_or_default()
        )));
    }
    let workflow = source_workflow(harness, &recorded)?;
    // An image carried over must still be the file the source ran with.
    harness
        .verify_carried_inputs(&recorded, &arguments.changes.keys().cloned().collect())
        .await?;
    if let Some(name) = arguments
        .changes
        .keys()
        .find(|name| !workflow.manifest.parameters.contains_key(*name))
    {
        return Err(refuse(format!(
            "'{name}' is not a parameter of workflow '{}'; nothing was changed",
            workflow.manifest.id
        )));
    }
    let mut parameters = explicit_values(harness, &workflow, &recorded).await?;
    parameters.extend(
        arguments
            .changes
            .iter()
            .map(|(name, value)| (name.clone(), value.clone())),
    );
    let character_source = if arguments.character.is_some() {
        "argument"
    } else if recorded.run.character.is_some() {
        "source_run"
    } else {
        "none"
    };
    let new_arguments = RunArguments {
        workflow_id: recorded.run.workflow_id.clone(),
        workflow_revision: recorded.workflow_revision.clone(),
        preset: recorded.preset.clone(),
        parameters,
        checkpoint_profile: recorded.checkpoint_profile.clone(),
        checkpoint_profile_revision: recorded.checkpoint_profile_revision.clone(),
        character: arguments
            .character
            .clone()
            .or_else(|| recorded.run.character.clone()),
    };
    let mut preview = resolve_run(harness, &new_arguments).await?;

    // What the new run will record must be exactly the source's values with
    // the changes applied, whatever sources the layers give them.
    let layered = layer(harness, &workflow, &new_arguments).await?;
    let effective = workflow
        .bind(new_arguments.preset.as_deref(), &layered.overrides)?
        .parameters;
    let mut expected = recorded.parameters.clone();
    expected.extend(
        arguments
            .changes
            .iter()
            .map(|(name, value)| (name.clone(), value.clone())),
    );
    if effective != expected {
        let differing = effective
            .keys()
            .chain(expected.keys())
            .find(|name| effective.get(*name) != expected.get(*name))
            .cloned()
            .unwrap_or_default();
        return Err(HarnessError::RunConflict(format!(
            "the source run's values cannot be reproduced from its recorded request ('{differing}' differs), so it cannot be changed and run again; propose a fresh run instead"
        )));
    }

    let source = recorded.run.character.clone();
    let diff: Vec<Value> = effective
        .keys()
        .chain(recorded.parameters.keys())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter(|name| recorded.parameters.get(*name) != effective.get(*name))
        .map(|name| {
            let source = preview["effective_values"]
                .as_array()
                .and_then(|rows| rows.iter().find(|row| row["parameter"] == *name))
                .map(|row| row["source"].clone());
            json!({
                "parameter": name,
                "before": recorded.parameters.get(name),
                "after": effective.get(name),
                "source": source
            })
        })
        .collect();
    let character_changed = new_arguments.character != source;
    if diff.is_empty() && !character_changed {
        return Err(refuse(format!(
            "the changes leave every value as run '{}' had it, so this would run it again unchanged; name a value that differs",
            recorded.run.id
        )));
    }
    let image_parameters: Vec<&String> = workflow
        .manifest
        .parameters
        .iter()
        .filter(|(_, definition)| definition.kind == ParameterKind::ImageUpload)
        .map(|(name, _)| name)
        .collect();
    let carried_images: Vec<Value> = image_parameters
        .into_iter()
        .filter(|name| !arguments.changes.contains_key(*name))
        .filter_map(|name| {
            recorded
                .parameters
                .get(name)
                .map(|value| json!({"parameter": name, "value": value}))
        })
        .collect();
    let object = preview.as_object_mut().expect("a run preview is an object");
    object.insert(
        "source_run".into(),
        json!({
            "run_id": recorded.run.id,
            "workflow_id": recorded.run.workflow_id,
            "workflow_revision": recorded.workflow_revision,
            "created_at": recorded.run.created_at,
            "batch_id": recorded.run.batch_id,
            "character": source
        }),
    );
    object.insert("diff".into(), json!(diff));
    object.insert("character_source".into(), json!(character_source));
    object.insert(
        "character_change".into(),
        if character_changed {
            json!({"before": source, "after": new_arguments.character})
        } else {
            Value::Null
        },
    );
    object.insert("carried_image_inputs".into(), json!(carried_images));
    Ok(Proposal {
        arguments: new_arguments,
        source: recorded.run.id,
        preview,
    })
}

struct RerunWithChangesTool(Arc<Harness>);

impl RerunWithChangesTool {
    /// Whether a run recorded under the confirmation is the copy these
    /// arguments describe, from recorded data alone: the source's resolved
    /// values with the changes applied, and the character link.
    async fn check_recorded_copy(
        &self,
        arguments: &RerunArguments,
        copy: &crate::RunRecord,
    ) -> Result<()> {
        let source = self.0.recorded_run(&arguments.run_id).await?;
        let mut expected = source.parameters.clone();
        expected.extend(
            arguments
                .changes
                .iter()
                .map(|(name, value)| (name.clone(), value.clone())),
        );
        let character = arguments
            .character
            .clone()
            .or_else(|| source.run.character.clone());
        if serde_json::to_value(&expected)? != copy.parameters || character != copy.character {
            return Err(HarnessError::IdempotencyConflict);
        }
        Ok(())
    }
}

#[async_trait]
impl AssistantTool for RerunWithChangesTool {
    fn name(&self) -> &str {
        "rerun_with_changes"
    }

    fn description(&self) -> &str {
        "Run an earlier run again with some parameter values changed, after the user confirms it (for example \"make it darker\": change the prompt). Give the source run_id and changes {parameter: new value}, only the parameters that change. The new run keeps everything else exactly as the source recorded it: the same workflow revision, preset, checkpoint profile and revision, values and image inputs, and the character link unless you pass a different character {id, spec_version}. It is refused, and nothing is written, if the workflow or the checkpoint profile changed since the source run: then propose a fresh run with propose_run and submit_run instead. The card shows the parameter diff against the source and every effective value with its source. The confirmation ID is the idempotency key. The new run records the source as derived_from; it is not an identical re-run. A result without a run_id is a failure; a result with in_progress true is not yet confirmed as queued, so check run_status. Never choose image inputs: an image in changes must be one the user attached; the source's own image inputs are carried unchanged. An unknown workflow_id is refused with the installed workflow IDs (\"workflow changed\" means a known workflow has a new revision). A checkpoint or other model file ComfyUI does not list is refused with the installed choices. The result's model_check is verified, not_applicable or not_performed; not_performed means ComfyUI could not be asked, so the files are unchecked, never passed."
    }

    fn json_schema(&self) -> Value {
        rerun_schema()
    }

    fn requires_confirmation(&self) -> bool {
        true
    }

    async fn referenced_uploads(&self, arguments: &Value) -> Result<Vec<String>> {
        let (Some(run_id), Some(changes)) = (
            arguments.get("run_id").and_then(Value::as_str),
            arguments.get("changes").and_then(Value::as_object),
        ) else {
            return Ok(Vec::new());
        };
        let Ok(run) = self.0.get_run(run_id) else {
            return Ok(Vec::new());
        };
        let revision = run.workflow_revision();
        let Ok(Some(workflow)) = self
            .0
            .load_api_workflow(&run.workflow_id, revision.as_deref())
            .or_else(|_| self.0.load_api_workflow(&run.workflow_id, None))
        else {
            return Ok(Vec::new());
        };
        workflow
            .manifest
            .parameters
            .iter()
            .filter(|(_, definition)| definition.kind == ParameterKind::ImageUpload)
            .filter_map(|(name, _)| changes.get(name).map(|value| (name, value)))
            .map(|(name, value)| match value {
                Value::String(id) => Ok(id.clone()),
                other => Err(refuse(format!(
                    "parameter '{name}' is an image upload and must be the upload_id string of an image the user attached; it is {}. Nothing was done.",
                    super::generation::json_kind(other)
                ))),
            })
            .collect()
    }

    async fn preview(&self, arguments: &Value) -> Result<Option<Value>> {
        let arguments: RerunArguments = serde_json::from_value(arguments.clone())?;
        resolve(&self.0, &arguments)
            .await
            .map(|proposal| Some(proposal.preview))
    }

    async fn invoke(&self, context: ToolContext, arguments: Value) -> Result<Value> {
        let confirmation_id = context.confirmation_id.ok_or_else(|| {
            HarnessError::ToolConfirmationConflict(
                "rerun_with_changes requires a confirmation ID and cannot be invoked automatically"
                    .into(),
            )
        })?;
        let arguments: RerunArguments = serde_json::from_value(arguments)?;
        let source = arguments.run_id.clone();
        let proposal = match resolve(&self.0, &arguments).await {
            Ok(proposal) => proposal,
            Err(error) => {
                // The request cannot be rebuilt, because the workflow, the
                // profile or an image moved on. A run already recorded under
                // this confirmation for this source still answers; it was
                // recorded for a request that this call can no longer
                // compare, so only its source is checked.
                return match self
                    .0
                    .find_derived_submission(confirmation_id.clone(), &source)
                    .await?
                {
                    Some(submission) => {
                        self.check_recorded_copy(&arguments, &submission.run)
                            .await?;
                        let recorded = self.0.recorded_run(&submission.run.id).await.ok();
                        let profile = recorded.as_ref().and_then(|recorded| {
                            recorded
                                .checkpoint_profile
                                .as_deref()
                                .map(|id| (id, recorded.checkpoint_profile_revision.as_deref()))
                        });
                        submission_result(profile, submission)
                    }
                    None => Err(error),
                };
            }
        };
        // Whatever is recorded under this confirmation must be this exact
        // request; another request under the key is an idempotency conflict.
        if let Some(submission) = self
            .0
            .find_keyed_derived_submission(
                confirmation_id.clone(),
                proposal.arguments.request(),
                &proposal.source,
            )
            .await?
        {
            return submission_result(proposal.arguments.profile_pin(), submission);
        }
        match self
            .0
            .submit_keyed_derived(
                confirmation_id.clone(),
                proposal.arguments.request(),
                proposal.source,
            )
            .await
        {
            Ok(submission) => submission_result(proposal.arguments.profile_pin(), submission),
            Err(error) => Err(name_written_run(&self.0, &confirmation_id, error).await),
        }
    }
}
