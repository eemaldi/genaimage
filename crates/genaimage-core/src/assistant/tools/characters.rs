//! Compact-tier tools: spec edits, output decisions and reference attachments.
//!
//! These append a spec version, record a decision or add or remove a reference,
//! all append-only, so a client may offer one tap. The protocol is the full
//! tier's: a deterministic preview with no write, a `preview_token` bound to the
//! arguments, the confirmation ID as the idempotency key, and an interrupted
//! invocation settling as `outcome_unknown`. A tool that fails after the user
//! confirmed has written nothing, and says so.
//!
//! Every preview carries `undoable`. Only a decision (`cleared`) and an attached
//! reference (a soft remove) can be undone. A spec is never undone: a mistaken
//! version is corrected by proposing a new one.

use std::sync::Arc;

use async_trait::async_trait;
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};

use crate::{
    characters::{
        CharacterSpec, Decision, IdempotencyKey, NewCharacter, NewDecision, NewReference,
        NewSpecVersion, ReferenceListQuery, ReferenceRole, MAX_ACTIVE_REFERENCES, NAME_MAX_BYTES,
        NOTE_MAX_BYTES, SPEC_MAX_BYTES,
    },
    AssistantTool, CharacterService, ConfirmationTier, Harness, HarnessError, Result, RunStatus,
    ToolContext,
};

mod diff;

/// The spec's own bound, the name and notes, with room for the JSON around them.
const MAX_ARGUMENT_BYTES: usize = SPEC_MAX_BYTES + NAME_MAX_BYTES + 2 * NOTE_MAX_BYTES + 4 * 1024;
const REFERENCE_PAGES: usize = 20;

pub(super) fn character_tools(harness: &Arc<Harness>) -> Vec<Arc<dyn AssistantTool>> {
    vec![
        Arc::new(CreateCharacterTool(Arc::clone(harness))),
        Arc::new(UpdateCharacterSpecTool(Arc::clone(harness))),
        Arc::new(DecideOutputTool(Arc::clone(harness))),
        Arc::new(AttachReferenceTool(Arc::clone(harness))),
        Arc::new(RemoveReferenceTool(Arc::clone(harness))),
    ]
}

fn parse<T: DeserializeOwned>(arguments: &Value) -> Result<T> {
    let size = serde_json::to_vec(arguments).map_or(usize::MAX, |bytes| bytes.len());
    if size > MAX_ARGUMENT_BYTES {
        return Err(HarnessError::InvalidToolArguments(format!(
            "The arguments are {size} bytes; at most {MAX_ARGUMENT_BYTES} are accepted. Nothing was done."
        )));
    }
    serde_json::from_value(arguments.clone())
        .map_err(|error| HarnessError::InvalidToolArguments(error.to_string()))
}

/// The confirmation ID is the idempotency key: a retried decision replays the
/// first write and never writes twice.
fn key(context: &ToolContext, tool: &str) -> Result<IdempotencyKey> {
    let id = context.confirmation_id.as_deref().ok_or_else(|| {
        HarnessError::ToolConfirmationConflict(format!(
            "{tool} requires a confirmation ID and cannot be invoked automatically"
        ))
    })?;
    IdempotencyKey::parse(id)
}

fn spec_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "summary": {"type": "string", "minLength": 1, "maxLength": 2000},
            "elements": {
                "type": "array",
                "maxItems": 64,
                "items": {
                    "type": "object",
                    "properties": {
                        "id": {"type": "string", "minLength": 1, "maxLength": 48},
                        "category": {"type": "string", "enum": [
                            "silhouette", "proportions", "anatomy", "clothing",
                            "equipment", "materials", "colour", "other"
                        ]},
                        "description": {"type": "string", "minLength": 1, "maxLength": 1000},
                        "requirement": {"type": "string", "enum": ["mandatory", "flexible", "unspecified"]}
                    },
                    "required": ["id", "category", "description", "requirement"],
                    "additionalProperties": false
                }
            },
            "palette": {
                "type": "array",
                "maxItems": 32,
                "items": {
                    "type": "object",
                    "properties": {
                        "name": {"type": "string", "minLength": 1, "maxLength": 64},
                        "hex": {"type": "string", "minLength": 7, "maxLength": 7},
                        "role": {"type": "string", "minLength": 1, "maxLength": 64}
                    },
                    "required": ["name"],
                    "additionalProperties": false
                }
            },
            "views": {
                "type": "array",
                "maxItems": 4,
                "items": {"type": "string", "enum": ["front", "side", "back", "three_quarter"]}
            },
            "style_notes": {"type": "string", "maxLength": 4000}
        },
        "required": ["summary"],
        "additionalProperties": false
    })
}

