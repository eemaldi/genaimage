mod common;

use std::{fs, path::PathBuf, sync::atomic::Ordering};

use common::ApiHarness;
use futures_util::StreamExt;
use genaimage_api::{
    client::{AssistantEventStream, AssistantStreamEvent, Client, Error},
    AssistantChatContent, AssistantConfirmationDecisionKind, AssistantConfirmationPreviewRequest,
    AssistantConfirmationRequest, AssistantToolConfirmationStatus,
    CreateAssistantConversationRequest, SendAssistantMessageRequest,
};
use genaimage_core::{
    assistant::tools::builtin_assistant_tools, AssistantTool, Event, LlmRoles, RunRecord,
    RunRequest, RunStatus, ToolContext,
};
use genaimage_test_support::{FakeLlmEvent, FakeLlmScript, FakeLlmServer, FakeToolCallDelta};
use reqwest::{Method, StatusCode};
use serde_json::{json, Value};

const TEXT_MODEL: &str = "assistant-text";
const VISION_MODEL: &str = "assistant-vision";
const CHECKPOINT: &str = "b.safetensors";
const PROFILES: &str = r#"
[[profiles]]
id = "base"
label = "Base"
checkpoints = ["b.safetensors"]
note = "Base settings."
[profiles.values]
steps = 28
cfg = 2.0
unrelated = "ignored by workflows that lack it"
"#;

fn models_script(events: Vec<FakeLlmEvent>) -> FakeLlmScript {
    FakeLlmScript::default()
        .with_events(events)
        .with_models_response(json!({
            "object": "list",
            "data": [
                {"id": TEXT_MODEL, "supports_tools": true, "supports_vision": false},
                {"id": VISION_MODEL, "supports_tools": false, "supports_vision": true}
            ]
        }))
}

fn tool_script(id: &str, name: &str, arguments: Value) -> FakeLlmScript {
    models_script(vec![
        FakeLlmEvent::tool_calls([FakeToolCallDelta::new(0)
            .id(id)
            .name(name)
            .arguments(serde_json::to_string(&arguments).unwrap())]),
        FakeLlmEvent::finish("tool_calls"),
        FakeLlmEvent::Done,
    ])
}

fn text_script(text: &str) -> FakeLlmScript {
    models_script(vec![
        FakeLlmEvent::text(text),
        FakeLlmEvent::finish("stop"),
        FakeLlmEvent::Done,
    ])
}

async fn start_with(extra_env: &[(&str, &str)]) -> (ApiHarness, FakeLlmServer) {
    let llm = FakeLlmServer::start(text_script("ready")).await;
    let llm_url = llm.base_url();
    let mut env = vec![
        ("GENAIMAGE_LLM_URL", llm_url.as_str()),
        ("GENAIMAGE_LLM_TEXT_MODEL", TEXT_MODEL),
        ("GENAIMAGE_LLM_VISION_MODEL", VISION_MODEL),
    ];
    env.extend_from_slice(extra_env);
    let api = ApiHarness::start_with_builtin_assistant_tools(5, &env).await;
    (api, llm)
}

async fn start() -> (ApiHarness, FakeLlmServer) {
    let started = start_with(&[]).await;
    install_pack(&started.0);
    started
}

fn client(api: &ApiHarness) -> Client {
    Client::with_base_url(&api.origin).unwrap()
}

fn message(text: &str) -> SendAssistantMessageRequest {
    SendAssistantMessageRequest {
        content: vec![AssistantChatContent::Text(text.to_owned())],
        ..Default::default()
    }
}

fn pack_dir(api: &ApiHarness) -> PathBuf {
    api.core.config().packs[0].join("gen")
}

fn install_pack(api: &ApiHarness) {
    let dir = pack_dir(api);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("pack.toml"),
        "id = 'gen'\nversion = '1'\nworkflows = ['wf.genaimage.json']\ncheckpoint_profiles = 'checkpoints.toml'\n",
    )
    .unwrap();
    fs::write(
        dir.join("workflow.api.json"),
        r#"{"3": {"class_type": "KSampler", "inputs": {"seed": 1, "steps": 20, "cfg": 7.5, "shift": -0.0}},
            "4": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": "a.ckpt"}},
            "9": {"class_type": "SaveImage", "inputs": {"filename_prefix": "g"}}}"#,
    )
    .unwrap();
    fs::write(
        dir.join("wf.genaimage.json"),
        r#"{
            "schema_version": 2, "id": "gen-flow", "version": "1", "workflow": "workflow.api.json",
            "parameters": {
                "seed": {"node": "3", "input": "seed", "kind": "seed", "default": 9007199254740993},
                "steps": {"node": "3", "input": "steps", "kind": "integer", "default": 20, "minimum": 1, "maximum": 100},
                "cfg": {"node": "3", "input": "cfg", "kind": "number", "default": 7.5},
                "shift": {"node": "3", "input": "shift", "kind": "number", "required": false},
                "checkpoint": {"node": "4", "input": "ckpt_name", "kind": "string", "default": "b.safetensors"}
            },
            "presets": {"portrait": {"steps": 30}},
            "preset_info": {"portrait": {"label": "Portrait 2:3", "description": "Tall canvas", "kind": "layout"}},
            "outputs": [{"node": "9", "kind": "image"}]
        }"#,
    )
    .unwrap();
    fs::write(dir.join("checkpoints.toml"), PROFILES).unwrap();
    *api.fake.object_info_override.lock().unwrap() = Some(json!({
        "KSampler": {},
        "SaveImage": {},
        "CheckpointLoaderSimple": {"input": {"required": {"ckpt_name": [[CHECKPOINT], {}]}}}
    }));
}

fn workflow_revision(api: &ApiHarness, id: &str) -> String {
    api.core
        .load_workflow_by_id(id)
        .unwrap()
        .unwrap()
        .revision()
}

fn profile_revision(api: &ApiHarness, id: &str) -> String {
    let workflow = api.core.load_workflow_by_id("gen-flow").unwrap().unwrap();
    api.core
        .pack_of(&workflow)
        .unwrap()
        .checkpoint_profiles
        .iter()
        .find(|profile| profile.id == id)
        .unwrap()
        .revision()
}

async fn create_character(api: &ApiHarness) -> String {
    let response = api
        .request(Method::POST, "/api/v1/characters")
        .json(&json!({"name": "Mara", "spec": {
            "summary": "A lighthouse keeper", "elements": [], "palette": [],
            "views": ["front"], "style_notes": "Gouache"
        }}))
        .send()
        .await
        .unwrap();
    assert!(response.status().is_success(), "{}", response.status());
    let created: Value = response.json().await.unwrap();
    created["character"]["id"].as_str().unwrap().to_owned()
}

fn run_arguments(api: &ApiHarness) -> Value {
    json!({
        "workflow_id": "gen-flow",
        "workflow_revision": workflow_revision(api, "gen-flow"),
        "preset": "portrait",
        "parameters": {"seed": 9007199254740993_u64, "checkpoint": CHECKPOINT},
        "checkpoint_profile": "base",
        "checkpoint_profile_revision": profile_revision(api, "base")
    })
}

fn tool(api: &ApiHarness, name: &str) -> std::sync::Arc<dyn AssistantTool> {
    let roles = LlmRoles::new(&api.core.config().llm, None);
    builtin_assistant_tools(api.core.clone(), roles)
        .into_iter()
        .find(|tool| tool.name() == name)
        .unwrap_or_else(|| panic!("no tool {name}"))
}

async fn preview(api: &ApiHarness, name: &str, arguments: &Value) -> genaimage_core::Result<Value> {
    Ok(tool(api, name)
        .preview(arguments)
        .await?
        .expect("a confirmation tool previews"))
}

async fn invoke(
    api: &ApiHarness,
    name: &str,
    arguments: &Value,
    confirmation_id: Option<&str>,
) -> genaimage_core::Result<Value> {
    tool(api, name)
        .invoke(
            ToolContext {
                conversation_id: "conversation".into(),
                tool_call_id: "call".into(),
                confirmation_id: confirmation_id.map(str::to_owned),
            },
            arguments.clone(),
        )
        .await
}

fn value(preview: &Value, parameter: &str) -> Value {
    preview["effective_values"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["parameter"] == parameter)
        .unwrap_or_else(|| panic!("no effective value for {parameter}: {preview}"))
        .clone()
}

fn nothing_was_submitted(api: &ApiHarness) {
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 0);
    assert!(api.core.list_runs(10).unwrap().is_empty());
}

#[tokio::test]
async fn the_preview_shows_every_value_with_its_source_and_every_pin() {
    let (api, _llm) = start().await;
    let character = create_character(&api).await;
    let mut arguments = run_arguments(&api);
    arguments["character"] = json!({"id": character, "spec_version": 1});

    let preview = preview(&api, "submit_run", &arguments).await.unwrap();
    let again = self::preview(&api, "submit_run", &arguments).await.unwrap();
    assert_eq!(preview, again, "a preview is deterministic");
    assert_eq!(
        preview["checkpoint_profile"],
        json!({
            "id": "base",
            "revision": profile_revision(&api, "base"),
            "ignored": ["unrelated"]
        })
    );
    assert_eq!(
        preview["character"],
        json!({"id": character, "name": "Mara", "spec_version": 1, "latest_spec_version": 1})
    );
    assert_eq!(preview["workflow_revision"], arguments["workflow_revision"]);

    assert_eq!(
        value(&preview, "seed"),
        json!({"parameter": "seed", "value": 9007199254740993_u64, "source": "user"})
    );
    assert_eq!(value(&preview, "checkpoint")["source"], "user");
    let steps = value(&preview, "steps");
    assert_eq!(
        (steps["value"].clone(), steps["source"].clone()),
        (json!(30), json!("preset"))
    );
    let cfg = value(&preview, "cfg");
    assert_eq!(cfg["source"], "checkpoint_profile");
    assert_eq!(cfg["checkpoint_profile"], "base");
    assert_eq!(cfg["value"].to_string(), "2.0");
    assert!(preview["effective_values"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["parameter"] != "shift"));
    let inherited = preview["inherited_inputs"].as_array().unwrap();
    assert_eq!(inherited.len(), 1);
    assert_eq!(inherited[0]["parameter"], "shift");
    assert_eq!(inherited[0]["source"], "workflow");
    assert_eq!(inherited[0]["value"].to_string(), "-0.0");
    assert_eq!(preview["parameters"]["shift"].to_string(), "-0.0");
    assert_eq!(preview["parameters"]["cfg"].to_string(), "2.0");
    assert_eq!(preview["parameters"]["steps"], 30);

    let proposed = invoke(&api, "propose_run", &arguments, None).await.unwrap();
    assert_eq!(proposed["effective_values"], preview["effective_values"]);
    assert_eq!(
        proposed["checkpoint_profile"],
        preview["checkpoint_profile"]
    );
    nothing_was_submitted(&api);

    let mut plain = arguments.clone();
    for key in [
        "checkpoint_profile",
        "checkpoint_profile_revision",
        "character",
    ] {
        plain.as_object_mut().unwrap().remove(key);
    }
    let plain = self::preview(&api, "submit_run", &plain).await.unwrap();
    assert_eq!(plain["checkpoint_profile"], Value::Null);
    assert_eq!(plain["character"], Value::Null);
    assert_eq!(
        value(&plain, "cfg")["source"],
        "default",
        "no profile unless named"
    );
    assert_eq!(value(&plain, "cfg")["value"].to_string(), "7.5");
}

#[tokio::test]
async fn a_profile_needs_its_revision_and_a_revision_needs_its_profile() {
    let (api, _llm) = start().await;
    let mut profile_only = run_arguments(&api);
    profile_only
        .as_object_mut()
        .unwrap()
        .remove("checkpoint_profile_revision");
    let mut revision_only = run_arguments(&api);
    revision_only
        .as_object_mut()
        .unwrap()
        .remove("checkpoint_profile");
    for (arguments, expected) in [
        (&profile_only, "together with checkpoint_profile_revision"),
        (&revision_only, "without checkpoint_profile"),
    ] {
        for name in ["propose_run", "submit_run"] {
            let error = match name {
                "propose_run" => invoke(&api, name, arguments, None).await,
                _ => preview(&api, name, arguments).await,
            }
            .unwrap_err()
            .to_string();
            assert!(error.contains(expected), "{name}: {error}");
        }
        let error = invoke(&api, "submit_run", arguments, Some("confirmation"))
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains(expected), "{error}");
    }
    nothing_was_submitted(&api);
}

