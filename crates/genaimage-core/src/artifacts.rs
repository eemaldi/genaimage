use std::{
    fs,
    path::{Path, PathBuf},
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{
    characters::CharacterLink,
    image_backend::{HistorySnapshot, ImageBackend},
    persistence::{AsyncRunRepository, OutputRecord, RunRecord},
    workflow::BoundWorkflow,
    HarnessError, Result,
};

pub(crate) const RUN_MANIFEST_VERSION: u32 = 1;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct InputFileRecord {
    pub parameter: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upload_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_filename: Option<String>,
    pub sha256: String,
    pub byte_size: u64,
    pub uploaded_name: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RunManifest {
    pub schema_version: u32,
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rerun_of: Option<String>,
    /// The run this one was proposed from with changes, not an identical re-run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub derived_from: Option<String>,
    /// The character spec version the run was submitted against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub character: Option<CharacterLink>,
    pub prompt_id: String,
    pub client_id: String,
    pub workflow: WorkflowManifestRecord,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_workflow_sha256: Option<String>,
    pub preset: Option<String>,
    /// The checkpoint profile the run was submitted with, if one was named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint_profile: Option<String>,
    /// The revision of that profile entry when the run was submitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint_profile_revision: Option<String>,
    pub parameters: Value,
    pub comfyui_base_url: String,
    pub source_inputs: Vec<InputFileRecord>,
    pub outputs: Vec<OutputRecord>,
    pub created_at: DateTime<Utc>,
    pub completed_at: DateTime<Utc>,
    pub comfyui_history: Value,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct WorkflowManifestRecord {
    pub id: String,
    pub version: String,
    pub sha256: String,
    pub manifest_sha256: String,
    pub manifest_path: String,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn initialise_run_files(
    output_dir: &Path,
    bound: &BoundWorkflow,
    loaded: &crate::workflow::LoadedWorkflow,
    preset: Option<&str>,
    checkpoint_profile: Option<(&str, Option<&str>)>,
    parameters: &Value,
    inputs: &[InputFileRecord],
    character: Option<&CharacterLink>,
) -> Result<(String, String)> {
    create_new_atomic(
        &output_dir.join("workflow-manifest.json"),
        &loaded.manifest_bytes,
    )?;
    let resolved_workflow = serde_json::to_vec_pretty(&bound.workflow)?;
    create_new_atomic(
        &output_dir.join("resolved-workflow.json"),
        &resolved_workflow,
    )?;
    // Keys are absent without a profile or link, so unlinked runs keep their checksums.
    let mut preflight = serde_json::json!({
        "schema_version": 1,
        "workflow_manifest_path": loaded.manifest_path.display().to_string(),
        "resolved_workflow_sha256": sha256_hex(&resolved_workflow),
        "preset": preset,
        "parameters": parameters,
        "source_inputs": inputs
    });
    if let Some((profile, revision)) = checkpoint_profile {
        preflight["checkpoint_profile"] = profile.into();
        if let Some(revision) = revision {
            preflight["checkpoint_profile_revision"] = revision.into();
        }
    }
    if let Some(link) = character {
        preflight["character"] = serde_json::json!(link);
    }
    let bytes = serde_json::to_vec_pretty(&preflight)?;
    create_new_atomic(&output_dir.join("preflight.json"), &bytes)?;
    Ok((sha256_hex(&bytes), sha256_hex(&resolved_workflow)))
}

pub(crate) async fn materialise_history(
    client: &dyn ImageBackend,
    repository: &AsyncRunRepository,
    run: &RunRecord,
    workflow_manifest_path: &Path,
    source_inputs: Vec<InputFileRecord>,
    history: &HistorySnapshot,
    deadline: &tokio_util::sync::CancellationToken,
) -> Result<PathBuf> {
    let output_dir = PathBuf::from(&run.output_dir);
    fs::create_dir_all(output_dir.join("outputs"))?;
    let manifest_path = output_dir.join("run-manifest.json");
    if manifest_path.exists() {
        let bytes = fs::read(&manifest_path)?;
        let manifest = serde_json::from_slice::<RunManifest>(&bytes)?;
        if manifest.run_id != run.id {
            return Err(HarnessError::MediaIntegrity);
        }
        index_manifest(repository, run, &bytes, &manifest.workflow.manifest_sha256).await?;
        return Ok(manifest_path);
    }
    let mut output_records = Vec::new();
    for (index, output) in history.outputs.iter().enumerate() {
        let bytes =
            crate::orchestrator::before_deadline(deadline, client.download_output(output)).await?;
        let file_name = output_file_name(index, output.kind.as_str(), output.filename.as_str());
        let target = output_dir.join("outputs").join(file_name);
        if target.exists() {
            let existing = fs::read(&target)?;
            if existing != bytes {
                return Err(HarnessError::InvalidPath {
                    path: target,
                    reason: "refusing to overwrite an existing run output".to_owned(),
                });
            }
        } else {
            write_atomic_new(&target, &bytes)?;
        }
        let record = OutputRecord {
            run_id: run.id.clone(),
            node_id: output.node_id.clone(),
            kind: output.kind.clone(),
            source_filename: output.filename.clone(),
            source_subfolder: output.subfolder.clone(),
            source_type: output.output_type.clone(),
            local_path: target.display().to_string(),
            sha256: sha256_hex(&bytes),
            byte_size: bytes.len() as u64,
            created_at: Utc::now(),
        };
        repository.record_output(&record).await?;
        output_records.push(record);
    }

    let completed_at = Utc::now();
    let manifest = RunManifest {
        schema_version: RUN_MANIFEST_VERSION,
        run_id: run.id.clone(),
        rerun_of: run.rerun_of.clone(),
        derived_from: run.derived_from.clone(),
        character: run.character.clone(),
        prompt_id: run.prompt_id.clone(),
        client_id: run.client_id.clone(),
        workflow: WorkflowManifestRecord {
            id: run.workflow_id.clone(),
            version: run.workflow_version.clone(),
            sha256: run.workflow_sha256.clone(),
            manifest_sha256: match &run.workflow_manifest_sha256 {
                Some(hash) => hash.clone(),
                None => sha256_hex(&fs::read(output_dir.join("workflow-manifest.json"))?),
            },
            manifest_path: workflow_manifest_path.display().to_string(),
        },
        resolved_workflow_sha256: run.resolved_workflow_sha256.clone(),
        preset: read_preflight_field(&output_dir, "preset")?
            .and_then(|value| value.as_str().map(str::to_owned)),
        checkpoint_profile: read_preflight_field(&output_dir, "checkpoint_profile")?
            .and_then(|value| value.as_str().map(str::to_owned)),
        checkpoint_profile_revision: read_preflight_field(
            &output_dir,
            "checkpoint_profile_revision",
        )?
        .and_then(|value| value.as_str().map(str::to_owned)),
        parameters: run.parameters.clone(),
        comfyui_base_url: client.base_url().to_owned(),
        source_inputs,
        outputs: output_records,
        created_at: run.created_at,
        completed_at,
        comfyui_history: history.raw.clone(),
    };
    let bytes = serde_json::to_vec_pretty(&manifest)?;
    create_new_or_equal(&manifest_path, &bytes)?;
    index_manifest(repository, run, &bytes, &manifest.workflow.manifest_sha256).await?;
    Ok(manifest_path)
}

async fn index_manifest(
    repository: &AsyncRunRepository,
    run: &RunRecord,
    bytes: &[u8],
    workflow_checksum: &str,
) -> Result<()> {
    let workflow = fs::read(Path::new(&run.output_dir).join("workflow-manifest.json"))?;
    if sha256_hex(&workflow) != workflow_checksum {
        return Err(HarnessError::MediaIntegrity);
    }
    #[derive(Deserialize)]
    struct ArchivedTags {
        tags: Option<Vec<String>>,
    }
    let workflow: ArchivedTags = serde_json::from_slice(&workflow)?;
    repository
        .record_run_media(
            run.id.clone(),
            sha256_hex(bytes),
            workflow.tags.unwrap_or_default(),
        )
        .await
}

pub fn checksum_file(path: &Path) -> Result<InputFileRecord> {
    let bytes = fs::read(path)?;
    Ok(InputFileRecord {
        parameter: String::new(),
        source_path: path.display().to_string(),
        upload_id: None,
        original_filename: None,
        sha256: sha256_hex(&bytes),
        byte_size: bytes.len() as u64,
        uploaded_name: String::new(),
    })
}

fn output_file_name(index: usize, kind: &str, source: &str) -> String {
    let extension = Path::new(source)
        .extension()
        .and_then(|extension| extension.to_str())
        .filter(|extension| extension.chars().all(|ch| ch.is_ascii_alphanumeric()))
        .unwrap_or("bin");
    let safe_kind: String = kind
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    format!("{:03}-{}.{}", index + 1, safe_kind, extension)
}

fn read_preflight_field(output_dir: &Path, field: &str) -> Result<Option<Value>> {
    let value: Value = serde_json::from_slice(&fs::read(output_dir.join("preflight.json"))?)?;
    Ok(value.get(field).cloned())
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

fn create_new_atomic(path: &Path, content: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    if path.exists() {
        return Err(HarnessError::InvalidPath {
            path: path.to_path_buf(),
            reason: "file already exists".to_owned(),
        });
    }
    write_atomic_new(path, content)
}

fn create_new_or_equal(path: &Path, content: &[u8]) -> Result<()> {
    if path.exists() {
        if fs::read(path)? != content {
            return Err(HarnessError::InvalidPath {
                path: path.to_path_buf(),
                reason: "refusing to replace an existing manifest".to_owned(),
            });
        }
        return Ok(());
    }
    write_atomic_new(path, content)
}

fn write_atomic_new(path: &Path, content: &[u8]) -> Result<()> {
    let parent = path.parent().ok_or_else(|| HarnessError::InvalidPath {
        path: path.to_path_buf(),
        reason: "file path has no parent".to_owned(),
    })?;
    fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(
        ".{}.tmp-{}",
        path.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id()
    ));
    fs::write(&temporary, content)?;
    if path.exists() {
        fs::remove_file(&temporary)?;
        return Err(HarnessError::InvalidPath {
            path: path.to_path_buf(),
            reason: "file already exists".to_owned(),
        });
    }
    fs::rename(&temporary, path)?;
    Ok(())
}
