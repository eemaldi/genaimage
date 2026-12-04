use std::path::PathBuf;

use thiserror::Error;

pub type Result<T> = std::result::Result<T, HarnessError>;

#[derive(Debug, Error)]
pub enum HarnessError {
    #[error("configuration error: {0}")]
    Configuration(String),
    /// The model's context window cannot hold a request, or its setting is
    /// unusable. The text names the fix and holds no secret, so a client may show
    /// it verbatim.
    #[error("{0}")]
    ContextWindow(String),
    #[error("configuration error: {key}='{value}': {reason}")]
    InvalidSetting {
        key: String,
        value: String,
        reason: String,
    },
    #[error("{0}")]
    SettingsConflict(&'static str),
    #[error("{reason}")]
    SettingsDatabaseConflict {
        key: &'static str,
        reason: &'static str,
    },
    #[error("workflow validation failed: {0}")]
    Workflow(String),
    #[error("workflow pack invalid: {0}")]
    Pack(String),
    /// Several manifests claim one workflow ID; none of them can be resolved.
    #[error("{0}")]
    WorkflowAmbiguous(String),
    #[error("The workflow changed since you reviewed it.")]
    WorkflowChanged,
    /// No installed workflow has this ID. `installed` is the sorted list of IDs
    /// that resolve now, or `None` when discovery failed and the list could not
    /// be read. The message holds no secret, so a client may show it verbatim.
    #[error("{}", workflow_not_found_message(id, installed.as_deref()))]
    WorkflowNotFound {
        id: String,
        installed: Option<Vec<String>>,
    },
    /// A model file a run selects is not in ComfyUI's list. The text names every
    /// parameter and the installed choices, so a client may show it verbatim.
    #[error("{0}")]
    ModelFilesMissing(String),
    #[error("The checkpoint profile changed since it was reviewed.")]
    CheckpointProfileChanged,
    /// A changed copy of a run is pinned to the run's own workflow revision.
    #[error("The workflow changed since run '{run_id}' was submitted, so it cannot be changed and run again as it was. Propose a fresh run from the current workflow instead. Nothing was written.")]
    SourceWorkflowChanged { run_id: String },
    #[error("cannot resolve workflow ID '{id}' unambiguously: workflow directory or entry '{}' could not be inspected ({reason}); fix permissions or repair the path and retry", path.display())]
    WorkflowDiscoveryIncomplete {
        id: String,
        path: PathBuf,
        reason: String,
    },
    #[error("ComfyUI request failed: {0}")]
    ComfyUi(String),
    #[error("{backend} request failed: {message}")]
    Backend { backend: String, message: String },
    #[error("state database error: {0}")]
    Database(String),
    #[error("run '{run_id}' was not found")]
    RunNotFound { run_id: String },
    #[error("batch '{batch_id}' was not found")]
    BatchNotFound { batch_id: String },
    #[error("character '{character_id}' was not found")]
    CharacterNotFound { character_id: String },
    #[error("character '{character_id}' has no spec version {version}")]
    CharacterSpecVersionNotFound { character_id: String, version: u32 },
    #[error("character '{character_id}' has no reference '{reference_id}'")]
    CharacterReferenceNotFound {
        character_id: String,
        reference_id: String,
    },
    #[error("upload '{upload_id}' was not found; upload the image before attaching it")]
    CharacterUploadNotFound { upload_id: String },
    /// Nothing was written. Re-read the character and base the new version on `latest`.
    #[error("{}", spec_conflict_message(character_id, *based_on, *latest))]
    CharacterSpecConflict {
        character_id: String,
        based_on: Option<u32>,
        latest: Option<u32>,
    },
    #[error("{0}")]
    CharacterConflict(String),
    #[error("{0}")]
    InvalidCharacterRequest(String),
    #[error("{0}")]
    InvalidBatchRequest(String),
    #[error("{0}")]
    BatchTooLarge(String),
    #[error("{total} batch items are invalid; nothing was submitted")]
    BatchItemsInvalid {
        total: usize,
        items: Vec<crate::batch::BatchItemIssue>,
    },
    #[error("assistant conversation '{conversation_id}' was not found")]
    ConversationNotFound { conversation_id: String },
    #[error("{0}")]
    InvalidConversationRequest(String),
    #[error("{0}")]
    InvalidPromptAssistRequest(String),
    #[error("prompt assist provider response failed: {0}")]
    PromptAssistProvider(String),
    #[error("{0}")]
    ConversationConflict(String),
    #[error("assistant tool confirmation '{confirmation_id}' was not found in conversation '{conversation_id}'")]
    ToolConfirmationNotFound {
        conversation_id: String,
        confirmation_id: String,
    },
    #[error("{0}")]
    ToolConfirmationConflict(String),
    #[error("{detail}")]
    ToolConfirmationPreviewMismatch {
        detail: String,
        preview: Option<serde_json::Value>,
        preview_token: Option<String>,
        conflict: bool,
    },
    #[error("{0}")]
    InvalidToolArguments(String),
    #[error("assistant not configured: {0}")]
    AssistantNotConfigured(String),
    #[error("this idempotency key already belongs to a different request")]
    IdempotencyConflict,
    #[error("{0}")]
    RerunMismatch(&'static str),
    #[error("The source run has no submission-time workflow manifest fingerprint.")]
    RerunMissingManifest,
    #[error("The workflow references a ComfyUI-side file that GenAImage cannot verify (node '{node}', input '{input}').")]
    RerunUnverifiedMedia { node: String, input: &'static str },
    #[error("the server is shutting down")]
    ShuttingDown,
    #[error("the cancellation request was not sent: {0}")]
    CancellationNotSent(String),
    #[error("the backend rejected the cancellation request: {0}")]
    CancellationRejected(String),
    #[error("the cancellation outcome is unknown: {0}")]
    CancellationUnknown(String),
    #[error("{0}")]
    UnsupportedOperation(String),
    #[error("{0}")]
    InvalidRunRequest(String),
    #[error(transparent)]
    UploadStorage(#[from] crate::uploads::UploadError),
    #[error("{0}")]
    RunConflict(String),
    #[error("Output was not found.")]
    OutputNotFound,
    #[error("vision review unavailable: {reason}")]
    VisionReviewUnavailable { reason: String },
    #[error("vision review input is invalid: {0}")]
    VisionReviewInput(String),
    #[error("spec review has nothing to review: the spec has no mandatory or flexible elements")]
    SpecReviewNothingToReview,
    #[error("vision review image is {byte_size} bytes; the limit is {limit} bytes")]
    VisionReviewImageTooLarge { byte_size: u64, limit: u64 },
    #[error("vision review unsupported image: {0}")]
    VisionReviewUnsupportedImage(String),
    #[error("vision model returned invalid JSON: {0}")]
    VisionReviewResponse(String),
    #[error("No completed manifest is recorded for this run.")]
    ManifestNotFound,
    #[error("{0}")]
    InvalidMediaRequest(&'static str),
    #[error("The stored media does not match its provenance.")]
    MediaIntegrity,
    #[error(
        "The output could not be decoded as a supported image within the thumbnail limits: {0}"
    )]
    ThumbnailDecode(#[source] image::ImageError),
    #[error("path '{path}' is not valid: {reason}")]
    InvalidPath { path: PathBuf, reason: String },
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("TOML error: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("URL error: {0}")]
    Url(#[from] url::ParseError),
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

fn spec_conflict_message(character_id: &str, based_on: Option<u32>, latest: Option<u32>) -> String {
    let describe = |version: Option<u32>| {
        version.map_or_else(
            || "no version".to_owned(),
            |version| format!("version {version}"),
        )
    };
    format!(
        "The new spec of character '{character_id}' is based on {}, but its latest is {}; nothing was written. Review the latest version and base the new one on it.",
        describe(based_on),
        describe(latest)
    )
}

const MAX_LISTED_WORKFLOW_IDS: usize = 25;

fn workflow_not_found_message(id: &str, installed: Option<&[String]>) -> String {
    let Some(installed) = installed else {
        return format!("Workflow '{id}' was not found, and the list of installed workflows could not be read. Check the workflow directory diagnostics.");
    };
    let listed = installed
        .iter()
        .take(MAX_LISTED_WORKFLOW_IDS)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    let more = installed.len().saturating_sub(MAX_LISTED_WORKFLOW_IDS);
    match (installed.is_empty(), more) {
        (true, _) => format!("Workflow '{id}' was not found: no workflows are installed."),
        (false, 0) => {
            format!("Workflow '{id}' was not found. Installed workflow IDs: {listed}.")
        }
        (false, more) => format!(
            "Workflow '{id}' was not found. Installed workflow IDs: {listed} and {more} more (list_workflows shows all)."
        ),
    }
}

#[cfg(test)]
mod workflow_not_found_tests {
    use super::*;

    fn message(installed: Option<Vec<String>>) -> String {
        HarnessError::WorkflowNotFound {
            id: "x".into(),
            installed,
        }
        .to_string()
    }

    #[test]
    fn lists_ids_and_bounds_the_list() {
        let many: Vec<String> = (0..30).map(|n| format!("w{n:02}")).collect();
        let text = message(Some(many));
        assert!(text.contains("w00") && text.contains("w24") && !text.contains("w25"));
        assert!(text.contains("and 5 more"));
        assert!(message(Some(vec!["a".into(), "b".into()])).contains("IDs: a, b."));
    }

    #[test]
    fn an_unreadable_list_is_not_reported_as_empty() {
        assert!(message(None).contains("could not be read"));
        assert!(!message(None).contains("no workflows are installed"));
        assert!(message(Some(Vec::new())).contains("no workflows are installed"));
    }
}
