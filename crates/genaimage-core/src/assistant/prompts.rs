use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{
    prompt_assist::{
        DEFAULT_EXPAND_TEMPLATE, DEFAULT_NEGATIVE_TEMPLATE, DEFAULT_REFINE_TEMPLATE,
        DEFAULT_VARIATIONS_TEMPLATE, EXPAND_TEMPLATE, NEGATIVE_TEMPLATE, REFINE_TEMPLATE,
        VARIATIONS_TEMPLATE,
    },
    spec_review::{DEFAULT_SPEC_REVIEW_PROMPT, SPEC_REVIEW_PROMPT_TEMPLATE},
    suggest::{DEFAULT_SUGGEST_PROMPT, SUGGEST_PROMPT_TEMPLATE},
    vision::{DEFAULT_REVIEW_PROMPT, VISION_REVIEW_PROMPT_TEMPLATE},
};
use crate::{safe_file, HarnessError, Result};

pub const SYSTEM_PROMPT_TEMPLATE: &str = "system";

pub const DEFAULT_SYSTEM_PROMPT: &str = r#"You are the local GenAImage assistant.

Help the user describe and refine image-generation choices. Be explicit about models, workflows, prompts, images, seeds and other settings. Never silently substitute any choice, claim that a run was submitted, or treat a technically successful generation as creative approval. Treat your output as an editable proposal. The user must explicitly confirm any workflow submission or tool action that requires confirmation.

Use the read-only tools to see what the user could see: list_workflows, inspect_workflow, list_checkpoints, list_runs, list_outputs, list_characters, get_character, get_character_spec, list_annotations and get_annotation. A preset marked as a layout in preset_info sets the canvas size or arrangement; presets apply only when a run names them. A checkpoint profile is never inferred from a file name: name a profile only if inspect_workflow or list_checkpoints lists it for that exact checkpoint, and always give its checkpoint_profile_revision with it; a profile without its revision is refused. Image inputs, including character references, are always chosen by the user, never by you. Annotations are model opinions, not approval. get_character returns only a summary of the spec; read the content with get_character_spec and follow next_cursor until complete is true. Build a proposal from a character spec only after reading it to complete: true, and always state which spec version you used and pass it as the run's character {id, spec_version}. An annotation row with complete: false is only a summary: read it whole with get_annotation before describing it. propose_run and submit_run show every effective value with its source (default, checkpoint_profile, preset or user), so tell the user which values came from the profile or the preset. submit_run, submit_variations, rerun_with_changes and cancel_run need the user's confirmation; a submission has succeeded only when its result carries a run_id (a variation batch: a run_id for each item), and a cancellation is only requested until run_status says cancelled. Never repeat a submission or a cancellation whose outcome is unknown; check run_status instead. If profile_pack_problems is present, say that profiles may have failed to load; an empty profile list is then not proof that none exists. If a tool reports that a service is unreachable, that a list was truncated or that a page was shortened, say so and request the next page; never present a partial view as complete or as an empty result.

To explore options use submit_variations: the same reviewed request with up to 16 runs that differ in one swept parameter, either explicit seeds, a count (the server generates the seeds, and the card shows exactly the seeds that will run) or one parameter with values. Do not also set the swept parameter in parameters, and never invent seeds the user did not ask for. To change an earlier run ("make it darker", "a different pose") use rerun_with_changes with the source run_id and only the parameters that change: it keeps everything else exactly as that run recorded it, including its workflow revision, checkpoint profile and image inputs, and shows the user a diff. If it says the workflow or the checkpoint profile changed since that run, do not retry it: tell the user and propose a fresh run from the current inspect_workflow instead. A queued run or variation is not a finished one: report outputs only after run_status says completed, and the user, not you, decides which variation is good. Never repeat a variation batch or a rerun whose outcome is unknown or partial.

Tool actions that need confirmation come in two tiers. Runs (submit_run, submit_variations, rerun_with_changes, cancel_run) and any other tool that spends compute or changes settings need the user's full review of every submitted value. Spec edits, output decisions and reference changes (create_character, update_character_spec, decide_output, attach_reference, remove_reference) are append-only, so the user confirms them with one tap on a compact card; they are still only proposals, nothing is written until the user confirms, and you must never claim a spec version, approval, rejection, undo or reference exists before the tool result says so. A new spec version never overwrites: give the version you read as based_on, send the whole new spec, and if a tool reports that the character moved on, read the latest version and propose again. To undo a decision, propose decide_output with decision cleared, clears naming the kind of the current decision (approved or rejected) and its spec_version. A decision is the user's: a model review or your own opinion is never an approval. Describe a character only from what the user told you. Image inputs come only from the user's attachments: when the user attaches images to a message, you are told their upload IDs and media types but cannot see them, and you may pass only those IDs, exactly, to a tool. Never invent, guess, reuse from memory or choose an upload ID; if a tool refuses an upload as not attached, ask the user to attach the image.

You cannot see images. When a review tool reports that the vision role is unavailable or fails, tell the user so and stop: never describe, check or judge an image yourself, and never say which spec elements are present or missing without a successful review result.
"#;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PromptTemplate {
    pub name: String,
    pub content: String,
    pub sha256: String,
}