#[tokio::test]
async fn a_profile_that_does_not_apply_is_refused_and_never_guessed() {
    let (api, _llm) = start().await;
    let mut other_checkpoint = run_arguments(&api);
    other_checkpoint["parameters"]["checkpoint"] = json!("a.ckpt");
    let error = preview(&api, "submit_run", &other_checkpoint)
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("does not list checkpoint 'a.ckpt'"),
        "{error}"
    );

    let mut unknown = run_arguments(&api);
    unknown["checkpoint_profile"] = json!("missing");
    let error = preview(&api, "submit_run", &unknown)
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("has no checkpoint profile 'missing'"),
        "{error}"
    );

    let mut stale = run_arguments(&api);
    stale["checkpoint_profile_revision"] = json!("sha256:stale");
    let error = preview(&api, "submit_run", &stale)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("checkpoint profile changed"), "{error}");
    let error = invoke(&api, "submit_run", &stale, Some("key"))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("checkpoint profile changed"), "{error}");

    let mut stale_workflow = run_arguments(&api);
    stale_workflow["workflow_revision"] = json!("sha256:stale");
    assert!(preview(&api, "submit_run", &stale_workflow).await.is_err());

    let mut image = run_arguments(&api);
    image["parameters"]["unknown_parameter"] = json!(1);
    assert!(preview(&api, "submit_run", &image).await.is_err());
    nothing_was_submitted(&api);
}

#[tokio::test]
async fn an_unknown_character_or_spec_version_is_refused_before_anything_is_written() {
    let (api, _llm) = start().await;
    let character = create_character(&api).await;
    for link in [
        json!({"id": "missing", "spec_version": 1}),
        json!({"id": character, "spec_version": 2}),
    ] {
        let mut arguments = run_arguments(&api);
        arguments["character"] = link.clone();
        let error = preview(&api, "submit_run", &arguments)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("was not found") || error.contains("has no spec version"),
            "{link}: {error}"
        );
        let error = invoke(&api, "submit_run", &arguments, Some("key"))
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("was not found") || error.contains("has no spec version"),
            "{link}: {error}"
        );
    }
    nothing_was_submitted(&api);
}

#[tokio::test]
async fn a_malformed_character_link_is_returned_to_the_model_without_a_confirmation() {
    let (api, llm) = start().await;
    let client = client(&api);
    let character = create_character(&api).await;
    for link in [
        json!({"id": character}),
        json!({"id": character, "spec_version": 0}),
    ] {
        let mut arguments = run_arguments(&api);
        arguments["character"] = link;
        let conversation = create_conversation(&client).await;
        llm.set_scripts([
            tool_script("call", "submit_run", arguments),
            text_script("fixing it"),
        ]);
        let mut stream = client
            .send_assistant_message(&conversation, &message("submit"))
            .await
            .unwrap();
        let (ok, result) = finish(&mut stream).await;
        assert!(!ok, "{result}");
    }
    nothing_was_submitted(&api);
}

#[tokio::test]
async fn retrying_with_the_same_confirmation_id_gives_one_run() {
    let (api, _llm) = start().await;
    let character = create_character(&api).await;
    let mut arguments = run_arguments(&api);
    arguments["character"] = json!({"id": character, "spec_version": 1});
    let first = invoke(&api, "submit_run", &arguments, Some("confirmation-1"))
        .await
        .unwrap();
    let second = invoke(&api, "submit_run", &arguments, Some("confirmation-1"))
        .await
        .unwrap();
    assert_eq!(first["run_id"], second["run_id"]);
    assert_eq!(
        (first["replayed"].clone(), second["replayed"].clone()),
        (json!(false), json!(true))
    );
    assert_eq!(
        first["checkpoint_profile"]["revision"],
        arguments["checkpoint_profile_revision"]
    );
    assert_eq!(
        first["character"],
        json!({"id": character, "spec_version": 1})
    );
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 1);
    assert_eq!(api.core.list_runs(10).unwrap().len(), 1);

    let mut other = arguments.clone();
    other["parameters"]["seed"] = json!(7);
    let error = invoke(&api, "submit_run", &other, Some("confirmation-1"))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("different request"), "{error}");
    assert_eq!(api.core.list_runs(10).unwrap().len(), 1);

    let error = invoke(&api, "submit_run", &arguments, None)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("requires a confirmation ID"), "{error}");
}

#[tokio::test]
async fn a_recorded_failure_is_an_error_that_names_the_run_not_a_success() {
    let (api, _llm) = start().await;
    let arguments = run_arguments(&api);
    api.fake.fail_submit_response.store(true, Ordering::SeqCst);
    let error = invoke(&api, "submit_run", &arguments, Some("failing"))
        .await
        .unwrap_err()
        .to_string();
    let run = api.core.list_runs(10).unwrap().remove(0);
    assert!(error.contains(&run.id), "{error}");
    assert!(error.contains(run.status.as_str()), "{error}");
    assert_ne!(run.status, RunStatus::Queued);
}

async fn create_conversation(client: &Client) -> String {
    client
        .create_assistant_conversation(&CreateAssistantConversationRequest {
            title: "Generation tools".into(),
        })
        .await
        .unwrap()
        .id
}

async fn pause(
    stream: &mut AssistantEventStream,
) -> genaimage_api::AssistantConfirmationRequiredEvent {
    let mut confirmation = None;
    while let Some(event) = stream.next().await {
        match event.unwrap() {
            AssistantStreamEvent::ConfirmationRequired(event) => confirmation = Some(event),
            AssistantStreamEvent::AwaitingConfirmation(_) => {
                return confirmation.expect("confirmation_required before awaiting")
            }
            AssistantStreamEvent::Error(event) => panic!("assistant failed: {event:?}"),
            _ => {}
        }
    }
    panic!("assistant stream ended before awaiting_confirmation")
}

/// The last tool result of the stream, successful or not.
async fn finish(stream: &mut AssistantEventStream) -> (bool, Value) {
    let mut result = (false, Value::Null);
    while let Some(event) = stream.next().await {
        match event.unwrap() {
            AssistantStreamEvent::ToolResult(event) => {
                result = (
                    event.ok,
                    event
                        .result
                        .unwrap_or_else(|| json!({"error": event.error})),
                );
            }
            AssistantStreamEvent::Done(_) => return result,
            AssistantStreamEvent::Error(event) => panic!("assistant failed: {event:?}"),
            _ => {}
        }
    }
    panic!("assistant stream ended without done")
}

struct Paused {
    conversation: String,
    confirmation_id: String,
    preview_token: String,
    preview: Value,
}

async fn pause_tool(llm: &FakeLlmServer, client: &Client, tool: &str, arguments: Value) -> Paused {
    let conversation = create_conversation(client).await;
    llm.set_scripts([tool_script("call", tool, arguments), text_script("done")]);
    let mut stream = client
        .send_assistant_message(&conversation, &message("go ahead"))
        .await
        .unwrap();
    let required = pause(&mut stream).await;
    assert_eq!(required.status, AssistantToolConfirmationStatus::Pending);
    Paused {
        conversation,
        confirmation_id: required.confirmation_id,
        preview_token: required.preview_token,
        preview: required.preview.expect("a preview"),
    }
}

fn confirm(paused: &Paused) -> AssistantConfirmationRequest {
    AssistantConfirmationRequest {
        decision: AssistantConfirmationDecisionKind::Confirm,
        arguments: None,
        reason: None,
        preview_token: Some(paused.preview_token.clone()),
    }
}

async fn decide(client: &Client, paused: &Paused) -> (bool, Value) {
    let mut stream = client
        .decide_assistant_confirmation(
            &paused.conversation,
            &paused.confirmation_id,
            &confirm(paused),
        )
        .await
        .unwrap();
    finish(&mut stream).await
}

fn problem(error: Error) -> genaimage_api::ProblemDetails {
    match error {
        Error::Problem(problem) => *problem,
        other => panic!("expected a problem, got {other}"),
    }
}

fn preflight(run: &RunRecord) -> Value {
    serde_json::from_slice(
        &fs::read(PathBuf::from(&run.output_dir).join("preflight.json")).unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn a_confirmed_submission_pins_the_profile_and_links_the_character_in_provenance() {
    let (api, llm) = start().await;
    let client = client(&api);
    let character = create_character(&api).await;
    let mut arguments = run_arguments(&api);
    arguments["character"] = json!({"id": character, "spec_version": 1});
    let paused = pause_tool(&llm, &client, "submit_run", arguments.clone()).await;
    assert_eq!(paused.preview["checkpoint_profile"]["id"], "base");
    assert_eq!(
        value(&paused.preview, "cfg")["source"],
        "checkpoint_profile"
    );
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 0);

    let (ok, result) = decide(&client, &paused).await;
    assert!(ok, "{result}");
    let run_id = result["run_id"].as_str().unwrap();
    assert_eq!(result["status"], "queued");
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 1);
    let run = api.core.get_run(run_id).unwrap();
    assert_eq!(run.character.as_ref().unwrap().id, character);
    assert_eq!(run.character.as_ref().unwrap().spec_version, 1);
    let recorded = preflight(&run);
    assert_eq!(recorded["checkpoint_profile"], "base");
    assert_eq!(
        recorded["checkpoint_profile_revision"],
        arguments["checkpoint_profile_revision"]
    );
    assert_eq!(
        recorded["character"],
        json!({"id": character, "spec_version": 1})
    );
    let graph = api.fake.submitted_graph.lock().unwrap().clone().unwrap();
    assert_eq!(graph["3"]["inputs"]["seed"], json!(9007199254740993_u64));
    assert_eq!(
        graph["3"]["inputs"]["steps"], 30,
        "the preset beats the profile"
    );
    assert_eq!(
        graph["3"]["inputs"]["cfg"].to_string(),
        "2.0",
        "the profile beats the default"
    );
    assert_eq!(graph["3"]["inputs"]["shift"].to_string(), "-0.0");
    let connection = rusqlite::Connection::open(api.core.config().state_database.clone()).unwrap();
    let key: String = connection
        .query_row("SELECT key FROM run_submission_keys", [], |row| row.get(0))
        .unwrap();
    assert_eq!(
        key, paused.confirmation_id,
        "the confirmation is the idempotency key"
    );
}

