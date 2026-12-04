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

const NOT_APPLICABLE: &str = "No model file is selected through a parameter. Loader nodes written into the workflow graph, and inputs named *_name that are not recognised as model files, are not checked.";
const NOT_ASKED: &str = "ComfyUI could not be asked for its model lists.";
const MODEL_FILE_EXTENSIONS: &[&str] = &[
    ".safetensors",
    ".ckpt",
    ".pt",
    ".pth",
    ".bin",
    ".gguf",
    ".sft",
    ".onnx",
    ".engine",
    ".yaml",
    ".sam",
];

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct SelectedModelFile {
    pub parameter: String,
    pub value: String,
    #[serde(skip)]
    pub class: String,
    #[serde(skip)]
    pub input: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelCheckStatus {
    /// Every selected file is in ComfyUI's list.
    Verified,
    /// ComfyUI could not confirm the files, or no check covers one of them;
    /// nothing is known about those files.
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

/// The string parameters of `workflow` that may name a model file, with the
/// value each holds in the bound `graph`: those on a known loader input, on a
/// node whose class is a loader, or on an input named `*_name`. Whether an
/// uncovered one really names a file is decided against ComfyUI's lists.
pub fn selected_model_files(workflow: &LoadedWorkflow, graph: &Value) -> Vec<SelectedModelFile> {
    workflow
        .manifest
        .parameters
        .iter()
        .filter(|(_, definition)| definition.kind == ParameterKind::String)
        .filter_map(|(name, definition)| {
            let class = graph[&definition.node]["class_type"].as_str()?;
            let value = graph[&definition.node]["inputs"][&definition.input].as_str()?;
            let candidate = is_model_loader(class, &definition.input)
                || class.contains("Loader")
                || definition.input.ends_with("_name");
            candidate.then(|| SelectedModelFile {
                parameter: name.clone(),
                value: value.to_owned(),
                class: class.to_owned(),
                input: definition.input.clone(),
            })
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn lists_model_files(options: &[String]) -> bool {
    options.iter().any(|option| {
        let option = option.to_ascii_lowercase();
        MODEL_FILE_EXTENSIONS
            .iter()
            .any(|extension| option.ends_with(extension))
    })
}

fn report(
    status: ModelCheckStatus,
    reason: Option<String>,
    files: Vec<SelectedModelFile>,
    problems: Vec<ModelFileProblem>,
) -> ModelFileReport {
    ModelFileReport {
        check: ModelFileCheck {
            status,
            reason,
            files,
        },
        problems,
    }
}

/// Compares `files` with `object_info`, or with the reason it could not be
/// fetched. Anything that cannot be confirmed is `NotPerformed`, never passed.
pub fn check_model_files(
    files: Vec<SelectedModelFile>,
    object_info: Result<&Value, &str>,
) -> ModelFileReport {
    if files.is_empty() {
        return report(
            ModelCheckStatus::NotApplicable,
            Some(NOT_APPLICABLE.to_owned()),
            files,
            Vec::new(),
        );
    }
    let info = match object_info {
        Ok(info) if info.as_object().is_some_and(|classes| !classes.is_empty()) => info,
        Ok(_) => {
            return report(
                ModelCheckStatus::NotPerformed,
                Some("ComfyUI /object_info did not list any node classes".to_owned()),
                files,
                Vec::new(),
            )
        }
        Err(reason) => {
            return report(
                ModelCheckStatus::NotPerformed,
                Some(reason.to_owned()),
                files,
                Vec::new(),
            )
        }
    };
    let mut relevant = Vec::new();
    let mut problems = Vec::new();
    let mut unlisted = BTreeSet::new();
    let mut uncovered = BTreeSet::new();
    for file in files {
        let options = loader_options(info, &file.class, &file.input);
        if is_model_loader(&file.class, &file.input) {
            match options {
                None => {
                    unlisted.insert(format!("{} {}", file.class, file.input));
                }
                Some(installed) if installed.contains(&file.value) => {}
                Some(installed) => problems.push(ModelFileProblem {
                    parameter: file.parameter.clone(),
                    reason: not_installed_reason(&file.value, &file.input, &installed),
                }),
            }
        } else if file.class.contains("Loader") || options.as_deref().is_some_and(lists_model_files)
        {
            uncovered.insert(file.class.clone());
        } else {
            continue;
        }
        relevant.push(file);
    }
    if relevant.is_empty() {
        return report(
            ModelCheckStatus::NotApplicable,
            Some(NOT_APPLICABLE.to_owned()),
            relevant,
            Vec::new(),
        );
    }
    if !problems.is_empty() {
        return report(ModelCheckStatus::Failed, None, relevant, problems);
    }
    let mut unchecked = Vec::new();
    if !unlisted.is_empty() {
        let unlisted = unlisted.into_iter().collect::<Vec<_>>().join(", ");
        unchecked.push(format!(
            "ComfyUI does not list the installed files for: {unlisted}"
        ));
    }
    unchecked.extend(
        uncovered
            .into_iter()
            .map(|class| format!("loader class {class} not covered")),
    );
    if unchecked.is_empty() {
        return report(ModelCheckStatus::Verified, None, relevant, problems);
    }
    report(
        ModelCheckStatus::NotPerformed,
        Some(unchecked.join("; ")),
        relevant,
        problems,
    )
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
            .map(|problem| format!("parameters.{}: {}", problem.parameter, problem.reason))
            .collect::<Vec<_>>()
            .join("; ")
    })
}

impl Harness {
    /// Checks `files` against ComfyUI's model lists, fetching them once, bounded.
    /// The reason for a failed fetch is stable text, so a preview does not
    /// change between the card and the decision; the detail goes to stderr.
    pub async fn check_selected_model_files(
        &self,
        files: Vec<SelectedModelFile>,
    ) -> ModelFileReport {
        if files.is_empty() {
            return check_model_files(files, Err(""));
        }
        let info = self.fetch_object_info().await;
        if let Err(detail) = &info {
            eprintln!("model file check not performed: {detail}");
        }
        check_model_files(files, info.as_ref().map_err(|_| NOT_ASKED))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn file(class: &str, input: &str, value: &str) -> SelectedModelFile {
        SelectedModelFile {
            parameter: input.to_owned(),
            value: value.to_owned(),
            class: class.to_owned(),
            input: input.to_owned(),
        }
    }

    #[test]
    fn an_uncovered_input_that_lists_model_files_is_not_performed() {
        let info =
            json!({"CustomNode": {"input": {"required": {"weights_name": [["a.onnx"], {}]}}}});
        let report = check_model_files(
            vec![file("CustomNode", "weights_name", "a.onnx")],
            Ok(&info),
        );
        assert_eq!(report.check.status, ModelCheckStatus::NotPerformed);
        assert!(report
            .check
            .reason
            .unwrap()
            .contains("loader class CustomNode not covered"));
    }

    #[test]
    fn an_enum_input_such_as_sampler_name_is_ignored() {
        let info =
            json!({"KSampler": {"input": {"required": {"sampler_name": [["euler", "ddim"], {}]}}}});
        let report = check_model_files(vec![file("KSampler", "sampler_name", "euler")], Ok(&info));
        assert_eq!(report.check.status, ModelCheckStatus::NotApplicable);
        assert!(report.check.files.is_empty());
    }
}