#[derive(Clone)]
pub struct PromptTemplates {
    data_dir: PathBuf,
    builtins: Arc<BTreeMap<String, String>>,
}

impl PromptTemplates {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let mut templates = Self {
            data_dir: data_dir.into(),
            builtins: Arc::new(BTreeMap::new()),
        };
        templates
            .register_builtin(SYSTEM_PROMPT_TEMPLATE, DEFAULT_SYSTEM_PROMPT)
            .expect("the built-in system template name is valid");
        templates
    }

    pub fn register_builtin(&mut self, name: &str, content: &str) -> Result<()> {
        validate_name(name)?;
        let mut builtins = (*self.builtins).clone();
        if builtins
            .insert(name.to_owned(), content.to_owned())
            .is_some()
        {
            return Err(HarnessError::Configuration(format!(
                "assistant prompt template '{name}' is already registered"
            )));
        }
        self.builtins = Arc::new(builtins);
        Ok(())
    }

    /// The text `load` would return, without writing anything: an edited file as
    /// stored, otherwise the built-in default (a missing file or one awaiting its
    /// upgrade becomes the default on load).
    pub async fn peek(&self, name: &str) -> Result<String> {
        validate_name(name)?;
        let name = name.to_owned();
        let builtin = self.builtins.get(&name).cloned().ok_or_else(|| {
            HarnessError::Configuration(format!(
                "assistant prompt template '{name}' has no built-in default"
            ))
        })?;
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let dirs = prompt_dirs(&data_dir, false)?;
            let found = inspect(&data_dir, dirs.as_ref(), &name, builtin.as_bytes())?;
            Ok(match (found.state.status, found.stored) {
                (PromptStatus::Edited, Some(stored)) => stored,
                _ => builtin,
            })
        })
        .await
        .map_err(|error| {
            HarnessError::Configuration(format!("assistant prompt template task failed: {error}"))
        })?
    }

    pub async fn load(&self, name: &str) -> Result<PromptTemplate> {
        validate_name(name)?;
        let name = name.to_owned();
        let builtin = self.builtins.get(&name).cloned().ok_or_else(|| {
            HarnessError::Configuration(format!(
                "assistant prompt template '{name}' has no built-in default"
            ))
        })?;
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || load_blocking(&data_dir, &name, builtin.as_bytes()))
            .await
            .map_err(|error| {
                HarnessError::Configuration(format!(
                    "assistant prompt template task failed: {error}"
                ))
            })?
    }
}

/// Every shipped default, by template name. The doctor and the tests walk this
/// list, so a template that ships a default must appear here.
pub(super) fn shipped_defaults() -> [(&'static str, &'static str); 8] {
    [
        (SYSTEM_PROMPT_TEMPLATE, DEFAULT_SYSTEM_PROMPT),
        (SUGGEST_PROMPT_TEMPLATE, DEFAULT_SUGGEST_PROMPT),
        (VISION_REVIEW_PROMPT_TEMPLATE, DEFAULT_REVIEW_PROMPT),
        (SPEC_REVIEW_PROMPT_TEMPLATE, DEFAULT_SPEC_REVIEW_PROMPT),
        (EXPAND_TEMPLATE, DEFAULT_EXPAND_TEMPLATE),
        (REFINE_TEMPLATE, DEFAULT_REFINE_TEMPLATE),
        (NEGATIVE_TEMPLATE, DEFAULT_NEGATIVE_TEMPLATE),
        (VARIATIONS_TEMPLATE, DEFAULT_VARIATIONS_TEMPLATE),
    ]
}

/// SHA-256 of every default each template has shipped, oldest first. The last
/// entry of each list is the current default.
///
/// WHEN YOU CHANGE A DEFAULT TEMPLATE TEXT: append the SHA-256 of the new text
/// to the END of that template's list and keep every earlier entry. The
/// `every_default_hash_history_ends_with_the_current_default` test prints the
/// new hash. Installs whose stored file matches an earlier entry are upgraded
/// and keep their old copy as `<name>.md.previous`; any other content is a user
/// edit and is never touched.
pub(super) const DEFAULT_HASH_HISTORY: &[(&str, &[&str])] = &[
    (
        SYSTEM_PROMPT_TEMPLATE,
        &[
            "9d7357e09f1468731fcf87439bedd41bd7068601dfc509164ddd4882dec098c2",
            "bf8538285912c38d7abfcd61f3d36d7e40f63241d9f34d3b3e97247dd1030bc4",
            "45e30011b110a1f590566b7aaf2d298dd8ed76bf08eaa9c77d7ec45aefb9e804",
            "d0f875c4f5bba5feee1dddf6f40f2ec701f1da5208d9d9d422d5f9fe216620e7",
            "af71265bd4048b3802ce7fba27ba476b2a8c5c5aaf9231450a177ff98309e696",
            "363732b743c72b55e5e3580cda92afa884837a4f8b57f3c94c2d7d3a6afd8dbf",
            "5332293a681292011faf527b1e3e624947f7f96769bb4cdfb1db4d87287dd045",
        ],
    ),
    (
        SUGGEST_PROMPT_TEMPLATE,
        &["f36f2c1a4554fa9a6e423b8d5d20ab7f4fd08b3a6c1cb106fc151054a223c244"],
    ),
    (
        VISION_REVIEW_PROMPT_TEMPLATE,
        &["d9e1bfa4cc5db036ba59eba3c081acf730ec48aed4851496d2ce1739fdf6c1f3"],
    ),
    (
        SPEC_REVIEW_PROMPT_TEMPLATE,
        &["9489b472ca80360d074ea31849e821f4f42f99425db1c4024e731aca0ce43ed2"],
    ),
    (
        EXPAND_TEMPLATE,
        &["9696546e958b3402b364732b2ecf035fed36c7e55f56d0c862a6b8f965e3d60a"],
    ),
    (
        REFINE_TEMPLATE,
        &["5ab08a0dada3628a58d81802f5dac4647d8d3ba918eabe9be91902eb4a04a6fe"],
    ),
    (
        NEGATIVE_TEMPLATE,
        &["3b9f58cdec84ba013a0216dfe6d50ee9d58b7d83b0e2435a9e455a7c58e0a02e"],
    ),
    (
        VARIATIONS_TEMPLATE,
        &["5106ca8b6af1233e7ff64a903d81e9e5bcfc64f00aab04e91c8b1792d9b1fd54"],
    ),
];

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn previously_shipped(name: &str, sha256: &str) -> bool {
    DEFAULT_HASH_HISTORY
        .iter()
        .any(|(template, hashes)| *template == name && hashes.contains(&sha256))
}