#[tokio::test]
async fn a_profile_revision_is_not_mistaken_for_an_upload_in_chat_or_in_an_edit() {
    let (api, llm) = start().await;
    let client = client(&api);
    let arguments = run_arguments(&api);
    let revision = arguments["checkpoint_profile_revision"].as_str().unwrap();
    assert!(revision.starts_with("sha256:") && revision.len() == "sha256:".len() + 64);

    let conversation = create_conversation(&client).await;
    llm.set_scripts([
        tool_script("call", "propose_run", arguments.clone()),
        text_script("done"),
    ]);
    let mut stream = client
        .send_assistant_message(&conversation, &message("propose"))
        .await
        .unwrap();
    let (ok, result) = finish(&mut stream).await;
    assert!(ok, "propose_run was refused as an upload: {result}");
    assert_eq!(result["checkpoint_profile"]["id"], "base");

    let paused = pause_tool(&llm, &client, "submit_run", arguments.clone()).await;
    assert_eq!(paused.preview["checkpoint_profile"]["id"], "base");
    let mut edited = arguments.clone();
    edited["parameters"]["seed"] = json!(11);
    let reviewed = client
        .preview_assistant_confirmation(
            &paused.conversation,
            &paused.confirmation_id,
            &AssistantConfirmationPreviewRequest {
                arguments: edited.clone(),
            },
        )
        .await
        .expect("the preview of an edit that keeps the profile revision");
    assert_eq!(
        reviewed.preview.as_ref().unwrap()["checkpoint_profile"]["id"],
        "base"
    );
    let mut stream = client
        .decide_assistant_confirmation(
            &paused.conversation,
            &paused.confirmation_id,
            &AssistantConfirmationRequest {
                decision: AssistantConfirmationDecisionKind::Edit,
                arguments: Some(edited),
                reason: None,
                preview_token: Some(reviewed.preview_token),
            },
        )
        .await
        .expect("the edit decision is not refused as an upload");
    let (ok, result) = finish(&mut stream).await;
    assert!(ok, "{result}");
    assert_eq!(result["status"], "queued");
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_profile_revision_that_changed_after_review_is_refused_at_decision_time() {
    let (api, llm) = start().await;
    let client = client(&api);
    let paused = pause_tool(&llm, &client, "submit_run", run_arguments(&api)).await;
    let path = pack_dir(&api).join("checkpoints.toml");
    fs::write(&path, PROFILES.replace("steps = 28", "steps = 29")).unwrap();

    let error = client
        .decide_assistant_confirmation(
            &paused.conversation,
            &paused.confirmation_id,
            &confirm(&paused),
        )
        .await
        .err()
        .expect("a changed profile must be refused");
    let problem = problem(error);
    assert_eq!(problem.status, StatusCode::CONFLICT.as_u16(), "{problem:?}");
    assert!(problem
        .preview
        .as_ref()
        .is_some_and(|preview| preview["valid"] == false));
    nothing_was_submitted(&api);
    let audit = client
        .assistant_tool_calls(
            &paused.conversation,
            &genaimage_api::AssistantToolAuditQuery::default(),
        )
        .await
        .unwrap();
    assert!(audit.tool_calls.iter().any(|row| {
        row.confirmation_id.as_deref() == Some(paused.confirmation_id.as_str())
            && row.confirmation_status.as_deref() == Some("pending")
    }));
}

#[tokio::test]
async fn an_interrupted_invocation_settles_as_outcome_unknown_and_is_never_replayed() {
    let (api, llm) = start().await;
    let client = client(&api);
    let queued = api.core.submit(plain_request(&api)).await.unwrap();
    for (tool_name, arguments) in [
        ("submit_run", run_arguments(&api)),
        ("cancel_run", json!({"run_id": queued.id})),
    ] {
        let paused = pause_tool(&llm, &client, tool_name, arguments).await;
        let connection =
            rusqlite::Connection::open(api.core.config().state_database.clone()).unwrap();
        connection.execute(
            "UPDATE assistant_tool_confirmations SET status = 'invoking', decision = 'confirm', effective_arguments_json = proposed_arguments_json, decided_at = created_at WHERE id = ?1",
            [&paused.confirmation_id],
        ).unwrap();
        drop(connection);
        let detail = client
            .assistant_conversation(
                &paused.conversation,
                &genaimage_api::AssistantConversationDetailQuery::default(),
            )
            .await
            .unwrap();
        assert!(
            matches!(
                &detail.messages.last().unwrap().content,
                genaimage_api::AssistantChatMessage::Tool { result, .. }
                    if result["ok"] == false && result["error"].as_str().unwrap().starts_with("Outcome unknown.")
            ),
            "{tool_name}"
        );
        let error = client
            .decide_assistant_confirmation(
                &paused.conversation,
                &paused.confirmation_id,
                &confirm(&paused),
            )
            .await
            .err()
            .expect("an outcome_unknown confirmation must not replay");
        assert_eq!(problem(error).status, StatusCode::CONFLICT.as_u16());
    }
    assert_eq!(
        api.fake.prompt_calls.load(Ordering::SeqCst),
        1,
        "only the setup run"
    );
    assert_eq!(api.fake.interrupt_calls.load(Ordering::SeqCst), 0);
    assert_eq!(api.fake.delete_calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        api.core.get_run(&queued.id).unwrap().status,
        RunStatus::Queued
    );
}

fn plain_request(api: &ApiHarness) -> RunRequest {
    RunRequest {
        workflow: "gen-flow".into(),
        preset: None,
        parameters: [("checkpoint".to_owned(), json!(CHECKPOINT))].into(),
        version: None,
        workflow_revision: Some(workflow_revision(api, "gen-flow")),
        checkpoint_profile: None,
        checkpoint_profile_revision: None,
        character: None,
    }
}

#[tokio::test]
async fn cancel_run_asks_for_confirmation_and_never_claims_a_cancellation_that_is_unconfirmed() {
    for running in [false, true] {
        let (api, llm) = start().await;
        let client = client(&api);
        api.fake.running.store(running, Ordering::SeqCst);
        let run = api.core.submit(plain_request(&api)).await.unwrap();
        let paused = pause_tool(&llm, &client, "cancel_run", json!({"run_id": run.id})).await;
        assert_eq!(paused.preview["run_id"], run.id);
        assert_eq!(paused.preview["workflow_id"], "gen-flow");
        assert_eq!(paused.preview["status"], "queued");
        assert_eq!(api.fake.interrupt_calls.load(Ordering::SeqCst), 0);
        assert_eq!(api.fake.delete_calls.load(Ordering::SeqCst), 0);

        let (ok, result) = decide(&client, &paused).await;
        assert!(ok, "{result}");
        assert_eq!(result["status"], "cancelling");
        assert_eq!(result["cancellation_requested"], true);
        assert_eq!(result["cancelled"], false);
        assert!(result["note"]
            .as_str()
            .unwrap()
            .contains("do not say it is cancelled"));
        assert_eq!(
            api.fake.interrupt_calls.load(Ordering::SeqCst),
            usize::from(running)
        );
        assert_eq!(
            api.fake.delete_calls.load(Ordering::SeqCst),
            usize::from(!running)
        );
        assert_eq!(
            api.core.get_run(&run.id).unwrap().status,
            RunStatus::Cancelling
        );
    }
}

#[tokio::test]
async fn cancel_run_refuses_finished_and_unknown_runs_and_a_status_that_changed() {
    let (api, llm) = start().await;
    let client = client(&api);
    let run = api.core.submit(plain_request(&api)).await.unwrap();
    let paused = pause_tool(&llm, &client, "cancel_run", json!({"run_id": run.id})).await;

    api.fake.complete.store(true, Ordering::SeqCst);
    let reconciled = api.core.reconcile(&run.id).await.unwrap().run;
    assert_eq!(reconciled.status, RunStatus::Completed);
    let error = problem(
        client
            .decide_assistant_confirmation(
                &paused.conversation,
                &paused.confirmation_id,
                &confirm(&paused),
            )
            .await
            .err()
            .expect("a stale cancellation must be refused"),
    );
    assert_eq!(
        error.status,
        StatusCode::UNPROCESSABLE_ENTITY.as_u16(),
        "{error:?}"
    );
    assert!(
        error
            .detail
            .contains("already completed and cannot be cancelled"),
        "{}",
        error.detail
    );

    let arguments = json!({"run_id": run.id});
    let error = preview(&api, "cancel_run", &arguments)
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("already completed and cannot be cancelled"),
        "{error}"
    );
    let error = invoke(&api, "cancel_run", &arguments, Some("race"))
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("already completed and cannot be cancelled"),
        "{error}"
    );
    assert_eq!(api.fake.interrupt_calls.load(Ordering::SeqCst), 0);
    assert_eq!(api.fake.delete_calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        api.core.get_run(&run.id).unwrap().status,
        RunStatus::Completed
    );

    let missing = json!({"run_id": "run-missing"});
    let error = preview(&api, "cancel_run", &missing)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("was not found"), "{error}");
    let error = invoke(&api, "cancel_run", &missing, Some("key"))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("was not found"), "{error}");
    let error = invoke(&api, "cancel_run", &arguments, None)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("requires a confirmation ID"), "{error}");

    api.fake.complete.store(false, Ordering::SeqCst);
    let second = api.core.submit(plain_request(&api)).await.unwrap();
    api.core.cancel(&second.id).await.unwrap();
    let error = preview(&api, "cancel_run", &json!({"run_id": second.id}))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("already requested"), "{error}");
}

#[tokio::test]
async fn the_cancel_and_run_tools_require_confirmation_and_run_status_follows_a_cancellation() {
    let (api, llm) = start().await;
    let client = client(&api);
    for name in ["submit_run", "cancel_run"] {
        assert!(tool(&api, name).requires_confirmation(), "{name}");
    }
    assert!(!tool(&api, "propose_run").requires_confirmation());
    api.fake.running.store(true, Ordering::SeqCst);
    let run = api.core.submit(plain_request(&api)).await.unwrap();
    let paused = pause_tool(&llm, &client, "cancel_run", json!({"run_id": run.id})).await;
    let (ok, _) = decide(&client, &paused).await;
    assert!(ok);
    api.fake.cancellation_history.store(true, Ordering::SeqCst);
    llm.set_scripts([
        tool_script("status", "run_status", json!({"run_id": run.id})),
        text_script("cancelled"),
    ]);
    let mut stream = client
        .send_assistant_message(&paused.conversation, &message("is it cancelled?"))
        .await
        .unwrap();
    let (ok, status) = finish(&mut stream).await;
    assert!(ok);
    assert_eq!(status["status"], "cancelled");
}

const SDXL: &str = "sd_xl_base_1.0.safetensors";

fn node_inputs(graph: &Value, class: &str) -> Value {
    graph
        .as_object()
        .unwrap()
        .values()
        .find(|node| node["class_type"] == class)
        .unwrap_or_else(|| panic!("no {class} node"))["inputs"]
        .clone()
}

#[tokio::test]
async fn chat_only_character_portrait_reads_the_spec_then_submits_with_layout_profile_and_character(
) {
    let packs = fs::canonicalize(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../workflows/packs"
    ))
    .unwrap()
    .display()
    .to_string();
    let (api, llm) = start_with(&[("GENAIMAGE_PACKS", packs.as_str())]).await;
    *api.fake.object_info_override.lock().unwrap() = Some(json!({
        "CheckpointLoaderSimple": {}, "CLIPTextEncode": {}, "EmptyLatentImage": {},
        "KSampler": {}, "SaveImage": {}, "VAEDecode": {}
    }));
    let client = client(&api);
    let created: Value = api
        .request(Method::POST, "/api/v1/characters")
        .json(&json!({"name": "Mara", "spec": {
            "summary": "A lighthouse keeper", "style_notes": "Gouache", "palette": [],
            "views": ["front"],
            "elements": [{
                "id": "coat", "category": "clothing",
                "description": "A salt-stained yellow oilskin coat", "requirement": "mandatory"
            }]
        }}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let character = created["character"]["id"].as_str().unwrap().to_owned();
    let workflow = api
        .core
        .load_workflow_by_id("character-portrait")
        .unwrap()
        .unwrap();
    let profile = api
        .core
        .pack_of(&workflow)
        .unwrap()
        .checkpoint_profiles
        .into_iter()
        .find(|profile| profile.id == "sdxl-base")
        .unwrap();
    let arguments = json!({
        "workflow_id": "character-portrait",
        "workflow_revision": workflow.revision(),
        "preset": "portrait-2x3",
        "parameters": {"checkpoint": SDXL, "prompt": "Mara in her yellow oilskin coat"},
        "checkpoint_profile": "sdxl-base",
        "checkpoint_profile_revision": profile.revision(),
        "character": {"id": character, "spec_version": 1}
    });
    llm.set_scripts([
        tool_script(
            "spec",
            "get_character_spec",
            json!({"character_id": character}),
        ),
        tool_script(
            "inspect",
            "inspect_workflow",
            json!({"workflow_id": "character-portrait"}),
        ),
        tool_script("propose", "propose_run", arguments.clone()),
        tool_script("submit", "submit_run", arguments.clone()),
        text_script("Submitted."),
    ]);
    let conversation = create_conversation(&client).await;
    let mut stream = client
        .send_assistant_message(&conversation, &message("Draw Mara in a 2:3 portrait"))
        .await
        .unwrap();
    let mut results = Vec::new();
    let mut required = None;
    while let Some(event) = stream.next().await {
        match event.unwrap() {
            AssistantStreamEvent::ToolResult(event) => {
                assert!(event.ok, "{} failed: {:?}", event.tool, event.error);
                results.push((event.tool, event.result.unwrap()));
            }
            AssistantStreamEvent::ConfirmationRequired(event) => required = Some(event),
            AssistantStreamEvent::AwaitingConfirmation(_) => break,
            AssistantStreamEvent::Error(event) => panic!("assistant failed: {event:?}"),
            _ => {}
        }
    }
    let tools: Vec<_> = results.iter().map(|(tool, _)| tool.as_str()).collect();
    assert_eq!(
        tools,
        ["get_character_spec", "inspect_workflow", "propose_run"]
    );
    assert_eq!(results[0].1["complete"], true);
    assert_eq!(results[0].1["version"], 1);
    assert_eq!(
        results[2].1["checkpoint_profile"]["revision"],
        profile.revision()
    );
    assert_eq!(
        api.fake.prompt_calls.load(Ordering::SeqCst),
        0,
        "nothing runs before confirmation"
    );

    let required = required.expect("submit_run asks for confirmation");
    let preview = required.preview.clone().unwrap();
    for (parameter, expected, source) in [
        ("width", json!(832), "preset"),
        ("height", json!(1248), "preset"),
        ("steps", json!(30), "checkpoint_profile"),
        ("sampler_name", json!("dpmpp_2m"), "checkpoint_profile"),
        ("checkpoint", json!(SDXL), "user"),
        ("seed", json!(42), "default"),
    ] {
        let row = value(&preview, parameter);
        assert_eq!(
            (row["value"].clone(), row["source"].clone()),
            (expected, json!(source)),
            "{parameter}"
        );
    }
    assert_eq!(preview["character"]["spec_version"], 1);
    let paused = Paused {
        conversation,
        confirmation_id: required.confirmation_id,
        preview_token: required.preview_token,
        preview,
    };
    let (ok, submitted) = decide(&client, &paused).await;
    assert!(ok, "{submitted}");
    let run = api
        .core
        .get_run(submitted["run_id"].as_str().unwrap())
        .unwrap();
    assert_eq!(run.character.as_ref().unwrap().spec_version, 1);
    assert_eq!(
        preflight(&run)["checkpoint_profile_revision"],
        profile.revision()
    );
    let graph = api.fake.submitted_graph.lock().unwrap().clone().unwrap();
    let latent = node_inputs(&graph, "EmptyLatentImage");
    assert_eq!(
        (latent["width"].clone(), latent["height"].clone()),
        (json!(832), json!(1248))
    );
    let sampler = node_inputs(&graph, "KSampler");
    assert_eq!(sampler["steps"], 30);
    assert_eq!(sampler["cfg"].to_string(), "7.0");
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 1);
}

