//! Checks the model files a run selects against the files ComfyUI lists.
//!
//! One domain function serves proposals, previews, submission and batches. A
//! check that could not be made is reported as `NotPerformed`, never as passed.

use std::collections::BTreeSet;

use serde::Serialize;
use serde_json::Value;

use crate::{
    models::loader_options, pack_requirements::is_model_loader, workflow::ParameterKind, Harness,
    LoadedWorkflow,
};

const MAX_LISTED_FILES: usize = 20;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct SelectedModelFile {
    pub parameter: String,
    pub value: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelCheckStatus {
    /// Every selected file is in ComfyUI's list.
    Verified,
    /// ComfyUI could not confirm the files; nothing is known about them.
    NotPerformed,
    /// A selected file is not in ComfyUI's list.
    Failed,
    /// The run selects no model file through a parameter.
    NotApplicable,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ModelFileCheck {
    pub status: ModelCheckStatus,
    pub reason: Option<String>,
    pub files: Vec<SelectedModelFile>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelFileProblem {
    pub parameter: String,
    pub reason: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelFileReport {
    pub check: ModelFileCheck,
    pub problems: Vec<ModelFileProblem>,
}

/// The string parameters of `workflow` that name a model file, with the value
/// each holds in the bound `graph`. Sorted and free of duplicates.
pub fn selected_model_files(workflow: &LoadedWorkflow, graph: &Value) -> Vec<SelectedModelFile> {
    workflow
        .manifest
        .parameters
        .iter()
        .filter(|(_, definition)| definition.kind == ParameterKind::String)
        .filter(|(_, definition)| {
            graph[&definition.node]["class_type"]
                .as_str()
                .is_some_and(|class| is_model_loader(class, &definition.input))
        })
        .filter_map(|(name, definition)| {
            let value = graph[&definition.node]["inputs"][&definition.input].as_str()?;
            Some(SelectedModelFile {
                parameter: name.clone(),
                value: value.to_owned(),
            })
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Compares `files` with `object_info`, or with the reason it could not be fetched.
pub fn check_model_files(
    workflow: &LoadedWorkflow,
    files: Vec<SelectedModelFile>,
    object_info: Result<&Value, &str>,
) -> ModelFileReport {
    let not_performed = |reason: String, files| ModelFileReport {
        check: ModelFileCheck {
            status: ModelCheckStatus::NotPerformed,
            reason: Some(reason),
            files,
        },
        problems: Vec::new(),
    };
    if files.is_empty() {
        return ModelFileReport {
            check: ModelFileCheck {
                status: ModelCheckStatus::NotApplicable,
                reason: None,
                files,
            },
            problems: Vec::new(),
        };
    }
    let info = match object_info {
        Ok(info) if info.as_object().is_some_and(|classes| !classes.is_empty()) => info,
        Ok(_) => {
            return not_performed(
                "ComfyUI /object_info did not list any node classes".to_owned(),
                files,
            )
        }
        Err(reason) => return not_performed(reason.to_owned(), files),
    };
    let mut problems = Vec::new();
    let mut unlisted = BTreeSet::new();
    for file in &files {
        let Some(definition) = workflow.manifest.parameters.get(&file.parameter) else {
            continue;
        };
        let class = workflow.workflow[&definition.node]["class_type"]
            .as_str()
            .unwrap_or_default();
        match loader_options(info, class, &definition.input) {
            None => {
                unlisted.insert(format!("{class} {}", definition.input));
            }
            Some(installed) if installed.contains(&file.value) => {}
            Some(installed) => problems.push(ModelFileProblem {
                parameter: file.parameter.clone(),
                reason: not_installed_reason(&file.value, &definition.input, &installed),
            }),
        }
    }
    if !problems.is_empty() {
        return ModelFileReport {
            check: ModelFileCheck {
                status: ModelCheckStatus::Failed,
                reason: None,
                files,
            },
            problems,
        };
    }
    if !unlisted.is_empty() {
        let unlisted = unlisted.into_iter().collect::<Vec<_>>().join(", ");
        return not_performed(
            format!("ComfyUI does not list the installed files for: {unlisted}"),
            files,
        );
    }
    ModelFileReport {
        check: ModelFileCheck {
            status: ModelCheckStatus::Verified,
            reason: None,
            files,
        },
        problems,
    }
}

fn not_installed_reason(value: &str, input: &str, installed: &[String]) -> String {
    if installed.is_empty() {
        return format!("'{value}' is not installed: ComfyUI lists no {input} files.");
    }
    let listed = installed
        .iter()
        .take(MAX_LISTED_FILES)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    let more = installed.len().saturating_sub(MAX_LISTED_FILES);
    let suffix = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    format!("'{value}' is not an installed {input} file. Installed choices: {listed}{suffix}.")
}

/// The refusal text for a report with problems, naming every missing file.
pub fn refusal(report: &ModelFileReport) -> Option<String> {
    (!report.problems.is_empty()).then(|| {
        report
            .problems
            .iter()
            .map(|problem| format!("{}: {}", problem.parameter, problem.reason))
            .collect::<Vec<_>>()
            .join("; ")
    })
}

impl Harness {
    /// Checks `files` against ComfyUI's model lists, fetching them once, bounded.
    pub async fn check_selected_model_files(
        &self,
        workflow: &LoadedWorkflow,
        files: Vec<SelectedModelFile>,
    ) -> ModelFileReport {
        if files.is_empty() {
            return check_model_files(workflow, files, Err(""));
        }
        let info = self.fetch_object_info().await;
        check_model_files(workflow, files, info.as_ref().map_err(String::as_str))
    }
}