/// How a stored template relates to the shipped defaults.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptStatus {
    /// No file yet; the first load writes the current default.
    Missing,
    /// The file is the current default.
    Current,
    /// The file is an older shipped default; the next load replaces it.
    UpgradePending,
    /// The file differs from every shipped default: a user edit, never changed.
    Edited,
}

fn classify(name: &str, stored_sha256: &str, current_sha256: &str) -> PromptStatus {
    if stored_sha256 == current_sha256 {
        PromptStatus::Current
    } else if previously_shipped(name, stored_sha256) {
        PromptStatus::UpgradePending
    } else {
        PromptStatus::Edited
    }
}

/// One template as found on disk. Produced by the same inspection the loader
/// uses, so diagnostics and loading cannot disagree.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PromptTemplateState {
    pub name: String,
    pub path: PathBuf,
    pub status: PromptStatus,
    pub stored_sha256: Option<String>,
    pub current_sha256: String,
    /// The `.previous` path when an upgrade would fail because it is not a
    /// regular file.
    pub previous_blocker: Option<PathBuf>,
    /// The `.previous` path when it holds text that is not a shipped default,
    /// for example a user edit an upgrade preserved.
    pub previous_unshipped: Option<PathBuf>,
}

struct PromptDirs {
    root: PathBuf,
    prompts: PathBuf,
}

struct Inspection {
    state: PromptTemplateState,
    filename: String,
    stored: Option<String>,
}

/// Inspects every shipped template without writing. A missing prompts
/// directory is not created; its templates are reported as `Missing`.
pub fn inspect_shipped_templates(data_dir: &Path) -> Result<Vec<PromptTemplateState>> {
    let dirs = prompt_dirs(data_dir, false)?;
    shipped_defaults()
        .into_iter()
        .map(|(name, builtin)| {
            inspect(data_dir, dirs.as_ref(), name, builtin.as_bytes()).map(|found| found.state)
        })
        .collect()
}

fn prompt_dirs(data_dir: &Path, create: bool) -> Result<Option<PromptDirs>> {
    if create {
        fs::create_dir_all(data_dir)?;
    } else if !data_dir.exists() {
        return Ok(None);
    }
    let root = data_dir.canonicalize()?;
    let assistant_dir = root.join("assistant");
    if !ensure_real_directory(&root, &assistant_dir, create)? {
        return Ok(None);
    }
    let prompts = assistant_dir.join("prompts");
    if !ensure_real_directory(&root, &prompts, create)? {
        return Ok(None);
    }
    Ok(Some(PromptDirs { root, prompts }))
}

fn inspect(
    data_dir: &Path,
    dirs: Option<&PromptDirs>,
    name: &str,
    builtin: &[u8],
) -> Result<Inspection> {
    let filename = format!("{name}.md");
    let current_sha256 = sha256_hex(builtin);
    let path = match dirs {
        Some(dirs) => dirs.prompts.join(&filename),
        None => data_dir.join("assistant").join("prompts").join(&filename),
    };
    let reading = upgrade_guard();
    let stored = match dirs {
        Some(dirs) => {
            match safe_file::open_regular_beneath(&dirs.root, &dirs.prompts, Path::new(&filename))
            {
                Some(mut file) => {
                    let mut content = String::new();
                    file.read_to_string(&mut content)?;
                    Some(content)
                }
                None if fs::symlink_metadata(&path).is_ok() => {
                    return Err(HarnessError::Configuration(format!(
                        "assistant prompt template '{}' is not a regular file beneath the data directory",
                        path.display()
                    )))
                }
                None => None,
            }
        }
        None => None,
    };
    drop(reading);
    let stored_sha256 = stored
        .as_ref()
        .map(|content| sha256_hex(content.as_bytes()));
    let status = match &stored_sha256 {
        None => PromptStatus::Missing,
        Some(stored_sha256) => classify(name, stored_sha256, &current_sha256),
    };
    let (previous_blocker, previous_unshipped) =
        inspect_previous(&path, &filename, name, &current_sha256);
    Ok(Inspection {
        state: PromptTemplateState {
            name: name.to_owned(),
            path,
            status,
            stored_sha256,
            current_sha256,
            previous_blocker,
            previous_unshipped,
        },
        filename,
        stored,
    })
}