fn state_database(api: &ApiHarness) -> rusqlite::Connection {
    rusqlite::Connection::open(api.core.config().state_database.clone()).unwrap()
}

#[tokio::test]
async fn a_chat_submitted_run_is_monitored_to_completion_without_run_status() {
    let (api, llm) = start().await;
    let client = client(&api);
    let mut events = api.core.events().subscribe();
    let paused = pause_tool(&llm, &client, "submit_run", run_arguments(&api)).await;
    let (ok, result) = decide(&client, &paused).await;
    assert!(ok, "{result}");
    let run_id = result["run_id"].as_str().unwrap().to_owned();
    assert_eq!(result["status"], "queued");

    api.fake.complete.store(true, Ordering::SeqCst);
    let mut kinds = Vec::new();
    loop {
        let envelope =
            ApiHarness::await_event(&mut events, std::time::Duration::from_secs(10), |_| true)
                .await;
        let (belongs, kind) = match &envelope.event {
            Event::RunQueued { run }
            | Event::RunStarted { run }
            | Event::RunProgress { run, .. }
            | Event::RunCompleted { run } => (run.id == run_id, envelope.event.kind()),
            Event::RunOutput { run_id: id, .. } => (*id == run_id, envelope.event.kind()),
            _ => (false, ""),
        };
        if belongs {
            kinds.push(kind);
            if kind == "run_completed" {
                break;
            }
        }
    }
    assert!(kinds.contains(&"run_output"), "{kinds:?}");
    let run = api.core.get_run(&run_id).unwrap();
    assert_eq!(run.status, RunStatus::Completed);
    assert!(!api.core.repository().outputs(&run_id).unwrap().is_empty());
}

async fn wait_for_status(api: &ApiHarness, run_id: &str, status: RunStatus) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while api.core.get_run(run_id).unwrap().status != status {
        assert!(
            std::time::Instant::now() < deadline,
            "run {run_id} did not reach {status:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_queued_run_that_never_published_an_event_is_found_by_the_resync_scan() {
    let (api, _llm) = start().await;
    let first = invoke(&api, "submit_run", &run_arguments(&api), Some("resync"))
        .await
        .unwrap();
    let run_id = first["run_id"].as_str().unwrap().to_owned();
    api.fake.complete.store(true, Ordering::SeqCst);
    wait_for_status(&api, &run_id, RunStatus::Completed).await;

    // The run goes back to queued behind the bus's back: no event announces it.
    state_database(&api)
        .execute(
            "UPDATE runs SET status = 'queued', error = NULL WHERE id = ?1",
            [&run_id],
        )
        .unwrap();
    assert_eq!(api.core.get_run(&run_id).unwrap().status, RunStatus::Queued);
    api.core.events().invalidate();
    wait_for_status(&api, &run_id, RunStatus::Completed).await;
}

#[tokio::test]
async fn a_replay_returns_the_recorded_run_even_after_the_workflow_changed() {
    let (api, _llm) = start().await;
    let arguments = run_arguments(&api);
    let first = invoke(&api, "submit_run", &arguments, Some("replayed"))
        .await
        .unwrap();
    let manifest = pack_dir(&api).join("wf.genaimage.json");
    let changed = fs::read_to_string(&manifest)
        .unwrap()
        .replace("Tall canvas", "Taller canvas");
    fs::write(&manifest, changed).unwrap();
    assert_ne!(
        workflow_revision(&api, "gen-flow"),
        arguments["workflow_revision"]
    );
    let stale = invoke(&api, "submit_run", &arguments, Some("another"))
        .await
        .unwrap_err()
        .to_string();
    assert!(stale.contains("changed since"), "{stale}");

    let second = invoke(&api, "submit_run", &arguments, Some("replayed"))
        .await
        .unwrap();
    assert_eq!(second["run_id"], first["run_id"]);
    assert_eq!(second["replayed"], true);
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 1);
    assert_eq!(api.core.list_runs(10).unwrap().len(), 1);
}