fn note_schema() -> Value {
    json!({"type": "string", "maxLength": NOTE_MAX_BYTES})
}

fn describe(spec: &CharacterSpec) -> String {
    format!(
        "{} element(s), {} palette entr{}, {} view(s)",
        spec.elements.len(),
        spec.palette.len(),
        if spec.palette.len() == 1 { "y" } else { "ies" },
        spec.views.len()
    )
}

fn service(harness: &Arc<Harness>) -> CharacterService {
    harness.characters()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateArguments {
    name: String,
    #[serde(default)]
    spec: Option<CharacterSpec>,
    #[serde(default)]
    note: Option<String>,
}

struct CreateCharacterTool(Arc<Harness>);

impl CreateCharacterTool {
    fn checked(arguments: &Value) -> Result<CreateArguments> {
        let arguments: CreateArguments = parse(arguments)?;
        crate::characters::validate_name(&arguments.name)?;
        crate::characters::validate_note("note", arguments.note.as_deref())?;
        match (&arguments.spec, &arguments.note) {
            (Some(spec), _) => spec.validate()?,
            (None, Some(_)) => {
                return Err(HarnessError::InvalidCharacterRequest(
                    "A note belongs to a spec version; give a spec or omit the note.".into(),
                ))
            }
            (None, None) => {}
        }
        Ok(arguments)
    }
}

#[async_trait]
impl AssistantTool for CreateCharacterTool {
    fn name(&self) -> &str {
        "create_character"
    }

    fn description(&self) -> &str {
        "Propose a new character, optionally with its first spec version. Compact confirmation: the user confirms the preview with one tap, and nothing is written until then. Characters and spec versions are append-only. Describe only what the user told you; you cannot see the images they attached."
    }

    fn json_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "name": {"type": "string", "minLength": 1, "maxLength": NAME_MAX_BYTES},
                "spec": spec_schema(),
                "note": note_schema()
            },
            "required": ["name"],
            "additionalProperties": false
        })
    }

    fn requires_confirmation(&self) -> bool {
        true
    }

    fn confirmation_tier(&self) -> ConfirmationTier {
        ConfirmationTier::Compact
    }

    async fn preview(&self, arguments: &Value) -> Result<Option<Value>> {
        let arguments = Self::checked(arguments)?;
        let headline = match &arguments.spec {
            Some(spec) => format!(
                "Create character '{}' with spec version 1 ({})",
                arguments.name,
                describe(spec)
            ),
            None => format!("Create character '{}' without a spec", arguments.name),
        };
        Ok(Some(json!({
            "headline": headline,
            "undoable": false,
            "name": arguments.name,
            "spec_version": arguments.spec.as_ref().map(|_| 1),
            "spec": arguments.spec,
            "note": arguments.note
        })))
    }

    async fn invoke(&self, context: ToolContext, arguments: Value) -> Result<Value> {
        let key = key(&context, self.name())?;
        let arguments = Self::checked(&arguments)?;
        let written = service(&self.0)
            .create_character_written(
                NewCharacter {
                    name: arguments.name,
                    spec: arguments.spec,
                    note: arguments.note,
                },
                Some(&key),
            )
            .await?;
        let created = written.record;
        Ok(json!({
            "character_id": created.character.id,
            "name": created.character.name,
            "created_at": created.character.created_at,
            "spec_version": created.spec_version.map(|version| version.version),
            "replayed": written.replayed
        }))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateArguments {
    character_id: String,
    #[serde(default)]
    based_on: Option<u32>,
    spec: CharacterSpec,
    #[serde(default)]
    note: Option<String>,
}

struct UpdateCharacterSpecTool(Arc<Harness>);

#[async_trait]
impl AssistantTool for UpdateCharacterSpecTool {
    fn name(&self) -> &str {
        "update_character_spec"
    }

    fn description(&self) -> &str {
        "Propose a new spec version for a character. It never overwrites: it appends the next version and the earlier ones stay. Read the spec with get_character_spec first and give the version you read as based_on (omit it only for a character that has no spec version yet). Send the whole new spec, not a patch. If the character has moved on, nothing is written and the error names its latest version: read that and propose again. Compact confirmation: the preview is a structured diff against based_on (summary, style notes, elements, palette and views added, removed or changed) and the user confirms it with one tap."
    }

    fn json_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "character_id": {"type": "string", "minLength": 1},
                "based_on": {"type": "integer", "minimum": 1},
                "spec": spec_schema(),
                "note": note_schema()
            },
            "required": ["character_id", "spec"],
            "additionalProperties": false
        })
    }

    fn requires_confirmation(&self) -> bool {
        true
    }

    fn confirmation_tier(&self) -> ConfirmationTier {
        ConfirmationTier::Compact
    }

    async fn preview(&self, arguments: &Value) -> Result<Option<Value>> {
        let arguments: UpdateArguments = parse(arguments)?;
        arguments.spec.validate()?;
        crate::characters::validate_note("note", arguments.note.as_deref())?;
        let service = service(&self.0);
        let character = service.get_character(&arguments.character_id).await?;
        let latest = service.latest_spec_version(&arguments.character_id).await?;
        let latest_number = latest.as_ref().map(|version| version.version);
        if latest_number != arguments.based_on {
            return Err(HarnessError::CharacterSpecConflict {
                character_id: arguments.character_id,
                based_on: arguments.based_on,
                latest: latest_number,
            });
        }
        let diff = diff::spec_diff(
            latest.as_ref().map(|version| &version.spec),
            &arguments.spec,
        );
        if diff.unchanged {
            return Err(HarnessError::InvalidCharacterRequest(format!(
                "The new spec is identical to version {}; nothing would change, so no version is proposed.",
                latest_number.unwrap_or_default()
            )));
        }
        let new_version = latest_number.unwrap_or(0) + 1;
        let basis = latest_number.map_or_else(String::new, |version| {
            format!(", based on version {version}")
        });
        Ok(Some(json!({
            "headline": format!(
                "Add version {new_version} of '{}'{basis} ({})",
                character.name, diff.summary
            ),
            "undoable": false,
            "character_id": character.id,
            "character_name": character.name,
            "based_on": arguments.based_on,
            "latest": latest_number,
            "new_version": new_version,
            "note": arguments.note,
            "diff": diff.value
        })))
    }

    async fn invoke(&self, context: ToolContext, arguments: Value) -> Result<Value> {
        let key = key(&context, self.name())?;
        let arguments: UpdateArguments = parse(&arguments)?;
        let written = service(&self.0)
            .create_spec_version_written(
                &arguments.character_id,
                NewSpecVersion {
                    based_on: arguments.based_on,
                    spec: arguments.spec,
                    note: arguments.note,
                },
                Some(&key),
            )
            .await?;
        let version = written.record;
        Ok(json!({
            "character_id": version.character_id,
            "version": version.version,
            "based_on": version.based_on,
            "created_at": version.created_at,
            "note": version.note,
            "replayed": written.replayed
        }))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecideArguments {
    character_id: String,
    output_id: String,
    spec_version: u32,
    decision: Decision,
    #[serde(default)]
    clears: Option<Decision>,
    #[serde(default)]
    note: Option<String>,
}

impl DecideArguments {
    /// The kind of decision an undo clears. An undo names it, so the reviewed
    /// arguments, and the transaction that writes the undo, bind the kind as
    /// well as the spec version of the decision the user saw.
    fn undone(&self) -> Result<Option<Decision>> {
        match (self.decision, self.clears) {
            (Decision::Cleared, Some(Decision::Approved | Decision::Rejected)) => Ok(self.clears),
            (Decision::Cleared, _) => Err(HarnessError::InvalidToolArguments(
                "an undo must name the decision it clears: set clears to 'approved' or 'rejected', matching the current decision, and spec_version to its version. Nothing was done.".into(),
            )),
            (_, None) => Ok(None),
            (_, Some(_)) => Err(HarnessError::InvalidToolArguments(
                "clears applies only to a cleared decision. Nothing was done.".into(),
            )),
        }
    }
}

struct DecideOutputTool(Arc<Harness>);

#[async_trait]
impl AssistantTool for DecideOutputTool {
    fn name(&self) -> &str {
        "decide_output"
    }

    fn description(&self) -> &str {
        "Propose recording the user's decision about one output of a character: approved or rejected against one exact spec version, or cleared to undo the current decision (required with cleared: clears must name its kind, approved or rejected, and spec_version its version; anything else is refused and the error names the current decision). Decisions are append-only, so an undo is a new cleared record. Compact confirmation: the preview names the current decision it would replace or clear, and the user confirms with one tap. Only the user decides; a model review is an opinion, never an approval."
    }

    fn json_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "character_id": {"type": "string", "minLength": 1},
                "output_id": {"type": "string", "minLength": 1},
                "spec_version": {"type": "integer", "minimum": 1},
                "decision": {"type": "string", "enum": ["approved", "rejected", "cleared"]},
                "clears": {"type": "string", "enum": ["approved", "rejected"]},
                "note": note_schema()
            },
            "required": ["character_id", "output_id", "spec_version", "decision"],
            "additionalProperties": false
        })
    }

    fn requires_confirmation(&self) -> bool {
        true
    }

    fn confirmation_tier(&self) -> ConfirmationTier {
        ConfirmationTier::Compact
    }

    async fn preview(&self, arguments: &Value) -> Result<Option<Value>> {
        let arguments: DecideArguments = parse(arguments)?;
        let clears = arguments.undone()?;
        crate::characters::validate_output_id(&arguments.output_id)?;
        crate::characters::validate_note("note", arguments.note.as_deref())?;
        let service = service(&self.0);
        let character = service.get_character(&arguments.character_id).await?;
        service
            .get_spec_version(&arguments.character_id, arguments.spec_version)
            .await?;
        let output = self
            .0
            .repository()
            .as_async()
            .output(&arguments.output_id)
            .await?;
        let run = self.0.get_run(&output.output.run_id)?;
        if let Some(link) = run
            .character
            .as_ref()
            .filter(|link| link.id != arguments.character_id)
        {
            return Err(HarnessError::InvalidCharacterRequest(format!(
                "Output '{}' was generated for character '{}', not '{}'; nothing would be written.",
                arguments.output_id, link.id, arguments.character_id
            )));
        }
        let current = service
            .current_state(&arguments.character_id, &arguments.output_id)
            .await?;
        let (headline, resulting) = match (arguments.decision, &current) {
            (Decision::Cleared, None) => {
                return Err(HarnessError::CharacterConflict(format!(
                    "Output '{}' has no current decision for character '{}' to clear; nothing would be written.",
                    arguments.output_id, arguments.character_id
                )))
            }
            (Decision::Cleared, Some(current))
                if Some(current.decision) != clears
                    || current.spec_version != arguments.spec_version =>
            {
                return Err(HarnessError::CharacterConflict(format!(
                    "The current decision on output '{}' is {} against spec version {}, not {} against spec version {}; an undo must name the decision it clears. Nothing would be written.",
                    arguments.output_id,
                    current.decision.as_str(),
                    current.spec_version,
                    clears.map_or("none", Decision::as_str),
                    arguments.spec_version
                )))
            }
            (Decision::Cleared, Some(current)) => (
                format!(
                    "Undo the {} decision (spec version {}) on output {} of '{}'",
                    current.decision.as_str(),
                    current.spec_version,
                    arguments.output_id,
                    character.name
                ),
                Value::Null,
            ),
            (decision, current) => {
                if run.status != RunStatus::Completed {
                    return Err(HarnessError::InvalidCharacterRequest(format!(
                        "Output '{}' belongs to a run that is {}; only outputs of completed runs can be approved or rejected.",
                        arguments.output_id,
                        run.status.as_str()
                    )));
                }
                if current.as_ref().is_some_and(|current| {
                    current.decision == decision && current.spec_version == arguments.spec_version
                }) {
                    return Err(HarnessError::CharacterConflict(format!(
                        "Output '{}' is already {} against spec version {}; nothing would change.",
                        arguments.output_id,
                        decision.as_str(),
                        arguments.spec_version
                    )));
                }
                (
                    format!(
                        "Mark output {} of '{}' {} against spec version {}",
                        arguments.output_id,
                        character.name,
                        decision.as_str(),
                        arguments.spec_version
                    ),
                    json!({"decision": decision, "spec_version": arguments.spec_version}),
                )
            }
        };
        Ok(Some(json!({
            "headline": headline,
            "undoable": arguments.decision != Decision::Cleared,
            "character_id": character.id,
            "character_name": character.name,
            "output": {
                "output_id": output.id,
                "run_id": output.output.run_id,
                "workflow_id": output.workflow_id,
                "kind": output.output.kind
            },
            "decision": arguments.decision,
            "spec_version": arguments.spec_version,
            "latest_spec_version": character.latest_spec_version,
            "note": arguments.note,
            "current_decision": current.as_ref().map(|current| json!({
                "decision": current.decision,
                "spec_version": current.spec_version,
                "note": current.note,
                "decided_at": current.decided_at
            })),
            "resulting_state": resulting
        })))
    }

    async fn invoke(&self, context: ToolContext, arguments: Value) -> Result<Value> {
        let key = key(&context, self.name())?;
        let arguments: DecideArguments = parse(&arguments)?;
        let clears = arguments.undone()?;
        let character_id = arguments.character_id;
        let request = NewDecision {
            output_id: arguments.output_id,
            spec_version: arguments.spec_version,
            decision: arguments.decision,
            note: arguments.note,
        };
        let service = service(&self.0);
        let written = match clears {
            Some(clears) => {
                service
                    .record_exact_decision_written(&character_id, request, clears, Some(&key))
                    .await?
            }
            None => {
                service
                    .record_decision_written(&character_id, request, Some(&key))
                    .await?
            }
        };
        let decision = written.record;
        Ok(json!({
            "decision_id": decision.id,
            "character_id": decision.character_id,
            "output_id": decision.output_id,
            "spec_version": decision.spec_version,
            "decision": decision.decision,
            "note": decision.note,
            "decided_at": decision.decided_at,
            "replayed": written.replayed
        }))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AttachArguments {
    character_id: String,
    upload_id: String,
    role: ReferenceRole,
    #[serde(default)]
    note: Option<String>,
}

struct AttachReferenceTool(Arc<Harness>);

#[async_trait]
impl AssistantTool for AttachReferenceTool {
    fn name(&self) -> &str {
        "attach_reference"
    }

    fn description(&self) -> &str {
        "Propose attaching an image the user attached to a message in this conversation to a character as a sketch, reference or mask. upload_id must be one the user attached here; you never choose an image, and any other ID is refused before the user sees a card. Compact confirmation: the user confirms the preview with one tap."
    }

    fn json_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "character_id": {"type": "string", "minLength": 1},
                "upload_id": {"type": "string", "minLength": 1, "maxLength": 128},
                "role": {"type": "string", "enum": ["sketch", "reference", "mask"]},
                "note": note_schema()
            },
            "required": ["character_id", "upload_id", "role"],
            "additionalProperties": false
        })
    }

    fn requires_confirmation(&self) -> bool {
        true
    }

    fn confirmation_tier(&self) -> ConfirmationTier {
        ConfirmationTier::Compact
    }

    async fn referenced_uploads(&self, arguments: &Value) -> Result<Vec<String>> {
        Ok(vec![parse::<AttachArguments>(arguments)?.upload_id])
    }

    async fn preview(&self, arguments: &Value) -> Result<Option<Value>> {
        let arguments: AttachArguments = parse(arguments)?;
        crate::characters::validate_note("note", arguments.note.as_deref())?;
        let service = service(&self.0);
        let character = service.get_character(&arguments.character_id).await?;
        let upload = self
            .0
            .uploads()
            .metadata(&arguments.upload_id)
            .await?
            .ok_or_else(|| HarnessError::CharacterUploadNotFound {
                upload_id: arguments.upload_id.clone(),
            })?;
        self.0.uploads().verify(&upload).await.map_err(|error| {
            HarnessError::InvalidCharacterRequest(format!(
                "Upload '{}' cannot be read from the upload store ({error}); nothing would be attached. Ask the user to attach the image again.",
                arguments.upload_id
            ))
        })?;
        let active = service
            .list_references(
                &arguments.character_id,
                ReferenceListQuery {
                    include_removed: false,
                    limit: Some(MAX_ACTIVE_REFERENCES),
                    cursor: None,
                },
            )
            .await?
            .references;
        if active.len() >= MAX_ACTIVE_REFERENCES {
            return Err(HarnessError::InvalidCharacterRequest(format!(
                "A character may hold at most {MAX_ACTIVE_REFERENCES} active references; remove one first."
            )));
        }
        let same_upload: Vec<_> = active
            .iter()
            .filter(|reference| reference.upload_id == arguments.upload_id)
            .collect();
        if let Some(duplicate) = same_upload
            .iter()
            .find(|reference| reference.role == arguments.role)
        {
            return Err(HarnessError::CharacterConflict(format!(
                "This upload is already attached to '{}' as a {} (reference {}); nothing would change.",
                character.name,
                arguments.role.as_str(),
                duplicate.id
            )));
        }
        Ok(Some(json!({
            "headline": format!(
                "Attach the user's {} image to '{}' as a {}",
                upload.media_type, character.name, arguments.role.as_str()
            ),
            "undoable": true,
            "character_id": character.id,
            "character_name": character.name,
            "upload": {
                "upload_id": upload.upload_id,
                "media_type": upload.media_type,
                "byte_size": upload.byte_size
            },
            "role": arguments.role,
            "note": arguments.note,
            "active_references": active.len(),
            "max_active_references": MAX_ACTIVE_REFERENCES,
            "also_attached_as": same_upload.iter().map(|reference| reference.role).collect::<Vec<_>>()
        })))
    }

    async fn invoke(&self, context: ToolContext, arguments: Value) -> Result<Value> {
        let key = key(&context, self.name())?;
        let arguments: AttachArguments = parse(&arguments)?;
        let written = service(&self.0)
            .add_reference_written(
                &arguments.character_id,
                NewReference {
                    upload_id: arguments.upload_id,
                    role: arguments.role,
                    note: arguments.note,
                },
                Some(&key),
            )
            .await?;
        let reference = written.record;
        Ok(json!({
            "reference_id": reference.id,
            "character_id": reference.character_id,
            "upload_id": reference.upload_id,
            "role": reference.role,
            "note": reference.note,
            "added_at": reference.added_at,
            "replayed": written.replayed
        }))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoveArguments {
    character_id: String,
    reference_id: String,
}

struct RemoveReferenceTool(Arc<Harness>);

#[async_trait]
impl AssistantTool for RemoveReferenceTool {
    fn name(&self) -> &str {
        "remove_reference"
    }

    fn description(&self) -> &str {
        "Propose removing one active reference image from a character, by the reference_id that get_character lists. The removal is soft: the reference stays in the history. Compact confirmation: the user confirms the preview with one tap."
    }

    fn json_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "character_id": {"type": "string", "minLength": 1},
                "reference_id": {"type": "string", "minLength": 1, "maxLength": 128}
            },
            "required": ["character_id", "reference_id"],
            "additionalProperties": false
        })
    }

    fn requires_confirmation(&self) -> bool {
        true
    }

    fn confirmation_tier(&self) -> ConfirmationTier {
        ConfirmationTier::Compact
    }

    async fn preview(&self, arguments: &Value) -> Result<Option<Value>> {
        let arguments: RemoveArguments = parse(arguments)?;
        let service = service(&self.0);
        let character = service.get_character(&arguments.character_id).await?;
        let mut cursor = None;
        for _ in 0..REFERENCE_PAGES {
            let page = service
                .list_references(
                    &arguments.character_id,
                    ReferenceListQuery {
                        include_removed: true,
                        limit: Some(200),
                        cursor: cursor.take(),
                    },
                )
                .await?;
            if let Some(reference) = page
                .references
                .into_iter()
                .find(|reference| reference.id == arguments.reference_id)
            {
                if let Some(removed_at) = reference.removed_at {
                    return Err(HarnessError::CharacterConflict(format!(
                        "Reference '{}' was already removed at {removed_at}; nothing would change.",
                        reference.id
                    )));
                }
                return Ok(Some(json!({
                    "headline": format!(
                        "Remove the {} reference from '{}'",
                        reference.role.as_str(), character.name
                    ),
                    "undoable": false,
                    "character_id": character.id,
                    "character_name": character.name,
                    "reference": {
                        "reference_id": reference.id,
                        "upload_id": reference.upload_id,
                        "role": reference.role,
                        "note": reference.note,
                        "added_at": reference.added_at
                    },
                    "effect": "The reference is marked removed; its history is kept."
                })));
            }
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        Err(HarnessError::CharacterReferenceNotFound {
            character_id: arguments.character_id,
            reference_id: arguments.reference_id,
        })
    }

    async fn invoke(&self, context: ToolContext, arguments: Value) -> Result<Value> {
        let key = key(&context, self.name())?;
        let arguments: RemoveArguments = parse(&arguments)?;
        let written = service(&self.0)
            .remove_reference_written(&arguments.character_id, &arguments.reference_id, Some(&key))
            .await?;
        let reference = written.record;
        Ok(json!({
            "reference_id": reference.id,
            "character_id": reference.character_id,
            "removed_at": reference.removed_at,
            "replayed": written.replayed
        }))
    }
}