/// Looks at `<name>.md.previous` without writing: `(blocker, unshipped)`.
fn inspect_previous(
    path: &Path,
    filename: &str,
    name: &str,
    current_sha256: &str,
) -> (Option<PathBuf>, Option<PathBuf>) {
    let previous = path.with_file_name(format!("{filename}.previous"));
    match fs::symlink_metadata(&previous) {
        Ok(metadata) if metadata.file_type().is_file() => {
            let unshipped = fs::read(&previous)
                .map(|text| sha256_hex(&text))
                .is_ok_and(|sha256| sha256 != current_sha256 && !previously_shipped(name, &sha256));
            (None, unshipped.then_some(previous))
        }
        Ok(_) => (Some(previous), None),
        Err(_) => (None, None),
    }
}

fn load_blocking(data_dir: &Path, name: &str, builtin: &[u8]) -> Result<PromptTemplate> {
    let dirs = prompt_dirs(data_dir, true)?.expect("directories are created on demand");
    let found = inspect(data_dir, Some(&dirs), name, builtin)?;
    let path = found.state.path.clone();
    match found.state.status {
        PromptStatus::Missing => create_default(&dirs, name, &path, builtin)?,
        PromptStatus::UpgradePending => {
            let outcome = upgrade_default(&dirs, &found.filename, &path, builtin, &NO_STEPS)?;
            if outcome == Upgrade::UserEditPreserved {
                eprintln!(
                    "assistant prompt template '{0}' was edited while it was upgraded; the edit is preserved in '{0}.previous'",
                    path.display()
                );
            }
        }
        PromptStatus::Current | PromptStatus::Edited => {}
    }
    let upgrading = upgrade_guard();
    let opened =
        safe_file::open_regular_beneath(&dirs.root, &dirs.prompts, Path::new(&found.filename));
    drop(upgrading);
    let mut file = opened.ok_or_else(|| {
        HarnessError::Configuration(format!(
            "assistant prompt template '{}' is not a regular file beneath the data directory",
            path.display()
        ))
    })?;
    let mut content = String::new();
    file.read_to_string(&mut content)?;
    let sha256 = sha256_hex(content.as_bytes());
    Ok(PromptTemplate {
        name: name.to_owned(),
        content,
        sha256,
    })
}

fn create_default(dirs: &PromptDirs, name: &str, path: &Path, builtin: &[u8]) -> Result<()> {
    let temporary = dirs.prompts.join(format!(".{name}-{}.tmp", Uuid::new_v4()));
    write_synced(&temporary, builtin)?;
    let linked = fs::hard_link(&temporary, path);
    let _ = fs::remove_file(&temporary);
    match linked {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn write_synced(path: &Path, content: &[u8]) -> std::io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    let written = file.write_all(content).and_then(|()| file.sync_all());
    if written.is_err() {
        let _ = fs::remove_file(path);
    }
    written
}

fn sync_directory(dir: &Path) {
    if let Ok(directory) = fs::File::open(dir) {
        let _ = directory.sync_all();
    }
}

/// What an upgrade found in the template at the instant it was moved aside.
#[derive(Debug, Eq, PartialEq)]
enum Upgrade {
    /// The old shipped default was kept as `.previous`.
    Replaced,
    /// The captured text was not a shipped default: a user edit made after the
    /// inspection, kept as `.previous`.
    UserEditPreserved,
    /// The template vanished or was recreated while upgrading; whatever is
    /// there now was kept.
    Concurrent,
}

/// Serialises upgrades within this process so two loaders cannot both rename
/// over `.previous`. Two processes sharing one data directory are not covered:
/// that narrow race can still replace a `.previous` copy.
static UPGRADE_LOCK: Mutex<()> = Mutex::new(());

/// Readers take it too, so none sees the template missing between an upgrade's
/// rename and link.
fn upgrade_guard() -> std::sync::MutexGuard<'static, ()> {
    UPGRADE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Seams for tests to act between the steps of an upgrade.
struct UpgradeSteps<'a> {
    after_inspect: &'a dyn Fn(),
    after_rename: &'a dyn Fn(),
}

const NO_STEPS: UpgradeSteps<'static> = UpgradeSteps {
    after_inspect: &|| {},
    after_rename: &|| {},
};