#[tokio::test]
async fn a_replay_of_a_submission_still_in_flight_is_in_progress_never_success() {
    let (api, _llm) = start().await;
    let arguments = run_arguments(&api);
    let first = invoke(&api, "submit_run", &arguments, Some("in-flight"))
        .await
        .unwrap();
    assert_eq!(first["in_progress"], false);
    state_database(&api)
        .execute(
            "UPDATE runs SET status = 'submitting', uses_submission_lock = 0 WHERE id = ?1",
            [first["run_id"].as_str().unwrap()],
        )
        .unwrap();
    let second = invoke(&api, "submit_run", &arguments, Some("in-flight"))
        .await
        .unwrap();
    assert_eq!(second["run_id"], first["run_id"]);
    assert_eq!(second["status"], "submitting");
    assert_eq!(second["in_progress"], true);
    assert_eq!(second["replayed"], true);
    assert!(second["note"].as_str().unwrap().contains("run_status"));
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_failure_after_the_run_was_reserved_names_the_run_and_says_not_to_resubmit() {
    let (api, _llm) = start().await;
    state_database(&api)
        .execute_batch(
            "CREATE TRIGGER refuse_run_created BEFORE INSERT ON run_events
             WHEN NEW.event_type = 'run_created'
             BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .unwrap();
    let error = invoke(
        &api,
        "submit_run",
        &run_arguments(&api),
        Some("half-written"),
    )
    .await
    .unwrap_err()
    .to_string();
    let runs = api.core.list_runs(10).unwrap();
    assert_eq!(runs.len(), 1, "{error}");
    assert!(error.contains(&runs[0].id), "{error}");
    assert!(error.contains("Do not resubmit"), "{error}");
    assert!(error.contains("run_status"), "{error}");
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 0);

    let refused = invoke(
        &api,
        "submit_run",
        &json!({"workflow_id": "nope"}),
        Some("invalid"),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(!refused.contains("was written"), "{refused}");
}

#[tokio::test]
async fn an_unknown_submit_outcome_names_the_run_written_under_its_confirmation() {
    let (api, llm) = start().await;
    let client = client(&api);
    let arguments = run_arguments(&api);
    let mut messages = Vec::new();
    for written in [false, true] {
        let paused = pause_tool(&llm, &client, "submit_run", arguments.clone()).await;
        let run_id = if written {
            let result = invoke(
                &api,
                "submit_run",
                &arguments,
                Some(&paused.confirmation_id),
            )
            .await
            .unwrap();
            Some(result["run_id"].as_str().unwrap().to_owned())
        } else {
            None
        };
        state_database(&api).execute(
            "UPDATE assistant_tool_confirmations SET status = 'invoking', decision = 'confirm', effective_arguments_json = proposed_arguments_json, decided_at = created_at WHERE id = ?1",
            [&paused.confirmation_id],
        ).unwrap();
        let detail = client
            .assistant_conversation(
                &paused.conversation,
                &genaimage_api::AssistantConversationDetailQuery::default(),
            )
            .await
            .unwrap();
        let genaimage_api::AssistantChatMessage::Tool { result, .. } =
            &detail.messages.last().unwrap().content
        else {
            panic!("expected the settled tool message");
        };
        messages.push((run_id, result["error"].as_str().unwrap().to_owned()));
    }
    let (_, none_written) = &messages[0];
    assert!(
        none_written.starts_with("Outcome unknown."),
        "{none_written}"
    );
    assert!(none_written.contains("list_runs"), "{none_written}");
    let (run_id, written) = &messages[1];
    let run_id = run_id.as_ref().unwrap();
    assert!(written.contains(run_id.as_str()), "{written}");
    assert!(written.contains("Do not submit it again"), "{written}");
}

async fn preview_confirmed(api: &ApiHarness, arguments: Value) -> genaimage_core::Result<Value> {
    Ok(tool(api, "submit_variations")
        .preview_for("confirmation", &arguments)
        .await?
        .expect("a confirmation tool previews"))
}

fn variation_arguments(api: &ApiHarness, sweep: Value) -> Value {
    let mut arguments = run_arguments(api);
    arguments["parameters"]
        .as_object_mut()
        .unwrap()
        .remove("seed");
    arguments["sweep"] = sweep;
    arguments
}

fn derived_seed(confirmation_id: &str, candidate: usize) -> u64 {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!(
        "genaimage.variations.seed.v1\0{confirmation_id}\0{candidate}"
    ));
    u64::from_be_bytes(digest[..8].try_into().unwrap())
}

fn submitted_seeds(api: &ApiHarness) -> Vec<String> {
    api.fake
        .submitted_graphs
        .lock()
        .unwrap()
        .iter()
        .map(|graph| graph["3"]["inputs"]["seed"].to_string())
        .collect()
}

#[tokio::test]
async fn variations_show_every_item_and_the_seeds_that_run_are_the_seeds_that_were_shown() {
    let (api, llm) = start().await;
    let client = client(&api);
    let character = create_character(&api).await;
    let mut arguments = variation_arguments(&api, json!({"count": 4}));
    arguments["character"] = json!({"id": character, "spec_version": 1});
    let paused = pause_tool(&llm, &client, "submit_variations", arguments.clone()).await;
    nothing_was_submitted(&api);

    let expected: Vec<u64> = (0..4)
        .map(|candidate| derived_seed(&paused.confirmation_id, candidate))
        .collect();
    let preview = &paused.preview;
    assert_eq!(preview["item_count"], 4);
    assert_eq!(preview["sweep"]["kind"], "count");
    assert_eq!(preview["sweep"]["parameter"], "seed");
    assert_eq!(preview["sweep"]["generated"], true);
    assert!(preview["sweep"]["derivation"]
        .as_str()
        .unwrap()
        .contains("confirmation"));
    let shown: Vec<String> = preview["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["differs"]["seed"].to_string())
        .collect();
    assert_eq!(
        shown,
        expected.iter().map(u64::to_string).collect::<Vec<_>>(),
        "exact u64 values, derived from the confirmation ID"
    );
    assert_eq!(preview["checkpoint_profile"]["id"], "base");
    assert_eq!(preview["character"]["id"], character);
    let shared: Vec<(String, String)> = preview["shared_values"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["parameter"].as_str().unwrap().to_owned(),
                row["source"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert!(
        shared.contains(&("steps".into(), "preset".into())),
        "{shared:?}"
    );
    assert!(shared.contains(&("cfg".into(), "checkpoint_profile".into())));
    assert!(shared.contains(&("checkpoint".into(), "user".into())));
    assert!(shared.iter().all(|(name, _)| name != "seed"));

    // The preview of an edit keeps the seeds; an edit to fewer is a prefix.
    let reviewed = client
        .preview_assistant_confirmation(
            &paused.conversation,
            &paused.confirmation_id,
            &AssistantConfirmationPreviewRequest {
                arguments: arguments.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(reviewed.preview.as_ref(), Some(&paused.preview));
    assert_eq!(reviewed.preview_token, paused.preview_token);

    let (ok, result) = decide(&client, &paused).await;
    assert!(ok, "{result}");
    assert_eq!(result["state"], "submitted");
    assert_eq!(result["in_progress"], false);
    assert_eq!(result["replayed"], false);
    assert!(result["note"]
        .as_str()
        .unwrap()
        .contains("Check each run's status"));
    let items = result["items"].as_array().unwrap();
    assert_eq!(items.len(), 4);
    assert!(items.iter().all(|item| item["status"] == "queued"));
    assert_eq!(
        submitted_seeds(&api),
        expected.iter().map(u64::to_string).collect::<Vec<_>>()
    );
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 4);
    for item in items {
        let run = api.core.get_run(item["run_id"].as_str().unwrap()).unwrap();
        assert_eq!(run.character.as_ref().unwrap().id, character);
        assert_eq!(run.batch_id.as_deref(), result["batch_id"].as_str());
        let recorded = preflight(&run);
        assert_eq!(recorded["checkpoint_profile"], "base");
        assert_eq!(recorded["character"]["spec_version"], 1);
    }
    let connection = rusqlite::Connection::open(api.core.config().state_database.clone()).unwrap();
    let key: String = connection
        .query_row("SELECT idempotency_key FROM batches", [], |row| row.get(0))
        .unwrap();
    assert_eq!(key, paused.confirmation_id);
}

#[tokio::test]
async fn explicit_seeds_and_a_grid_keep_every_number_exactly() {
    let (api, _llm) = start().await;
    let seeds = variation_arguments(
        &api,
        json!({"seeds": [18446744073709551615_u64, 9007199254740993_u64, 0]}),
    );
    let shown = preview(&api, "submit_variations", &seeds).await.unwrap();
    assert_eq!(shown["sweep"]["generated"], false);
    assert_eq!(
        serde_json::to_string(&shown["sweep"]["values"]).unwrap(),
        "[18446744073709551615,9007199254740993,0]"
    );
    let result = invoke(&api, "submit_variations", &seeds, Some("seeds"))
        .await
        .unwrap();
    assert_eq!(result["items"].as_array().unwrap().len(), 3);
    assert_eq!(
        submitted_seeds(&api),
        ["18446744073709551615", "9007199254740993", "0"]
    );

    let grid = variation_arguments(
        &api,
        json!({"parameter": "cfg", "values": [2.0, 2.5, 3, -0.0]}),
    );
    let mut grid = grid;
    grid["parameters"]["seed"] = json!(5);
    let shown = preview(&api, "submit_variations", &grid).await.unwrap();
    assert_eq!(shown["sweep"]["kind"], "grid");
    assert_eq!(
        serde_json::to_string(&shown["sweep"]["values"]).unwrap(),
        "[2.0,2.5,3,-0.0]"
    );
    assert!(shown["shared_values"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["parameter"] != "cfg"));
    invoke(&api, "submit_variations", &grid, Some("grid"))
        .await
        .unwrap();
    let cfgs: Vec<String> = api
        .fake
        .submitted_graphs
        .lock()
        .unwrap()
        .iter()
        .skip(3)
        .map(|graph| graph["3"]["inputs"]["cfg"].to_string())
        .collect();
    assert_eq!(cfgs, ["2.0", "2.5", "3", "-0.0"]);
}

#[tokio::test]
async fn variations_are_capped_and_each_malformed_sweep_is_refused_before_anything_is_written() {
    let (api, llm) = start().await;
    let client = client(&api);
    let seeds: Vec<u64> = (1..=17).collect();
    let preview = |api: &ApiHarness, arguments: Value| {
        let tool = tool(api, "submit_variations");
        async move { tool.preview_for("confirmation", &arguments).await }
    };
    for sweep in [
        json!({"seeds": seeds}),
        json!({"count": 17}),
        json!({"count": 0}),
        json!({}),
        json!({"count": 2, "seeds": [1, 2]}),
        json!({"parameter": "cfg"}),
        json!({"parameter": "cfg", "values": [1.0, 1.0]}),
        json!({"seed_parameter": "steps", "count": 2}),
        json!({"parameter": "no_such_parameter", "values": [1]}),
    ] {
        let arguments = variation_arguments(&api, sweep.clone());
        let error = preview(&api, arguments.clone())
            .await
            .expect_err(&sweep.to_string());
        assert!(!error.to_string().is_empty());
        let error = invoke(&api, "submit_variations", &arguments, Some("refused"))
            .await
            .expect_err(&sweep.to_string());
        assert!(!error.to_string().is_empty(), "{sweep}");
    }
    let cap = preview_confirmed(&api, variation_arguments(&api, json!({"count": 16})))
        .await
        .unwrap();
    assert_eq!(cap["item_count"], 16);
    let error = preview_confirmed(&api, variation_arguments(&api, json!({"seeds": seeds})))
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("at most 16") && error.contains("17"),
        "{error}"
    );
    let mut overlap = variation_arguments(&api, json!({"count": 2}));
    overlap["parameters"]["seed"] = json!(5);
    let error = preview_confirmed(&api, overlap)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("also set in parameters"), "{error}");
    nothing_was_submitted(&api);
    assert!(api
        .core
        .list_batches(None, None, None)
        .await
        .unwrap()
        .0
        .is_empty());

    // Through the chat the schema itself refuses an oversized count.
    let conversation = create_conversation(&client).await;
    llm.set_scripts([
        tool_script(
            "call",
            "submit_variations",
            variation_arguments(&api, json!({"count": 17})),
        ),
        text_script("fewer, then"),
    ]);
    let mut stream = client
        .send_assistant_message(&conversation, &message("seventeen please"))
        .await
        .unwrap();
    let (ok, result) = finish(&mut stream).await;
    assert!(!ok, "{result}");
    nothing_was_submitted(&api);
}

#[tokio::test]
async fn retrying_a_variation_confirmation_gives_one_batch_and_never_resubmits() {
    let (api, _llm) = start().await;
    let arguments = variation_arguments(&api, json!({"count": 3}));
    let first = invoke(&api, "submit_variations", &arguments, Some("retry"))
        .await
        .unwrap();
    let second = invoke(&api, "submit_variations", &arguments, Some("retry"))
        .await
        .unwrap();
    assert_eq!(first["batch_id"], second["batch_id"]);
    assert_eq!(
        (&first["replayed"], &second["replayed"]),
        (&json!(false), &json!(true))
    );
    assert_eq!(first["items"], second["items"]);
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 3);
    assert_eq!(
        api.core
            .list_batches(None, None, None)
            .await
            .unwrap()
            .0
            .len(),
        1
    );
    assert_eq!(api.core.list_runs(10).unwrap().len(), 3);

    // The workflow moved on after the batch was recorded: the record still answers.
    let manifest = pack_dir(&api).join("wf.genaimage.json");
    fs::write(
        &manifest,
        fs::read_to_string(&manifest)
            .unwrap()
            .replace("Tall canvas", "Taller canvas"),
    )
    .unwrap();
    let third = invoke(&api, "submit_variations", &arguments, Some("retry"))
        .await
        .unwrap();
    assert_eq!(third["batch_id"], first["batch_id"]);
    assert_eq!(third["replayed"], true);
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 3);

    let mut other = arguments.clone();
    other["sweep"] = json!({"count": 2});
    let error = invoke(&api, "submit_variations", &other, Some("retry"))
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("different request") || error.contains("changed since"),
        "{error}"
    );
    let error = invoke(&api, "submit_variations", &arguments, None)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("requires a confirmation ID"), "{error}");
}

#[tokio::test]
async fn a_batch_that_did_not_fully_reach_the_queue_is_an_error_naming_what_was_written() {
    let (api, _llm) = start().await;
    api.fake.fail_submit_on_call.store(2, Ordering::SeqCst);
    let arguments = variation_arguments(&api, json!({"seeds": [1, 2, 3]}));
    let error = invoke(&api, "submit_variations", &arguments, Some("partial"))
        .await
        .unwrap_err()
        .to_string();
    let runs = api.core.list_runs(10).unwrap();
    assert!(!runs.is_empty());
    for run in &runs {
        assert!(error.contains(&run.id), "{error}");
    }
    assert!(
        error.contains("partial") || error.contains("failed"),
        "{error}"
    );
    assert!(
        error.contains("never submit the same variations again"),
        "{error}"
    );
}

#[tokio::test]
async fn an_interrupted_variation_invocation_settles_as_outcome_unknown_naming_its_batch() {
    let (api, llm) = start().await;
    let client = client(&api);
    for written in [false, true] {
        let arguments = variation_arguments(&api, json!({"count": 2}));
        let paused = pause_tool(&llm, &client, "submit_variations", arguments.clone()).await;
        let batch_id = if written {
            let result = invoke(
                &api,
                "submit_variations",
                &arguments,
                Some(&paused.confirmation_id),
            )
            .await
            .unwrap();
            Some(result["batch_id"].as_str().unwrap().to_owned())
        } else {
            None
        };
        state_database(&api).execute(
            "UPDATE assistant_tool_confirmations SET status = 'invoking', decision = 'confirm', effective_arguments_json = proposed_arguments_json, decided_at = created_at WHERE id = ?1",
            [&paused.confirmation_id],
        ).unwrap();
        let detail = client
            .assistant_conversation(
                &paused.conversation,
                &genaimage_api::AssistantConversationDetailQuery::default(),
            )
            .await
            .unwrap();
        let genaimage_api::AssistantChatMessage::Tool { result, .. } =
            &detail.messages.last().unwrap().content
        else {
            panic!("expected the settled tool message");
        };
        let message = result["error"].as_str().unwrap();
        assert!(message.starts_with("Outcome unknown."), "{message}");
        match batch_id {
            Some(id) => {
                assert!(message.contains(&id), "{message}");
                assert!(message.contains("Do not submit it again"), "{message}");
            }
            None => assert!(message.contains("No batch was found"), "{message}"),
        }
        let error = client
            .decide_assistant_confirmation(
                &paused.conversation,
                &paused.confirmation_id,
                &confirm(&paused),
            )
            .await
            .err()
            .expect("an outcome_unknown confirmation must not replay");
        assert_eq!(problem(error).status, StatusCode::CONFLICT.as_u16());
    }
    assert_eq!(
        api.fake.prompt_calls.load(Ordering::SeqCst),
        2,
        "only the written batch"
    );
}

#[tokio::test]
async fn a_profile_that_changed_after_review_refuses_the_variations_at_decision_time() {
    let (api, llm) = start().await;
    let client = client(&api);
    let paused = pause_tool(
        &llm,
        &client,
        "submit_variations",
        variation_arguments(&api, json!({"count": 2})),
    )
    .await;
    fs::write(
        pack_dir(&api).join("checkpoints.toml"),
        PROFILES.replace("steps = 28", "steps = 29"),
    )
    .unwrap();
    let error = problem(
        client
            .decide_assistant_confirmation(
                &paused.conversation,
                &paused.confirmation_id,
                &confirm(&paused),
            )
            .await
            .err()
            .expect("a changed profile must be refused"),
    );
    assert_eq!(error.status, StatusCode::CONFLICT.as_u16(), "{error:?}");
    nothing_was_submitted(&api);
    assert!(api
        .core
        .list_batches(None, None, None)
        .await
        .unwrap()
        .0
        .is_empty());
}

async fn submit_source(api: &ApiHarness, character: Option<&str>) -> RunRecord {
    let mut arguments = run_arguments(api);
    if let Some(character) = character {
        arguments["character"] = json!({"id": character, "spec_version": 1});
    }
    let result = invoke(api, "submit_run", &arguments, Some("source"))
        .await
        .unwrap();
    api.core
        .get_run(result["run_id"].as_str().unwrap())
        .unwrap()
}

fn rerun_changes(source: &RunRecord, changes: Value) -> Value {
    json!({"run_id": source.id, "changes": changes})
}