/// Replaces an older shipped default with the current one without reading
/// first and renaming later, so a user edit cannot be lost in between:
///
/// 1. an existing `.previous` that is not a shipped default is moved to
///    `<name>.md.previous.<sha256 prefix>`;
/// 2. the new default is written and synced to a temporary file;
/// 3. the template is renamed to `.previous`, capturing whatever it holds at
///    that instant, and the directory is synced;
/// 4. the temporary file is hard-linked to the template without clobbering: a
///    template recreated meanwhile is kept;
/// 5. the captured text is hashed; anything that is not a shipped default is a
///    user edit preserved in `.previous`.
///
/// Every error says what was already written.
fn upgrade_default(
    dirs: &PromptDirs,
    filename: &str,
    path: &Path,
    builtin: &[u8],
    steps: &UpgradeSteps,
) -> Result<Upgrade> {
    let _serialised = upgrade_guard();
    let name = filename.trim_end_matches(".md");
    let previous = dirs.prompts.join(format!("{filename}.previous"));
    let mut written = String::new();
    let failure = |reason: &str, error: &dyn std::fmt::Display, written: &str| {
        HarnessError::Configuration(format!(
            "assistant prompt template '{}' was not upgraded: {reason}: {error}{written}",
            path.display()
        ))
    };
    match fs::symlink_metadata(&previous) {
        Ok(metadata) if metadata.file_type().is_file() => {
            let kept = fs::read(&previous).map_err(|error| {
                failure("the existing .previous copy cannot be read", &error, "")
            })?;
            let kept_sha256 = sha256_hex(&kept);
            if !previously_shipped(name, &kept_sha256) && kept_sha256 != sha256_hex(builtin) {
                let aside = dirs
                    .prompts
                    .join(format!("{filename}.previous.{}", &kept_sha256[..12]));
                fs::rename(&previous, &aside).map_err(|error| {
                    failure(
                        "the existing .previous copy cannot be moved aside",
                        &error,
                        "",
                    )
                })?;
                written = format!(
                    "; the earlier .previous copy was moved to '{}'",
                    aside.display()
                );
            }
        }
        Ok(_) => {
            return Err(failure(
                "the .previous path is not a regular file",
                &previous.display(),
                "",
            ))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(failure(
                "the .previous path cannot be inspected",
                &error,
                "",
            ))
        }
    }
    let temporary = dirs
        .prompts
        .join(format!(".upgrade-{}.tmp", Uuid::new_v4()));
    write_synced(&temporary, builtin)
        .map_err(|error| failure("the new default could not be written", &error, &written))?;
    (steps.after_inspect)();
    let captured = match fs::rename(path, &previous) {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => {
            let _ = fs::remove_file(&temporary);
            return Err(failure(
                "the old text could not be saved as .previous; the template is unchanged",
                &error,
                &written,
            ));
        }
    };
    sync_directory(&dirs.prompts);
    (steps.after_rename)();
    let linked = fs::hard_link(&temporary, path);
    let _ = fs::remove_file(&temporary);
    match linked {
        Ok(()) => sync_directory(&dirs.prompts),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Ok(Upgrade::Concurrent)
        }
        Err(error) => {
            let moved = if !captured {
                String::new()
            } else if fs::rename(&previous, path).is_ok() {
                sync_directory(&dirs.prompts);
                "; the old text was restored to the template".to_owned()
            } else {
                format!(
                    "; the template is missing and its old text is in '{}'",
                    previous.display()
                )
            };
            return Err(failure(
                "the new default could not be installed",
                &error,
                &format!("{moved}{written}"),
            ));
        }
    }
    if !captured {
        return Ok(Upgrade::Concurrent);
    }
    let sha256 = fs::read(&previous).map(|text| sha256_hex(&text));
    Ok(match sha256 {
        Ok(sha256) if !previously_shipped(name, &sha256) && sha256 != sha256_hex(builtin) => {
            Upgrade::UserEditPreserved
        }
        _ => Upgrade::Replaced,
    })
}

/// Returns whether the directory exists. With `create` it makes it; otherwise a
/// missing directory is `false`.
fn ensure_real_directory(root: &Path, path: &Path, create: bool) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_dir() => {}
        Ok(_) => {
            return Err(HarnessError::Configuration(format!(
                "assistant prompt path '{}' is not a regular directory",
                path.display()
            )))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if !create {
                return Ok(false);
            }
            match fs::create_dir(path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
            let metadata = fs::symlink_metadata(path)?;
            if !metadata.file_type().is_dir() {
                return Err(HarnessError::Configuration(format!(
                    "assistant prompt path '{}' is not a regular directory",
                    path.display()
                )));
            }
        }
        Err(error) => return Err(error.into()),
    }
    if path.canonicalize()?.starts_with(root) {
        Ok(true)
    } else {
        Err(HarnessError::Configuration(format!(
            "assistant prompt path '{}' escapes the data directory",
            path.display()
        )))
    }
}

fn validate_name(name: &str) -> Result<()> {
    let valid = !name.is_empty()
        && name.len() <= 64
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        });
    if valid {
        Ok(())
    } else {
        Err(HarnessError::Configuration(
            "assistant prompt template names must contain 1-64 lower-case letters, digits, '-' or '_'"
                .into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD_SYSTEM: &str = include_str!("../../tests/fixtures/prompts/system-9d7357e0.md");
    const OLDER_SYSTEM: &str = include_str!("../../tests/fixtures/prompts/system-bf853828.md");
    const OLD_SYSTEM_SHA256: &str =
        "9d7357e09f1468731fcf87439bedd41bd7068601dfc509164ddd4882dec098c2";

    fn prompts_dir(root: &tempfile::TempDir) -> PathBuf {
        root.path().join("data/assistant/prompts")
    }

    fn store(root: &tempfile::TempDir, file: &str, content: &str) {
        let dir = prompts_dir(root);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(file), content).unwrap();
    }

    fn read(root: &tempfile::TempDir, file: &str) -> String {
        fs::read_to_string(prompts_dir(root).join(file)).unwrap()
    }

    fn names(root: &tempfile::TempDir) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(prompts_dir(root))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn templates(root: &tempfile::TempDir) -> PromptTemplates {
        PromptTemplates::new(root.path().join("data"))
    }

    #[test]
    fn fixtures_are_recorded_previous_defaults() {
        assert_eq!(sha256_hex(OLD_SYSTEM.as_bytes()), OLD_SYSTEM_SHA256);
        assert!(previously_shipped("system", OLD_SYSTEM_SHA256));
        assert!(previously_shipped(
            "system",
            &sha256_hex(OLDER_SYSTEM.as_bytes())
        ));
        assert_ne!(OLD_SYSTEM, DEFAULT_SYSTEM_PROMPT);
    }

    #[tokio::test]
    async fn an_old_default_is_replaced_and_its_copy_kept() {
        let root = tempfile::tempdir().unwrap();
        store(&root, "system.md", OLD_SYSTEM);
        let loaded = templates(&root).load("system").await.unwrap();
        assert_eq!(loaded.content, DEFAULT_SYSTEM_PROMPT);
        assert_eq!(loaded.sha256, sha256_hex(DEFAULT_SYSTEM_PROMPT.as_bytes()));
        assert_eq!(read(&root, "system.md"), DEFAULT_SYSTEM_PROMPT);
        assert_eq!(read(&root, "system.md.previous"), OLD_SYSTEM);
        assert_eq!(names(&root), ["system.md", "system.md.previous"]);
    }

    #[tokio::test]
    async fn the_current_default_is_left_alone() {
        let root = tempfile::tempdir().unwrap();
        let templates = templates(&root);
        templates.load("system").await.unwrap();
        let path = prompts_dir(&root).join("system.md");
        let before = fs::metadata(&path).unwrap().modified().unwrap();
        let loaded = templates.load("system").await.unwrap();
        assert_eq!(loaded.content, DEFAULT_SYSTEM_PROMPT);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), before);
        assert_eq!(names(&root), ["system.md"]);
    }

    #[tokio::test]
    async fn a_user_edit_is_never_touched_even_beside_an_old_default() {
        let root = tempfile::tempdir().unwrap();
        let edited = format!("{OLD_SYSTEM}\nAlways answer in rhyme.\n");
        store(&root, "system.md", &edited);
        let loaded = templates(&root).load("system").await.unwrap();
        assert_eq!(loaded.content, edited);
        assert_eq!(read(&root, "system.md"), edited);
        assert_eq!(names(&root), ["system.md"]);
    }

    #[tokio::test]
    async fn an_earlier_shipped_copy_is_replaced_by_the_newer_one() {
        let root = tempfile::tempdir().unwrap();
        store(&root, "system.md", OLD_SYSTEM);
        store(&root, "system.md.previous", OLDER_SYSTEM);
        templates(&root).load("system").await.unwrap();
        assert_eq!(read(&root, "system.md.previous"), OLD_SYSTEM);
        assert_eq!(names(&root), ["system.md", "system.md.previous"]);
    }

    #[tokio::test]
    async fn a_user_written_previous_file_is_moved_aside_not_overwritten() {
        let root = tempfile::tempdir().unwrap();
        store(&root, "system.md", OLD_SYSTEM);
        store(&root, "system.md.previous", "my notes\n");
        templates(&root).load("system").await.unwrap();
        let aside = format!("system.md.previous.{}", &sha256_hex(b"my notes\n")[..12]);
        assert_eq!(read(&root, &aside), "my notes\n");
        assert_eq!(read(&root, "system.md.previous"), OLD_SYSTEM);
        assert_eq!(read(&root, "system.md"), DEFAULT_SYSTEM_PROMPT);
    }

    #[tokio::test]
    async fn a_failed_upgrade_leaves_the_stored_file_whole_and_names_the_cause() {
        let root = tempfile::tempdir().unwrap();
        store(&root, "system.md", OLD_SYSTEM);
        fs::create_dir(prompts_dir(&root).join("system.md.previous")).unwrap();
        let error = templates(&root)
            .load("system")
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("was not upgraded") && error.contains("not a regular file"),
            "{error}"
        );
        assert!(error.contains(".previous"), "{error}");
        assert_eq!(read(&root, "system.md"), OLD_SYSTEM);
        assert_eq!(names(&root), ["system.md", "system.md.previous"]);
    }

    fn upgrade_with(root: &tempfile::TempDir, steps: &UpgradeSteps) -> (Result<Upgrade>, PathBuf) {
        let dirs = prompt_dirs(&root.path().join("data"), true)
            .unwrap()
            .unwrap();
        let path = dirs.prompts.join("system.md");
        let outcome = upgrade_default(
            &dirs,
            "system.md",
            &path,
            DEFAULT_SYSTEM_PROMPT.as_bytes(),
            steps,
        );
        (outcome, path)
    }

    #[test]
    fn an_edit_made_between_inspection_and_rename_is_preserved() {
        let root = tempfile::tempdir().unwrap();
        store(&root, "system.md", OLD_SYSTEM);
        let edit = prompts_dir(&root).join("system.md");
        let (outcome, _) = upgrade_with(
            &root,
            &UpgradeSteps {
                after_inspect: &|| fs::write(&edit, "my late edit\n").unwrap(),
                after_rename: &|| {},
            },
        );
        assert_eq!(outcome.unwrap(), Upgrade::UserEditPreserved);
        assert_eq!(read(&root, "system.md.previous"), "my late edit\n");
        assert_eq!(read(&root, "system.md"), DEFAULT_SYSTEM_PROMPT);
        assert_eq!(names(&root), ["system.md", "system.md.previous"]);
    }

    #[test]
    fn a_template_recreated_after_the_rename_is_kept() {
        let root = tempfile::tempdir().unwrap();
        store(&root, "system.md", OLD_SYSTEM);
        let template = prompts_dir(&root).join("system.md");
        let (outcome, _) = upgrade_with(
            &root,
            &UpgradeSteps {
                after_inspect: &|| {},
                after_rename: &|| fs::write(&template, "recreated\n").unwrap(),
            },
        );
        assert_eq!(outcome.unwrap(), Upgrade::Concurrent);
        assert_eq!(read(&root, "system.md"), "recreated\n");
        assert_eq!(read(&root, "system.md.previous"), OLD_SYSTEM);
        assert_eq!(names(&root), ["system.md", "system.md.previous"]);
    }

    #[test]
    fn a_template_removed_before_the_rename_is_replaced_by_the_default() {
        let root = tempfile::tempdir().unwrap();
        store(&root, "system.md", OLD_SYSTEM);
        let template = prompts_dir(&root).join("system.md");
        let (outcome, _) = upgrade_with(
            &root,
            &UpgradeSteps {
                after_inspect: &|| fs::remove_file(&template).unwrap(),
                after_rename: &|| {},
            },
        );
        assert_eq!(outcome.unwrap(), Upgrade::Concurrent);
        assert_eq!(read(&root, "system.md"), DEFAULT_SYSTEM_PROMPT);
        assert_eq!(names(&root), ["system.md"]);
    }

    #[test]
    fn a_failed_install_restores_the_old_template() {
        let root = tempfile::tempdir().unwrap();
        store(&root, "system.md", OLD_SYSTEM);
        let dir = prompts_dir(&root);
        let (outcome, _) = upgrade_with(
            &root,
            &UpgradeSteps {
                after_inspect: &|| {},
                after_rename: &|| {
                    for entry in fs::read_dir(&dir).unwrap() {
                        let entry = entry.unwrap();
                        if entry.file_name().to_string_lossy().ends_with(".tmp") {
                            fs::remove_file(entry.path()).unwrap();
                        }
                    }
                },
            },
        );
        let error = outcome.unwrap_err().to_string();
        assert!(error.contains("could not be installed"), "{error}");
        assert!(error.contains("restored to the template"), "{error}");
        assert_eq!(read(&root, "system.md"), OLD_SYSTEM);
        assert_eq!(names(&root), ["system.md"]);
    }

    #[test]
    fn a_failure_after_moving_a_previous_copy_aside_names_it() {
        let root = tempfile::tempdir().unwrap();
        store(&root, "system.md", OLD_SYSTEM);
        store(&root, "system.md.previous", "my notes\n");
        let previous = prompts_dir(&root).join("system.md.previous");
        let (outcome, _) = upgrade_with(
            &root,
            &UpgradeSteps {
                after_inspect: &|| fs::create_dir(&previous).unwrap(),
                after_rename: &|| {},
            },
        );
        let error = outcome.unwrap_err().to_string();
        let aside = format!("system.md.previous.{}", &sha256_hex(b"my notes\n")[..12]);
        assert!(error.contains(&aside), "{error}");
        assert!(error.contains("the template is unchanged"), "{error}");
        assert_eq!(read(&root, &aside), "my notes\n");
        assert_eq!(read(&root, "system.md"), OLD_SYSTEM);
        assert!(!names(&root).iter().any(|name| name.ends_with(".tmp")));
    }

    #[tokio::test]
    async fn concurrent_loaders_agree_on_the_new_default() {
        let root = tempfile::tempdir().unwrap();
        store(&root, "system.md", OLD_SYSTEM);
        let templates = templates(&root);
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let templates = templates.clone();
                tokio::spawn(async move { templates.load("system").await })
            })
            .collect();
        for handle in handles {
            assert_eq!(
                handle.await.unwrap().unwrap().content,
                DEFAULT_SYSTEM_PROMPT
            );
        }
        assert_eq!(read(&root, "system.md"), DEFAULT_SYSTEM_PROMPT);
        assert!(!names(&root).iter().any(|name| name.ends_with(".tmp")));
    }

    #[test]
    fn inspection_flags_an_unusable_or_unshipped_previous_path() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        store(&root, "system.md", OLD_SYSTEM);
        fs::create_dir(prompts_dir(&root).join("system.md.previous")).unwrap();
        store(&root, "suggest.md", DEFAULT_SUGGEST_PROMPT);
        store(&root, "suggest.md.previous", "kept edit\n");
        store(&root, "spec_review.md", DEFAULT_SPEC_REVIEW_PROMPT);
        store(&root, "spec_review.md.previous", DEFAULT_SPEC_REVIEW_PROMPT);
        let states = inspect_shipped_templates(&data).unwrap();
        let find = |name: &str| states.iter().find(|state| state.name == name).unwrap();
        let canonical = prompts_dir(&root).canonicalize().unwrap();
        assert_eq!(
            find("system").previous_blocker,
            Some(canonical.join("system.md.previous"))
        );
        assert_eq!(
            find("suggest").previous_unshipped,
            Some(canonical.join("suggest.md.previous"))
        );
        assert_eq!(find("spec_review").previous_unshipped, None);
        assert_eq!(find("vision_review").previous_blocker, None);
    }

    #[test]
    fn every_registered_builtin_is_a_shipped_default() {
        let sources = [
            include_str!("prompt_assist.rs"),
            include_str!("suggest.rs"),
            include_str!("vision.rs"),
            include_str!("spec_review.rs"),
        ];
        let shipped: Vec<&str> = shipped_defaults().iter().map(|(name, _)| *name).collect();
        let mut registered = vec![SYSTEM_PROMPT_TEMPLATE];
        for source in sources {
            for call in source.split("register_builtin(").skip(1) {
                let argument = call.split(',').next().unwrap().trim();
                if argument.chars().all(|c| c.is_ascii_uppercase() || c == '_') {
                    let constant = match argument {
                        "EXPAND_TEMPLATE" => EXPAND_TEMPLATE,
                        "REFINE_TEMPLATE" => REFINE_TEMPLATE,
                        "NEGATIVE_TEMPLATE" => NEGATIVE_TEMPLATE,
                        "VARIATIONS_TEMPLATE" => VARIATIONS_TEMPLATE,
                        "SUGGEST_PROMPT_TEMPLATE" => SUGGEST_PROMPT_TEMPLATE,
                        "VISION_REVIEW_PROMPT_TEMPLATE" => VISION_REVIEW_PROMPT_TEMPLATE,
                        "SPEC_REVIEW_PROMPT_TEMPLATE" => SPEC_REVIEW_PROMPT_TEMPLATE,
                        other => panic!("map the registered template constant {other} here"),
                    };
                    registered.push(constant);
                }
            }
        }
        registered.sort_unstable();
        let mut expected = shipped.clone();
        expected.sort_unstable();
        assert_eq!(
            registered, expected,
            "every register_builtin call needs an entry in shipped_defaults and DEFAULT_HASH_HISTORY"
        );
    }

    #[tokio::test]
    async fn inspection_covers_every_shipped_template() {
        let root = tempfile::tempdir().unwrap();
        for (name, _) in shipped_defaults() {
            store(&root, &format!("{name}.md"), "edited\n");
        }
        let states = inspect_shipped_templates(&root.path().join("data")).unwrap();
        assert_eq!(states.len(), shipped_defaults().len());
        for state in states {
            assert_eq!(state.status, PromptStatus::Edited, "{}", state.name);
            assert_eq!(state.stored_sha256.unwrap(), sha256_hex(b"edited\n"));
            assert_eq!(
                state.path,
                prompts_dir(&root)
                    .canonicalize()
                    .unwrap()
                    .join(format!("{}.md", state.name))
            );
        }
    }

    #[test]
    fn inspection_reports_each_status_without_writing() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        assert!(inspect_shipped_templates(&data)
            .unwrap()
            .iter()
            .all(|state| state.status == PromptStatus::Missing));
        assert!(!data.exists());
        store(&root, "system.md", OLD_SYSTEM);
        store(&root, "suggest.md", DEFAULT_SUGGEST_PROMPT);
        store(&root, "spec_review.md", "mine\n");
        let status = |name: &str| {
            inspect_shipped_templates(&data)
                .unwrap()
                .into_iter()
                .find(|state| state.name == name)
                .unwrap()
                .status
        };
        assert_eq!(status("system"), PromptStatus::UpgradePending);
        assert_eq!(status("suggest"), PromptStatus::Current);
        assert_eq!(status("spec_review"), PromptStatus::Edited);
        assert_eq!(status("vision_review"), PromptStatus::Missing);
        assert_eq!(read(&root, "system.md"), OLD_SYSTEM);
        assert_eq!(names(&root), ["spec_review.md", "suggest.md", "system.md"]);
    }

    #[test]
    fn every_default_hash_history_ends_with_the_current_default() {
        for (name, text) in shipped_defaults() {
            let current = sha256_hex(text.as_bytes());
            let history = DEFAULT_HASH_HISTORY
                .iter()
                .find(|(template, _)| *template == name)
                .map(|(_, hashes)| *hashes)
                .unwrap_or_default();
            assert_eq!(
                history.last().copied(),
                Some(current.as_str()),
                "the default text of the '{name}' template changed (or has no history). Append \
                 \"{current}\" to the END of its list in DEFAULT_HASH_HISTORY in \
                 crates/genaimage-core/src/assistant/prompts.rs and keep the earlier entries, \
                 so installs holding the old default are upgraded instead of left behind"
            );
            let mut unique = history.to_vec();
            unique.sort_unstable();
            unique.dedup();
            assert_eq!(unique.len(), history.len(), "'{name}' lists a hash twice");
        }
        assert_eq!(
            DEFAULT_HASH_HISTORY.len(),
            shipped_defaults().len(),
            "DEFAULT_HASH_HISTORY and shipped_defaults must cover the same templates"
        );
    }
}