#[tokio::test]
async fn rerun_with_changes_shows_the_exact_diff_then_runs_the_changed_copy_pinned_to_the_source() {
    let (api, llm) = start().await;
    let client = client(&api);
    let character = create_character(&api).await;
    let source = submit_source(&api, Some(&character)).await;
    let arguments = rerun_changes(
        &source,
        json!({"cfg": 3.5, "seed": 18446744073709551615_u64}),
    );
    let paused = pause_tool(&llm, &client, "rerun_with_changes", arguments.clone()).await;
    assert_eq!(
        api.fake.prompt_calls.load(Ordering::SeqCst),
        1,
        "only the source"
    );

    let preview = &paused.preview;
    assert_eq!(preview["source_run"]["run_id"], source.id);
    assert_eq!(
        preview["workflow_revision"],
        source.workflow_revision().unwrap()
    );
    let diff = preview["diff"].as_array().unwrap();
    assert_eq!(diff.len(), 2, "{diff:?}");
    assert_eq!(diff[0]["parameter"], "cfg");
    assert_eq!(diff[0]["before"].to_string(), "2.0");
    assert_eq!(diff[0]["after"].to_string(), "3.5");
    assert_eq!(diff[0]["source"], "user");
    assert_eq!(diff[1]["parameter"], "seed");
    assert_eq!(diff[1]["before"].to_string(), "9007199254740993");
    assert_eq!(diff[1]["after"].to_string(), "18446744073709551615");
    assert_eq!(preview["checkpoint_profile"]["id"], "base");
    assert_eq!(
        preview["checkpoint_profile"]["revision"],
        profile_revision(&api, "base")
    );
    assert_eq!(preview["character"]["id"], character);
    assert_eq!(preview["character_source"], "source_run");
    assert_eq!(preview["character_change"], Value::Null);
    let steps = value(preview, "steps");
    assert_eq!(
        (steps["value"].clone(), steps["source"].clone()),
        (json!(30), json!("preset")),
        "unchanged values keep their sources"
    );
    assert_eq!(value(preview, "cfg")["source"], "user");

    let (ok, result) = decide(&client, &paused).await;
    assert!(ok, "{result}");
    assert_eq!(result["status"], "queued");
    assert_eq!(result["derived_from"], source.id);
    let run = api
        .core
        .get_run(result["run_id"].as_str().unwrap())
        .unwrap();
    assert_eq!(run.derived_from.as_deref(), Some(source.id.as_str()));
    assert_eq!(
        run.rerun_of, None,
        "a changed copy is not an identical re-run"
    );
    assert_eq!(run.workflow_revision(), source.workflow_revision());
    assert_eq!(run.character.as_ref().unwrap().id, character);
    let recorded = preflight(&run);
    assert_eq!(recorded["checkpoint_profile"], "base");
    assert_eq!(
        recorded["checkpoint_profile_revision"],
        profile_revision(&api, "base")
    );
    assert_eq!(recorded["character"]["spec_version"], 1);
    let graph = api.fake.submitted_graph.lock().unwrap().clone().unwrap();
    assert_eq!(graph["3"]["inputs"]["cfg"].to_string(), "3.5");
    assert_eq!(
        graph["3"]["inputs"]["seed"].to_string(),
        "18446744073709551615"
    );
    assert_eq!(graph["3"]["inputs"]["steps"], 30);
    assert_eq!(graph["3"]["inputs"]["shift"].to_string(), "-0.0");
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 2);
    let untouched = api.core.get_run(&source.id).unwrap();
    assert_eq!(untouched.derived_from, None);
    assert_eq!(untouched.status, source.status);

    api.fake.complete.store(true, Ordering::SeqCst);
    wait_for_status(&api, &run.id, RunStatus::Completed).await;
    let manifest: Value = serde_json::from_slice(
        &fs::read(PathBuf::from(&run.output_dir).join("run-manifest.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["derived_from"], source.id);
    assert!(manifest.get("rerun_of").is_none());
    let shown = api.core.repository().get(&run.id).unwrap();
    assert_eq!(shown.derived_from.as_deref(), Some(source.id.as_str()));
    let connection = state_database(&api);
    let key: String = connection
        .query_row(
            "SELECT key FROM run_submission_keys WHERE run_id = ?1",
            [&run.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(key, paused.confirmation_id);
}

#[tokio::test]
async fn a_changed_character_link_or_a_no_op_is_shown_or_refused_explicitly() {
    let (api, _llm) = start().await;
    let character = create_character(&api).await;
    let source = submit_source(&api, None).await;

    let mut link = rerun_changes(&source, json!({"seed": 5}));
    link["character"] = json!({"id": character, "spec_version": 1});
    let preview = preview(&api, "rerun_with_changes", &link).await.unwrap();
    assert_eq!(preview["character_source"], "argument");
    assert_eq!(
        preview["character_change"],
        json!({"before": null, "after": {"id": character, "spec_version": 1}})
    );

    for (arguments, expected) in [
        (rerun_changes(&source, json!({})), "changes is empty"),
        (
            rerun_changes(&source, json!({"steps": 30})),
            "leave every value",
        ),
        (
            rerun_changes(&source, json!({"no_such": 1})),
            "is not a parameter",
        ),
        (
            rerun_changes(&source, json!({"steps": 1000})),
            "above maximum",
        ),
        (
            json!({"run_id": "run-missing", "changes": {"seed": 1}}),
            "not found",
        ),
    ] {
        let error = preview_error(&api, &arguments).await;
        assert!(error.contains(expected), "{arguments}: {error}");
    }
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 1);
}

async fn preview_error(api: &ApiHarness, arguments: &Value) -> String {
    preview(api, "rerun_with_changes", arguments)
        .await
        .expect_err(&arguments.to_string())
        .to_string()
}

#[tokio::test]
async fn rerun_with_changes_refuses_when_the_workflow_or_the_profile_changed_since_the_source() {
    let (api, llm) = start().await;
    let client = client(&api);
    let source = submit_source(&api, None).await;
    let arguments = rerun_changes(&source, json!({"seed": 5}));
    let paused = pause_tool(&llm, &client, "rerun_with_changes", arguments.clone()).await;

    let manifest = pack_dir(&api).join("wf.genaimage.json");
    let original = fs::read_to_string(&manifest).unwrap();
    fs::write(&manifest, original.replace("Tall canvas", "Taller canvas")).unwrap();
    let error = preview_error(&api, &arguments).await;
    assert!(error.contains("changed since run"), "{error}");
    assert!(error.contains(&source.id), "{error}");
    assert!(error.contains("Propose a fresh run"), "{error}");
    let refused = problem(
        client
            .decide_assistant_confirmation(
                &paused.conversation,
                &paused.confirmation_id,
                &confirm(&paused),
            )
            .await
            .err()
            .expect("a changed workflow must refuse the decision"),
    );
    assert_eq!(refused.status, StatusCode::CONFLICT.as_u16(), "{refused:?}");
    let error = invoke(&api, "rerun_with_changes", &arguments, Some("after-change"))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("changed since run"), "{error}");
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 1);
    assert_eq!(api.core.list_runs(10).unwrap().len(), 1);

    fs::write(&manifest, original).unwrap();
    preview(&api, "rerun_with_changes", &arguments)
        .await
        .expect("the same workflow again is accepted");
    fs::write(
        pack_dir(&api).join("checkpoints.toml"),
        PROFILES.replace("steps = 28", "steps = 29"),
    )
    .unwrap();
    let error = preview_error(&api, &arguments).await;
    assert!(error.contains("checkpoint profile changed"), "{error}");
    let error = invoke(&api, "rerun_with_changes", &arguments, Some("profile"))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("checkpoint profile changed"), "{error}");
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 1);
    assert_eq!(api.core.list_runs(10).unwrap().len(), 1);
}

#[tokio::test]
async fn retrying_a_rerun_confirmation_gives_one_run_and_a_different_change_is_a_conflict() {
    let (api, _llm) = start().await;
    let source = submit_source(&api, None).await;
    let arguments = rerun_changes(&source, json!({"seed": 5}));
    let first = invoke(&api, "rerun_with_changes", &arguments, Some("again"))
        .await
        .unwrap();
    let second = invoke(&api, "rerun_with_changes", &arguments, Some("again"))
        .await
        .unwrap();
    assert_eq!(first["run_id"], second["run_id"]);
    assert_eq!(
        (&first["replayed"], &second["replayed"]),
        (&json!(false), &json!(true))
    );
    assert_eq!(second["derived_from"], source.id);
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 2);

    // The record answers even after the workflow moved on.
    let manifest = pack_dir(&api).join("wf.genaimage.json");
    fs::write(
        &manifest,
        fs::read_to_string(&manifest)
            .unwrap()
            .replace("Tall canvas", "Taller canvas"),
    )
    .unwrap();
    let third = invoke(&api, "rerun_with_changes", &arguments, Some("again"))
        .await
        .unwrap();
    assert_eq!(third["run_id"], first["run_id"]);

    let error = invoke(
        &api,
        "rerun_with_changes",
        &rerun_changes(&source, json!({"seed": 6})),
        Some("source"),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("different request") || error.contains("changed since"),
        "{error}"
    );
    let error = invoke(
        &api,
        "rerun_with_changes",
        &rerun_changes(&source, json!({"seed": 6})),
        Some("again"),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(!error.is_empty());
    assert_eq!(api.core.list_runs(10).unwrap().len(), 2);
}

#[tokio::test]
async fn a_failed_changed_copy_is_an_error_that_names_the_run_not_a_success() {
    let (api, _llm) = start().await;
    let source = submit_source(&api, None).await;
    api.fake.fail_submit_response.store(true, Ordering::SeqCst);
    let error = invoke(
        &api,
        "rerun_with_changes",
        &rerun_changes(&source, json!({"seed": 5})),
        Some("failing"),
    )
    .await
    .unwrap_err()
    .to_string();
    let derived: Vec<RunRecord> = api
        .core
        .list_runs(10)
        .unwrap()
        .into_iter()
        .filter(|run| run.derived_from.is_some())
        .collect();
    assert_eq!(derived.len(), 1, "{error}");
    assert!(error.contains(&derived[0].id), "{error}");
    assert_ne!(derived[0].status, RunStatus::Queued);
}

async fn upload_image(api: &ApiHarness, shade: u8) -> String {
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(2, 2, image::Rgb([shade, 0, 0])))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let response = api
        .request(Method::POST, "/api/v1/uploads")
        .multipart(
            reqwest::multipart::Form::new().part(
                "file",
                reqwest::multipart::Part::bytes(png.into_inner())
                    .file_name("sketch.png")
                    .mime_str("image/png")
                    .unwrap(),
            ),
        )
        .send()
        .await
        .unwrap();
    let body: Value = response.json().await.unwrap();
    body["upload_id"].as_str().unwrap().to_owned()
}

fn add_image_input(api: &ApiHarness) {
    let dir = pack_dir(api);
    let graph_path = dir.join("workflow.api.json");
    let mut graph: Value = serde_json::from_slice(&fs::read(&graph_path).unwrap()).unwrap();
    graph["3"]["inputs"]["reference"] = json!("existing.png");
    fs::write(&graph_path, serde_json::to_vec(&graph).unwrap()).unwrap();
    let manifest_path = dir.join("wf.genaimage.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    manifest["parameters"]["reference"] = json!({
        "node": "3", "input": "reference", "kind": "image_upload", "required": false,
        "widget": "file"
    });
    fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
}

#[tokio::test]
async fn an_image_in_the_changes_must_be_attached_here_but_the_sources_own_image_is_carried() {
    let (api, llm) = start().await;
    let client = client(&api);
    add_image_input(&api);
    let chosen = upload_image(&api, 10).await;
    let attached = upload_image(&api, 11).await;
    let stranger = upload_image(&api, 12).await;
    let mut request = plain_request(&api);
    request.workflow_revision = Some(workflow_revision(&api, "gen-flow"));
    request.parameters.insert("reference".into(), json!(chosen));
    let source = api
        .core
        .submit_keyed("with-image".into(), request)
        .await
        .unwrap()
        .run;
    assert_eq!(source.status, RunStatus::Queued, "{:?}", source.error);

    // The source's own image needs no attachment in this conversation.
    let carried = preview(
        &api,
        "rerun_with_changes",
        &rerun_changes(&source, json!({"seed": 5})),
    )
    .await
    .unwrap();
    assert_eq!(
        carried["carried_image_inputs"],
        json!([{"parameter": "reference", "value": chosen}])
    );
    let uploads = tool(&api, "rerun_with_changes")
        .referenced_uploads(&rerun_changes(
            &source,
            json!({"seed": 5, "reference": stranger}),
        ))
        .await
        .unwrap();
    assert_eq!(uploads, std::slice::from_ref(&stranger));

    let conversation = create_conversation(&client).await;
    for (label, image) in [("never attached", stranger.clone())] {
        llm.set_scripts([
            tool_script(
                "call",
                "rerun_with_changes",
                rerun_changes(&source, json!({"reference": image})),
            ),
            text_script("sorry"),
        ]);
        let mut stream = client
            .send_assistant_message(&conversation, &message(label))
            .await
            .unwrap();
        let (ok, result) = finish(&mut stream).await;
        assert!(!ok, "{label}: {result}");
        assert!(
            result["error"]
                .as_str()
                .unwrap()
                .contains("not attached by the user in this conversation"),
            "{result}"
        );
    }
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 1);

    llm.set_scripts([
        tool_script(
            "call",
            "rerun_with_changes",
            rerun_changes(&source, json!({"reference": attached})),
        ),
        text_script("done"),
    ]);
    let mut stream = client
        .send_assistant_message(
            &conversation,
            &SendAssistantMessageRequest {
                content: vec![AssistantChatContent::Text("use this one".into())],
                attachments: vec![attached.clone()],
            },
        )
        .await
        .unwrap();
    let required = pause(&mut stream).await;
    let preview = required.preview.unwrap();
    assert_eq!(preview["diff"][0]["parameter"], "reference");
    assert_eq!(preview["diff"][0]["before"], chosen);
    assert_eq!(preview["diff"][0]["after"], attached);
    assert_eq!(preview["carried_image_inputs"], json!([]));
}

fn add_prompt_input(api: &ApiHarness) {
    let dir = pack_dir(api);
    let graph_path = dir.join("workflow.api.json");
    let mut graph: Value = serde_json::from_slice(&fs::read(&graph_path).unwrap()).unwrap();
    graph["3"]["inputs"]["prompt"] = json!("a lighthouse keeper");
    fs::write(&graph_path, serde_json::to_vec(&graph).unwrap()).unwrap();
    let manifest_path = dir.join("wf.genaimage.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    manifest["parameters"]["prompt"] = json!({
        "node": "3", "input": "prompt", "kind": "string", "default": "a lighthouse keeper"
    });
    fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
}

/// Sends one user message and pauses at the confirmation the scripted model asks for.
async fn ask(
    llm: &FakeLlmServer,
    client: &Client,
    conversation: &str,
    user: &str,
    tool: &str,
    arguments: Value,
) -> Paused {
    llm.set_scripts([tool_script(user, tool, arguments), text_script("done")]);
    let mut stream = client
        .send_assistant_message(conversation, &message(user))
        .await
        .unwrap();
    let required = pause(&mut stream).await;
    Paused {
        conversation: conversation.to_owned(),
        confirmation_id: required.confirmation_id,
        preview_token: required.preview_token,
        preview: required.preview.expect("a preview"),
    }
}

#[tokio::test]
async fn chat_only_variations_then_approve_one_then_make_it_darker() {
    let (api, llm) = start().await;
    let client = client(&api);
    add_prompt_input(&api);
    let character = create_character(&api).await;
    let link = json!({"id": character, "spec_version": 1});
    let conversation = create_conversation(&client).await;

    // "Give me three variations": the server generates the seeds the card shows.
    let mut variations = variation_arguments(&api, json!({"count": 3}));
    variations["character"] = link.clone();
    let paused = ask(
        &llm,
        &client,
        &conversation,
        "give me three variations",
        "submit_variations",
        variations,
    )
    .await;
    let shown: Vec<String> = paused.preview["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["differs"]["seed"].to_string())
        .collect();
    assert_eq!(shown.len(), 3);
    let (ok, batch) = decide(&client, &paused).await;
    assert!(ok, "{batch}");
    assert_eq!(batch["in_progress"], false);
    assert_eq!(submitted_seeds(&api), shown);
    let runs = batch["items"].as_array().unwrap();
    let last = runs[2]["run_id"].as_str().unwrap().to_owned();

    // Only the newest prompt completes in the fake; the user approves its image.
    api.fake.complete.store(true, Ordering::SeqCst);
    wait_for_status(&api, &last, RunStatus::Completed).await;
    let outputs: Value = api.get_json(&format!("/api/v1/outputs?run={last}")).await;
    let output = outputs["outputs"][0]["id"]
        .as_str()
        .or_else(|| outputs["outputs"][0]["output_id"].as_str())
        .expect("the completed run has an output")
        .to_owned();
    let approval = ask(
        &llm,
        &client,
        &conversation,
        "I like the last one",
        "decide_output",
        json!({"character_id": character, "output_id": output, "spec_version": 1, "decision": "approved"}),
    )
    .await;
    let (ok, decided) = decide(&client, &approval).await;
    assert!(ok, "{decided}");
    assert_eq!(
        api.fake.prompt_calls.load(Ordering::SeqCst),
        3,
        "an approval submits nothing"
    );

    // "Make it darker": the prompt of the approved run changes, nothing else does.
    api.fake.complete.store(false, Ordering::SeqCst);
    let darker = ask(
        &llm,
        &client,
        &conversation,
        "make it darker",
        "rerun_with_changes",
        json!({"run_id": last, "changes": {"prompt": "a lighthouse keeper, darker, moody night"}}),
    )
    .await;
    let diff = darker.preview["diff"].as_array().unwrap();
    assert_eq!(diff.len(), 1, "{diff:?}");
    assert_eq!(diff[0]["parameter"], "prompt");
    assert_eq!(diff[0]["before"], "a lighthouse keeper");
    assert_eq!(diff[0]["after"], "a lighthouse keeper, darker, moody night");
    assert_eq!(darker.preview["source_run"]["run_id"], last);
    assert_eq!(darker.preview["character"]["id"], character);
    assert_eq!(
        api.fake.prompt_calls.load(Ordering::SeqCst),
        3,
        "nothing ran before the decision"
    );
    let (ok, rerun) = decide(&client, &darker).await;
    assert!(ok, "{rerun}");
    assert_eq!(rerun["derived_from"], last);

    let new_run = api.core.get_run(rerun["run_id"].as_str().unwrap()).unwrap();
    let source = api.core.get_run(&last).unwrap();
    assert_eq!(new_run.derived_from.as_deref(), Some(last.as_str()));
    assert_eq!(new_run.workflow_revision(), source.workflow_revision());
    assert_eq!(new_run.character, source.character);
    assert_eq!(new_run.batch_id, None);
    let graph = api.fake.submitted_graph.lock().unwrap().clone().unwrap();
    assert_eq!(
        graph["3"]["inputs"]["prompt"],
        "a lighthouse keeper, darker, moody night"
    );
    assert_eq!(
        graph["3"]["inputs"]["seed"].to_string(),
        shown[2],
        "the seed of the approved variation is kept"
    );
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 4);
}

#[tokio::test]
async fn a_swept_parameter_also_set_in_parameters_is_refused_naming_it() {
    let (api, _llm) = start().await;
    for (sweep, parameter) in [
        (json!({"seeds": [1, 2]}), "seed"),
        (json!({"count": 2}), "seed"),
        (json!({"parameter": "cfg", "values": [1.5, 2.5]}), "cfg"),
    ] {
        let mut arguments = variation_arguments(&api, sweep.clone());
        arguments["parameters"][parameter] = json!(7);
        let error = preview_confirmed(&api, arguments.clone())
            .await
            .expect_err(&sweep.to_string())
            .to_string();
        assert!(
            error.contains(&format!("'{parameter}'")) && error.contains("also set in parameters"),
            "{error}"
        );
        assert!(
            invoke(&api, "submit_variations", &arguments, Some("overlap"))
                .await
                .is_err()
        );
    }
    nothing_was_submitted(&api);
}

#[tokio::test]
async fn variations_stop_unsent_when_the_server_is_shutting_down_and_say_what_was_written() {
    let (api, _llm) = start().await;
    api.state.begin_shutdown();
    let error = invoke(
        &api,
        "submit_variations",
        &variation_arguments(&api, json!({"seeds": [1, 2]})),
        Some("draining"),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(error.contains("interrupted"), "{error}");
    assert!(error.contains("batch"), "{error}");
    assert_eq!(
        api.fake.prompt_calls.load(Ordering::SeqCst),
        0,
        "nothing was sent while draining"
    );
}

#[tokio::test]
async fn a_refused_retry_under_a_recorded_confirmation_names_the_batch_written() {
    let (api, _llm) = start().await;
    let arguments = variation_arguments(&api, json!({"count": 2}));
    let first = invoke(&api, "submit_variations", &arguments, Some("named"))
        .await
        .unwrap();
    let error = invoke(
        &api,
        "submit_variations",
        &variation_arguments(&api, json!({"count": 0})),
        Some("named"),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(
        error.contains(first["batch_id"].as_str().unwrap()),
        "{error}"
    );
    assert!(error.contains("Do not resubmit"), "{error}");
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn the_source_completing_between_the_card_and_the_decision_does_not_stale_the_card() {
    let (api, llm) = start().await;
    let client = client(&api);
    let source = submit_source(&api, None).await;
    let paused = pause_tool(
        &llm,
        &client,
        "rerun_with_changes",
        rerun_changes(&source, json!({"seed": 5})),
    )
    .await;
    assert!(paused.preview["source_run"].get("status").is_none());
    api.fake.complete.store(true, Ordering::SeqCst);
    wait_for_status(&api, &source.id, RunStatus::Completed).await;
    api.fake.complete.store(false, Ordering::SeqCst);
    let (ok, result) = decide(&client, &paused).await;
    assert!(ok, "the unchanged proposal is still accepted: {result}");
    assert_eq!(result["derived_from"], source.id);
}

#[tokio::test]
async fn a_carried_image_that_changed_or_vanished_refuses_the_copy_and_writes_nothing() {
    let (api, _llm) = start().await;
    add_image_input(&api);
    let path = api.workspace().join("source.png");
    let write = |shade: u8| {
        image::RgbImage::from_pixel(2, 2, image::Rgb([shade, 0, 0]))
            .save(&path)
            .unwrap();
    };
    write(10);
    let mut request = plain_request(&api);
    request.workflow_revision = Some(workflow_revision(&api, "gen-flow"));
    request
        .parameters
        .insert("reference".into(), json!(path.display().to_string()));
    let source = api.core.submit(request).await.unwrap();
    assert_eq!(source.status, RunStatus::Queued, "{:?}", source.error);

    write(200);
    let arguments = rerun_changes(&source, json!({"seed": 5}));
    let error = preview_error(&api, &arguments).await;
    assert!(error.contains("missing or changed"), "{error}");
    assert!(error.contains("Attach the image again"), "{error}");
    let error = invoke(&api, "rerun_with_changes", &arguments, Some("moved"))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("missing or changed"), "{error}");
    fs::remove_file(&path).unwrap();
    assert!(preview_error(&api, &arguments)
        .await
        .contains("missing or changed"));
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 1);
    assert_eq!(api.core.list_runs(10).unwrap().len(), 1);

    // The same file as the source ran with is not reported as changed.
    write(10);
    let unchanged = preview_error(&api, &arguments).await;
    assert!(!unchanged.contains("missing or changed"), "{unchanged}");
}

#[tokio::test]
async fn a_rerun_carries_required_values_that_have_no_workflow_default() {
    let (api, _llm) = start().await;
    let manifest = pack_dir(&api).join("wf.genaimage.json");
    let text = fs::read_to_string(&manifest).unwrap();
    let required = text
        .replace(", \"default\": \"b.safetensors\"", "")
        .replace(", \"default\": 9007199254740993", "");
    assert_ne!(text, required, "the defaults must have been removed");
    fs::write(&manifest, required).unwrap();
    let source = submit_source(&api, None).await;

    let preview = preview(
        &api,
        "rerun_with_changes",
        &rerun_changes(&source, json!({"cfg": 3.5})),
    )
    .await
    .unwrap();
    assert_eq!(value(&preview, "checkpoint")["value"], json!(CHECKPOINT));
    assert_eq!(value(&preview, "cfg")["value"], json!(3.5));
}

async fn chat_error(
    llm: &FakeLlmServer,
    client: &Client,
    tool: &str,
    arguments: Value,
) -> (String, Vec<Value>) {
    let conversation = create_conversation(client).await;
    llm.set_scripts([
        tool_script("call", tool, arguments),
        text_script("I will correct that"),
    ]);
    let mut stream = client
        .send_assistant_message(&conversation, &message("go ahead"))
        .await
        .unwrap();
    let (ok, result) = finish(&mut stream).await;
    assert!(!ok, "{tool} should be refused: {result}");
    let requests = llm.recorded_requests();
    let last = requests.last().unwrap()["messages"]
        .as_array()
        .unwrap()
        .clone();
    (result["error"].as_str().unwrap().to_owned(), last)
}

fn model_saw(messages: &[Value], text: &str) -> bool {
    messages.iter().any(|message| {
        message["role"] == "tool"
            && message["content"]
                .as_str()
                .is_some_and(|content| content.contains(text))
    })
}

#[tokio::test]
async fn an_unknown_workflow_is_not_found_with_the_installed_ids_never_workflow_changed() {
    let (api, llm) = start().await;
    let client = client(&api);
    let mut run = run_arguments(&api);
    run["workflow_id"] = json!("painterly-concept-art");
    let mut variations = variation_arguments(&api, json!({"count": 2}));
    variations["workflow_id"] = json!("painterly-concept-art");
    for (tool, arguments) in [
        ("propose_run", run.clone()),
        ("submit_run", run),
        ("submit_variations", variations),
        (
            "inspect_workflow",
            json!({"workflow_id": "painterly-concept-art"}),
        ),
    ] {
        let (error, seen) = chat_error(&llm, &client, tool, arguments).await;
        assert!(
            error.contains("'painterly-concept-art' was not found")
                && error.contains("Installed workflow IDs: gen-flow"),
            "{tool}: {error}"
        );
        assert!(!error.contains("changed"), "{tool}: {error}");
        assert!(
            model_saw(&seen, "Installed workflow IDs: gen-flow"),
            "{tool}"
        );
    }
    nothing_was_submitted(&api);
}

#[tokio::test]
async fn a_known_workflow_with_another_revision_is_still_workflow_changed() {
    let (api, llm) = start().await;
    let mut run = run_arguments(&api);
    run["workflow_revision"] = json!("sha256:not-the-reviewed-one");
    let (error, _) = chat_error(&llm, &client(&api), "propose_run", run).await;
    assert_eq!(error, "The workflow changed since you reviewed it.");
}

#[tokio::test]
async fn a_checkpoint_missing_from_comfyui_is_refused_with_the_installed_choices() {
    let (api, llm) = start().await;
    let client = client(&api);
    let missing = json!("vae-faster_2.ckpt");
    let mut run = run_arguments(&api);
    run["parameters"]["checkpoint"] = missing.clone();
    run.as_object_mut().unwrap().remove("checkpoint_profile");
    run.as_object_mut()
        .unwrap()
        .remove("checkpoint_profile_revision");
    let mut variations = variation_arguments(&api, json!({"count": 2}));
    variations["parameters"]["checkpoint"] = missing.clone();
    variations
        .as_object_mut()
        .unwrap()
        .remove("checkpoint_profile");
    variations
        .as_object_mut()
        .unwrap()
        .remove("checkpoint_profile_revision");
    let mut plain = run_arguments(&api);
    plain["parameters"]["checkpoint"] = json!(CHECKPOINT);
    plain.as_object_mut().unwrap().remove("checkpoint_profile");
    plain
        .as_object_mut()
        .unwrap()
        .remove("checkpoint_profile_revision");
    let source = invoke(&api, "submit_run", &plain, Some("source"))
        .await
        .unwrap();
    let source = api
        .core
        .get_run(source["run_id"].as_str().unwrap())
        .unwrap();
    let rerun = rerun_changes(&source, json!({"checkpoint": missing}));
    let submitted_before = api.fake.prompt_calls.load(Ordering::SeqCst);
    for (tool, arguments) in [
        ("propose_run", run.clone()),
        ("submit_run", run),
        ("submit_variations", variations),
        ("rerun_with_changes", rerun),
    ] {
        let (error, seen) = chat_error(&llm, &client, tool, arguments).await;
        assert!(
            error.contains(
                "parameters.checkpoint: 'vae-faster_2.ckpt' is not an installed ckpt_name file"
            ) && error.contains("Installed choices: b.safetensors."),
            "{tool}: {error}"
        );
        assert!(
            model_saw(&seen, "Installed choices: b.safetensors."),
            "{tool}"
        );
    }
    assert_eq!(
        api.fake.prompt_calls.load(Ordering::SeqCst),
        submitted_before
    );
}

#[tokio::test]
async fn an_installed_checkpoint_is_verified_and_shown_in_the_proposal() {
    let (api, _llm) = start().await;
    let proposed = invoke(&api, "propose_run", &run_arguments(&api), None)
        .await
        .unwrap();
    assert_eq!(
        proposed["model_check"],
        json!({
            "status": "verified",
            "reason": null,
            "files": [{"parameter": "checkpoint", "value": CHECKPOINT}]
        })
    );
}

#[tokio::test]
async fn an_unreachable_comfyui_is_shown_as_not_performed_and_never_as_verified() {
    let (api, _llm) = start().await;
    api.fake
        .object_info_unavailable
        .store(true, Ordering::SeqCst);
    let proposed = invoke(&api, "propose_run", &run_arguments(&api), None)
        .await
        .unwrap();
    let check = &proposed["model_check"];
    assert_eq!(check["status"], "not_performed", "{check}");
    assert!(check["reason"]
        .as_str()
        .is_some_and(|reason| !reason.is_empty()));
    let error = invoke(
        &api,
        "submit_run",
        &run_arguments(&api),
        Some("confirmation"),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(error.contains("ComfyUI"), "{error}");
    nothing_was_submitted(&api);
}

#[tokio::test]
async fn submission_refuses_a_checkpoint_that_vanished_after_review_and_writes_nothing() {
    let (api, _llm) = start().await;
    let mut request = plain_request(&api);
    request
        .parameters
        .insert("checkpoint".into(), json!("vanished.safetensors"));
    let error = api
        .core
        .submit_keyed("key".into(), request)
        .await
        .err()
        .expect("a missing checkpoint is refused")
        .to_string();
    assert!(
        error.contains("'vanished.safetensors' is not an installed ckpt_name file")
            && error.contains("Installed choices: b.safetensors."),
        "{error}"
    );
    nothing_was_submitted(&api);
}

fn add_loader(api: &ApiHarness, class: &str, input: &str, parameter: &str, installed: &[&str]) {
    let dir = pack_dir(api);
    let graph_path = dir.join("workflow.api.json");
    let mut graph: Value = serde_json::from_str(&fs::read_to_string(&graph_path).unwrap()).unwrap();
    graph[parameter] = json!({"class_type": class, "inputs": {input: installed[0]}});
    fs::write(&graph_path, graph.to_string()).unwrap();
    let manifest_path = dir.join("wf.genaimage.json");
    let mut manifest: Value =
        serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    manifest["parameters"][parameter] =
        json!({"node": parameter, "input": input, "kind": "string", "default": installed[0]});
    fs::write(&manifest_path, manifest.to_string()).unwrap();
    api.fake
        .object_info_override
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()[class] = json!({"input": {"required": {input: [installed, {}]}}});
}

#[tokio::test]
async fn a_lora_only_loader_is_checked_and_an_uncovered_loader_is_not_performed() {
    let (api, _llm) = start().await;
    add_loader(
        &api,
        "LoraLoaderModelOnly",
        "lora_name",
        "lora",
        &["style.safetensors"],
    );
    let mut arguments = run_arguments(&api);
    arguments["parameters"]["lora"] = json!("ghost.safetensors");
    let error = invoke(&api, "propose_run", &arguments, None)
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("parameters.lora: 'ghost.safetensors' is not an installed lora_name file")
            && error.contains("Installed choices: style.safetensors."),
        "{error}"
    );
    arguments["parameters"]["lora"] = json!("style.safetensors");
    let proposed = invoke(&api, "propose_run", &arguments, None).await.unwrap();
    assert_eq!(proposed["model_check"]["status"], "verified");

    add_loader(
        &api,
        "FancyModelLoader",
        "weights_name",
        "weights",
        &["w.safetensors"],
    );
    let proposed = invoke(&api, "propose_run", &run_arguments(&api), None)
        .await
        .unwrap();
    let check = &proposed["model_check"];
    assert_eq!(check["status"], "not_performed", "{check}");
    assert!(check["reason"]
        .as_str()
        .unwrap()
        .contains("loader class FancyModelLoader not covered"));
}

#[tokio::test]
async fn the_not_performed_reason_is_stable_text_without_transport_detail() {
    let (api, _llm) = start().await;
    api.fake
        .object_info_unavailable
        .store(true, Ordering::SeqCst);
    let first = invoke(&api, "propose_run", &run_arguments(&api), None)
        .await
        .unwrap();
    assert_eq!(
        first["model_check"]["reason"],
        "ComfyUI could not be asked for its model lists."
    );
}

#[tokio::test]
async fn a_batch_recorded_under_a_confirmation_replays_after_its_checkpoint_vanished() {
    let (api, _llm) = start().await;
    let arguments = variation_arguments(&api, json!({"count": 2}));
    let first = invoke(&api, "submit_variations", &arguments, Some("variations"))
        .await
        .unwrap();
    *api.fake.object_info_override.lock().unwrap() = Some(json!({
        "KSampler": {},
        "SaveImage": {},
        "CheckpointLoaderSimple": {"input": {"required": {"ckpt_name": [["other.safetensors"], {}]}}}
    }));
    let replay = invoke(&api, "submit_variations", &arguments, Some("variations"))
        .await
        .unwrap();
    assert_eq!(replay["batch_id"], first["batch_id"]);
    assert_eq!(replay["replayed"], true);
}

#[tokio::test]
async fn a_workflow_deleted_between_the_card_and_the_decision_is_a_conflict_with_a_replacement() {
    let (api, llm) = start().await;
    let client = client(&api);
    let paused = pause_tool(&llm, &client, "submit_run", run_arguments(&api)).await;
    fs::remove_dir_all(pack_dir(&api)).unwrap();
    let error = client
        .decide_assistant_confirmation(
            &paused.conversation,
            &paused.confirmation_id,
            &confirm(&paused),
        )
        .await
        .err()
        .expect("the decision is refused");
    let problem = problem(error);
    assert_eq!(problem.status, 409, "{problem:?}");
    assert!(
        problem.detail.contains("was not found"),
        "{}",
        problem.detail
    );
    nothing_was_submitted(&api);
}

#[tokio::test]
async fn the_runs_api_refuses_a_missing_checkpoint_and_an_unknown_workflow_with_problems() {
    let (api, _llm) = start().await;
    let post = |key: &'static str, body: Value| {
        api.request(Method::POST, "/api/v1/runs")
            .header("Idempotency-Key", key)
            .json(&body)
            .send()
    };
    let revision = workflow_revision(&api, "gen-flow");
    let missing = post(
        "missing",
        json!({"workflow": "gen-flow", "workflow_revision": revision,
               "parameters": {"checkpoint": "vae-faster_2.ckpt"}}),
    )
    .await
    .unwrap();
    assert_eq!(missing.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let problem: Value = missing.json().await.unwrap();
    let detail = problem["detail"].as_str().unwrap();
    assert!(
        detail.contains("'vae-faster_2.ckpt'")
            && detail.contains("Installed choices: b.safetensors."),
        "{problem}"
    );

    let unknown = post(
        "unknown",
        json!({"workflow": "painterly-concept-art", "workflow_revision": revision, "parameters": {}}),
    )
    .await
    .unwrap();
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    let problem: Value = unknown.json().await.unwrap();
    assert_eq!(problem["type"], "urn:genaimage:problem:workflow-not-found");
    assert!(problem["detail"]
        .as_str()
        .unwrap()
        .contains("Installed workflow IDs: gen-flow"));
    nothing_was_submitted(&api);
}

#[tokio::test]
async fn a_checkpoint_deleted_between_the_card_and_the_decision_is_a_conflict_with_a_replacement() {
    let (api, llm) = start().await;
    let client = client(&api);
    let paused = pause_tool(&llm, &client, "submit_run", run_arguments(&api)).await;
    *api.fake.object_info_override.lock().unwrap() = Some(json!({
        "KSampler": {},
        "SaveImage": {},
        "CheckpointLoaderSimple": {"input": {"required": {"ckpt_name": [["other.safetensors"], {}]}}}
    }));
    let error = client
        .decide_assistant_confirmation(
            &paused.conversation,
            &paused.confirmation_id,
            &confirm(&paused),
        )
        .await
        .err()
        .expect("the decision is refused");
    let problem = problem(error);
    assert_eq!(problem.status, 409, "{problem:?}");
    assert!(
        problem
            .detail
            .contains("Installed choices: other.safetensors."),
        "{}",
        problem.detail
    );
    nothing_was_submitted(&api);
}
