mod common;

use std::{io::Cursor, sync::atomic::Ordering};

use common::{install_workflow, ApiHarness};
use futures_util::StreamExt;
use genaimage_api::{
    client::{AssistantStreamEvent, Client, Error},
    AssistantChatContent, AssistantConfirmationDecisionKind, AssistantConfirmationPreviewRequest,
    AssistantConfirmationRequest, AssistantConfirmationTier, AssistantToolAuditQuery,
    CreateAssistantConversationRequest, SendAssistantMessageRequest,
};
use genaimage_core::{
    assistant::tools::builtin_assistant_tools, AssistantTool, ConfirmationTier, HarnessError,
    LlmRoles, ToolContext,
};
use genaimage_test_support::{FakeLlmEvent, FakeLlmScript, FakeLlmServer, FakeToolCallDelta};
use reqwest::{multipart, Method, StatusCode};
use serde_json::{json, Value};

const TEXT_MODEL: &str = "assistant-text";
const VISION_MODEL: &str = "assistant-vision";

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

async fn start() -> (ApiHarness, FakeLlmServer) {
    let llm = FakeLlmServer::start(text_script("ready")).await;
    let llm_url = llm.base_url();
    let api = ApiHarness::start_with_builtin_assistant_tools(
        5,
        &[
            ("GENAIMAGE_LLM_URL", llm_url.as_str()),
            ("GENAIMAGE_LLM_TEXT_MODEL", TEXT_MODEL),
            ("GENAIMAGE_LLM_VISION_MODEL", VISION_MODEL),
        ],
    )
    .await;
    (api, llm)
}

fn tool(api: &ApiHarness, name: &str) -> std::sync::Arc<dyn AssistantTool> {
    builtin_assistant_tools(
        api.core.clone(),
        LlmRoles::new(&api.core.config().llm, None),
    )
    .into_iter()
    .find(|tool| tool.name() == name)
    .unwrap_or_else(|| panic!("no tool {name}"))
}

async fn preview(api: &ApiHarness, name: &str, arguments: Value) -> Result<Value, HarnessError> {
    Ok(tool(api, name)
        .preview(&arguments)
        .await?
        .expect("a compact tool previews"))
}

async fn confirmed(
    api: &ApiHarness,
    name: &str,
    confirmation_id: &str,
    arguments: Value,
) -> Result<Value, HarnessError> {
    tool(api, name)
        .invoke(
            ToolContext {
                conversation_id: "c".into(),
                tool_call_id: "t".into(),
                confirmation_id: Some(confirmation_id.into()),
            },
            arguments,
        )
        .await
}

fn spec() -> Value {
    json!({
        "summary": "A lighthouse keeper",
        "elements": [
            {"id": "hat", "category": "clothing", "description": "Yellow sou'wester", "requirement": "mandatory"},
            {"id": "coat", "category": "clothing", "description": "Oilskin coat", "requirement": "flexible"}
        ],
        "palette": [
            {"name": "Oilskin", "hex": "#ffcc00", "role": "primary"},
            {"name": "Sea", "hex": "#003366"}
        ],
        "views": ["front", "side"]
    })
}

async fn api_json(api: &ApiHarness, path: &str, body: &Value) -> Value {
    let response = api
        .request(Method::POST, path)
        .json(body)
        .send()
        .await
        .unwrap();
    assert!(
        response.status().is_success(),
        "{path}: {}",
        response.status()
    );
    response.json().await.unwrap()
}

async fn get_json(api: &ApiHarness, path: &str) -> Value {
    api.request(Method::GET, path)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn upload(api: &ApiHarness, seed: u8) -> String {
    let mut png = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(2, 2, image::Rgb([seed, 0, 0])))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let response = api
        .request(Method::POST, "/api/v1/uploads")
        .multipart(
            multipart::Form::new().part(
                "file",
                multipart::Part::bytes(png.into_inner())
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

async fn create_character(api: &ApiHarness, body: Value) -> String {
    let created = api_json(api, "/api/v1/characters", &body).await;
    created["character"]["id"].as_str().unwrap().to_owned()
}

async fn count(api: &ApiHarness, table: &str) -> i64 {
    rusqlite::Connection::open(&api.core.config().state_database)
        .unwrap()
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
}

async fn completed_run(api: &ApiHarness, number: u32, character: Option<Value>) -> String {
    api.fake.complete.store(false, Ordering::SeqCst);
    let mut body =
        json!({"workflow": "contract-workflow", "preset": "fast", "parameters": {"seed": 99}});
    if let Some(character) = character {
        body["character"] = character;
    }
    let response = api
        .request(Method::POST, "/api/v1/runs")
        .header("Idempotency-Key", format!("chars-{number}"))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 202);
    let run: Value = response.json().await.unwrap();
    let run_id = run["id"].as_str().unwrap().to_owned();
    api.fake.complete.store(true, Ordering::SeqCst);
    for _ in 0..100 {
        if api.core.reconcile(&run_id).await.unwrap().run.status
            == genaimage_core::RunStatus::Completed
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let outputs = get_json(api, &format!("/api/v1/outputs?run={run_id}")).await;
    outputs["outputs"][0]["id"]
        .as_str()
        .or_else(|| outputs["outputs"][0]["output_id"].as_str())
        .unwrap_or_else(|| panic!("no output in {outputs}"))
        .to_owned()
}

fn is_conflict(error: &HarnessError) -> bool {
    matches!(error, HarnessError::CharacterSpecConflict { .. })
}

#[tokio::test]
async fn the_character_tools_are_compact_and_the_run_tools_stay_full() {
    {
        let (api, _llm) = start().await;
        for name in [
            "create_character",
            "update_character_spec",
            "decide_output",
            "attach_reference",
            "remove_reference",
        ] {
            let tool = tool(&api, name);
            assert!(tool.requires_confirmation(), "{name}");
            assert_eq!(
                tool.confirmation_tier(),
                ConfirmationTier::Compact,
                "{name}"
            );
            assert_eq!(tool.json_schema()["additionalProperties"], false);
        }
        for name in ["submit_run", "cancel_run"] {
            let tool = tool(&api, name);
            assert!(tool.requires_confirmation(), "{name}");
            assert_eq!(tool.confirmation_tier(), ConfirmationTier::Full, "{name}");
        }
        assert_eq!(
            serde_json::to_value(ConfirmationTier::Compact).unwrap(),
            "compact"
        );
        assert_eq!(
            serde_json::to_value(ConfirmationTier::Full).unwrap(),
            "full"
        );
    }
}

#[tokio::test]
async fn create_character_previews_without_writing_and_replays_by_confirmation_id() {
    let (api, _llm) = start().await;
    let arguments = json!({"name": "Mara", "spec": spec(), "note": "first pass"});
    let shown = preview(&api, "create_character", arguments.clone())
        .await
        .unwrap();
    assert_eq!(shown["spec_version"], 1);
    let mut normalised = spec();
    normalised["palette"][1]["role"] = Value::Null;
    normalised["style_notes"] = Value::Null;
    assert_eq!(
        shown["spec"], normalised,
        "the preview shows the spec as it is written"
    );
    assert_eq!(
        shown["headline"],
        "Create character 'Mara' with spec version 1 (2 element(s), 2 palette entries, 2 view(s))"
    );
    assert_eq!(
        count(&api, "characters").await,
        0,
        "a preview writes nothing"
    );
    assert_eq!(
        preview(&api, "create_character", arguments.clone())
            .await
            .unwrap(),
        shown,
        "the preview is deterministic"
    );

    let first = confirmed(
        &api,
        "create_character",
        "confirmation-1",
        arguments.clone(),
    )
    .await
    .unwrap();
    assert_eq!(first["replayed"], false);
    assert_eq!(first["spec_version"], 1);
    let again = confirmed(
        &api,
        "create_character",
        "confirmation-1",
        arguments.clone(),
    )
    .await
    .unwrap();
    assert_eq!(again["replayed"], true);
    assert_eq!(again["character_id"], first["character_id"]);
    assert_eq!(count(&api, "characters").await, 1);
    assert_eq!(count(&api, "character_spec_versions").await, 1);

    // The same key for a different request is refused, not replayed as success.
    let other = confirmed(
        &api,
        "create_character",
        "confirmation-1",
        json!({"name": "Someone else"}),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(other, HarnessError::IdempotencyConflict),
        "{other:?}"
    );
    assert_eq!(count(&api, "characters").await, 1);

    for bad in [
        json!({"name": "  "}),
        json!({"name": "Mara", "note": "no spec"}),
        json!({"name": "Mara", "spec": {"summary": "x", "colour_notes": "y"}}),
        json!({"name": "Mara", "spec": {"summary": "x", "views": ["top"]}}),
    ] {
        assert!(
            preview(&api, "create_character", bad.clone())
                .await
                .is_err(),
            "{bad}"
        );
    }
    let huge = json!({"name": "Mara", "spec": {"summary": "s".repeat(70_000)}});
    let error = preview(&api, "create_character", huge).await.unwrap_err();
    assert!(error.to_string().contains("bytes"), "{error}");
    assert!(
        confirmed(&api, "create_character", "", json!({"name": "x"}))
            .await
            .is_err(),
        "an empty confirmation id is no idempotency key"
    );
    let manual = tool(&api, "create_character")
        .invoke(
            ToolContext {
                conversation_id: "c".into(),
                tool_call_id: "t".into(),
                confirmation_id: None,
            },
            json!({"name": "Automatic"}),
        )
        .await
        .unwrap_err();
    assert!(matches!(manual, HarnessError::ToolConfirmationConflict(_)));
    assert_eq!(count(&api, "characters").await, 1);
}

#[tokio::test]
async fn the_spec_diff_preview_is_exact() {
    let (api, _llm) = start().await;
    let id = create_character(&api, json!({"name": "Mara", "spec": spec()})).await;
    let mut next = spec();
    next["summary"] = json!("A lighthouse keeper in storm gear");
    next["style_notes"] = json!("Gouache");
    next["elements"] = json!([
        {"id": "hat", "category": "clothing", "description": "Red sou'wester", "requirement": "mandatory"},
        {"id": "boots", "category": "equipment", "description": "Rubber boots", "requirement": "flexible"}
    ]);
    next["palette"] = json!([
        {"name": "Oilskin", "hex": "#ffdd00", "role": "primary"},
        {"name": "Sea", "hex": "#003366"},
        {"name": "Rust", "hex": "#aa4400"}
    ]);
    next["views"] = json!(["side", "back"]);
    let shown = preview(
        &api,
        "update_character_spec",
        json!({"character_id": id, "based_on": 1, "spec": next, "note": "storm gear"}),
    )
    .await
    .unwrap();
    assert_eq!(
        shown,
        json!({
            "headline": "Add version 2 of 'Mara', based on version 1 (1 summary, 1 style notes; elements +1 -1 ~1; palette +1 -0 ~1; views +1 -1)",
            "undoable": false,
            "character_id": id,
            "character_name": "Mara",
            "based_on": 1,
            "latest": 1,
            "new_version": 2,
            "note": "storm gear",
            "diff": {
                "unchanged": false,
                "summary": {
                    "before": "A lighthouse keeper",
                    "after": "A lighthouse keeper in storm gear"
                },
                "style_notes": {"before": null, "after": "Gouache"},
                "elements": {
                    "added": [
                        {"id": "boots", "category": "equipment", "description": "Rubber boots", "requirement": "flexible"}
                    ],
                    "removed": [
                        {"id": "coat", "category": "clothing", "description": "Oilskin coat", "requirement": "flexible"}
                    ],
                    "changed": [{
                        "id": "hat",
                        "fields": ["description"],
                        "before": {"id": "hat", "category": "clothing", "description": "Yellow sou'wester", "requirement": "mandatory"},
                        "after": {"id": "hat", "category": "clothing", "description": "Red sou'wester", "requirement": "mandatory"}
                    }],
                    "reordered": false
                },
                "palette": {
                    "added": [{"name": "Rust", "hex": "#aa4400", "role": null}],
                    "removed": [],
                    "changed": [{
                        "name": "Oilskin",
                        "fields": ["hex"],
                        "before": {"name": "Oilskin", "hex": "#ffcc00", "role": "primary"},
                        "after": {"name": "Oilskin", "hex": "#ffdd00", "role": "primary"}
                    }],
                    "reordered": false
                },
                "views": {"added": ["back"], "removed": ["front"], "reordered": false}
            }
        })
    );
    assert_eq!(
        count(&api, "character_spec_versions").await,
        1,
        "a preview never writes a version"
    );

    // Order alone is a change the user is shown.
    let mut reordered = spec();
    reordered["elements"].as_array_mut().unwrap().reverse();
    let shown = preview(
        &api,
        "update_character_spec",
        json!({"character_id": id, "based_on": 1, "spec": reordered}),
    )
    .await
    .unwrap();
    assert_eq!(shown["diff"]["elements"]["reordered"], true);
    assert_eq!(shown["diff"]["elements"]["added"], json!([]));
    assert_eq!(shown["diff"]["unchanged"], false);

    // Nothing to write is refused, never proposed as a new version.
    let identical = preview(
        &api,
        "update_character_spec",
        json!({"character_id": id, "based_on": 1, "spec": spec()}),
    )
    .await
    .unwrap_err();
    assert!(
        identical.to_string().contains("identical to version 1"),
        "{identical}"
    );
}

#[tokio::test]
async fn a_stale_based_on_is_an_explicit_conflict_carrying_the_latest_version() {
    let (api, _llm) = start().await;
    let id = create_character(&api, json!({"name": "Mara", "spec": spec()})).await;
    let mut second = spec();
    second["summary"] = json!("Second");
    api_json(
        &api,
        &format!("/api/v1/characters/{id}/specs"),
        &json!({"based_on": 1, "spec": second}),
    )
    .await;
    let mut third = spec();
    third["summary"] = json!("Third");

    let stale = preview(
        &api,
        "update_character_spec",
        json!({"character_id": id, "based_on": 1, "spec": third}),
    )
    .await
    .unwrap_err();
    match &stale {
        HarnessError::CharacterSpecConflict {
            based_on, latest, ..
        } => assert_eq!((*based_on, *latest), (Some(1), Some(2))),
        other => panic!("{other:?}"),
    }
    assert!(
        stale.to_string().contains("its latest is version 2"),
        "{stale}"
    );
    assert!(stale.to_string().contains("nothing was written"));
    let omitted = preview(
        &api,
        "update_character_spec",
        json!({"character_id": id, "spec": third}),
    )
    .await
    .unwrap_err();
    assert!(is_conflict(&omitted), "{omitted:?}");

    // A race between the preview and the decision is the same conflict at write time.
    let args = json!({"character_id": id, "based_on": 2, "spec": third});
    preview(&api, "update_character_spec", args.clone())
        .await
        .unwrap();
    let mut other = spec();
    other["summary"] = json!("Someone else got there first");
    api_json(
        &api,
        &format!("/api/v1/characters/{id}/specs"),
        &json!({"based_on": 2, "spec": other}),
    )
    .await;
    let raced = confirmed(&api, "update_character_spec", "race-1", args)
        .await
        .unwrap_err();
    assert!(is_conflict(&raced), "{raced:?}");
    assert_eq!(
        count(&api, "character_spec_versions").await,
        3,
        "nothing was rebased"
    );

    // A character with no version takes its first one without based_on.
    let bare = create_character(&api, json!({"name": "Bare"})).await;
    let first = preview(
        &api,
        "update_character_spec",
        json!({"character_id": bare, "spec": spec()}),
    )
    .await
    .unwrap();
    assert_eq!(first["new_version"], 1);
    assert_eq!(first["diff"]["summary"]["before"], Value::Null);
    assert_eq!(
        first["diff"]["elements"]["added"].as_array().unwrap().len(),
        2
    );
}

#[tokio::test]
async fn update_character_spec_writes_one_version_per_confirmation() {
    let (api, _llm) = start().await;
    let id = create_character(&api, json!({"name": "Mara", "spec": spec()})).await;
    let mut next = spec();
    next["summary"] = json!("Changed");
    let args = json!({"character_id": id, "based_on": 1, "spec": next, "note": "n"});
    let first = confirmed(&api, "update_character_spec", "once", args.clone())
        .await
        .unwrap();
    assert_eq!(
        (
            first["version"].clone(),
            first["based_on"].clone(),
            first["replayed"].clone()
        ),
        (json!(2), json!(1), json!(false))
    );
    let replay = confirmed(&api, "update_character_spec", "once", args.clone())
        .await
        .unwrap();
    assert_eq!(replay["replayed"], true);
    assert_eq!(replay["version"], 2);
    assert_eq!(count(&api, "character_spec_versions").await, 2);
    // The earlier version is untouched.
    let versions = get_json(&api, &format!("/api/v1/characters/{id}/specs")).await;
    assert_eq!(versions["versions"].as_array().unwrap().len(), 2);
    assert_eq!(
        get_json(&api, &format!("/api/v1/characters/{id}/specs/1")).await["spec"]["summary"],
        "A lighthouse keeper"
    );
}

#[tokio::test]
async fn decide_output_approves_and_undoes_with_the_current_decision_in_the_preview() {
    let (api, _llm) = start().await;
    install_workflow(&api);
    let id = create_character(&api, json!({"name": "Mara", "spec": spec()})).await;
    let output = completed_run(&api, 1, Some(json!({"id": id, "spec_version": 1}))).await;
    let approve = json!({"character_id": id, "output_id": output, "spec_version": 1, "decision": "approved", "note": "lovely"});

    let shown = preview(&api, "decide_output", approve.clone())
        .await
        .unwrap();
    assert_eq!(shown["current_decision"], Value::Null);
    assert_eq!(
        shown["resulting_state"],
        json!({"decision": "approved", "spec_version": 1})
    );
    assert_eq!(shown["latest_spec_version"], 1);
    assert_eq!(
        shown["headline"],
        format!("Mark output {output} of 'Mara' approved against spec version 1")
    );
    assert_eq!(count(&api, "character_output_decisions").await, 0);

    let written = confirmed(&api, "decide_output", "approve-1", approve.clone())
        .await
        .unwrap();
    assert_eq!(written["decision"], "approved");
    let replay = confirmed(&api, "decide_output", "approve-1", approve.clone())
        .await
        .unwrap();
    assert_eq!(replay["replayed"], true);
    assert_eq!(replay["decision_id"], written["decision_id"]);
    assert_eq!(
        count(&api, "character_output_decisions").await,
        1,
        "one record"
    );

    let already = preview(&api, "decide_output", approve.clone())
        .await
        .unwrap_err();
    assert!(
        already.to_string().contains("already approved"),
        "{already}"
    );

    let undo = json!({"character_id": id, "output_id": output, "spec_version": 1, "decision": "cleared", "clears": "approved"});
    let shown = preview(&api, "decide_output", undo.clone()).await.unwrap();
    assert_eq!(shown["current_decision"]["decision"], "approved");
    assert_eq!(shown["current_decision"]["note"], "lovely");
    assert_eq!(shown["resulting_state"], Value::Null);
    assert_eq!(
        shown["headline"],
        format!("Undo the approved decision (spec version 1) on output {output} of 'Mara'")
    );
    confirmed(&api, "decide_output", "undo-1", undo.clone())
        .await
        .unwrap();
    assert!(api
        .core
        .characters()
        .current_state(&id, &output)
        .await
        .unwrap()
        .is_none());
    // The history keeps both decisions: an undo is a new record, never a delete.
    assert_eq!(count(&api, "character_output_decisions").await, 2);
    let nothing = preview(&api, "decide_output", undo).await.unwrap_err();
    assert!(
        nothing.to_string().contains("no current decision"),
        "{nothing}"
    );

    let missing = preview(
        &api,
        "decide_output",
        json!({"character_id": id, "output_id": "run-nope:0", "spec_version": 1, "decision": "approved"}),
    )
    .await;
    assert!(missing.is_err());
    let bad_version = preview(
        &api,
        "decide_output",
        json!({"character_id": id, "output_id": output, "spec_version": 9, "decision": "approved"}),
    )
    .await;
    assert!(bad_version.is_err());
}

#[tokio::test]
async fn references_are_attached_and_removed_by_confirmation_without_duplicates() {
    let (api, _llm) = start().await;
    let id = create_character(&api, json!({"name": "Mara"})).await;
    let sketch = upload(&api, 7).await;
    let attach = json!({"character_id": id, "upload_id": sketch, "role": "sketch", "note": "pose"});
    let tool_attach = tool(&api, "attach_reference");
    assert_eq!(
        tool_attach.referenced_uploads(&attach).await.unwrap(),
        vec![sketch.clone()]
    );

    let shown = preview(&api, "attach_reference", attach.clone())
        .await
        .unwrap();
    assert_eq!(shown["upload"]["media_type"], "image/png");
    assert_eq!(shown["active_references"], 0);
    assert_eq!(count(&api, "character_references").await, 0);
    let written = confirmed(&api, "attach_reference", "ref-1", attach.clone())
        .await
        .unwrap();
    assert_eq!(
        confirmed(&api, "attach_reference", "ref-1", attach.clone())
            .await
            .unwrap()["reference_id"],
        written["reference_id"]
    );
    assert_eq!(count(&api, "character_references").await, 1);
    let duplicate = preview(&api, "attach_reference", attach.clone())
        .await
        .unwrap_err();
    assert!(
        duplicate.to_string().contains("already attached"),
        "{duplicate}"
    );
    let as_reference = preview(
        &api,
        "attach_reference",
        json!({"character_id": id, "upload_id": sketch, "role": "reference"}),
    )
    .await
    .unwrap();
    assert_eq!(as_reference["also_attached_as"], json!(["sketch"]));
    let unknown = preview(
        &api,
        "attach_reference",
        json!({"character_id": id, "upload_id": format!("sha256:{}", "0".repeat(64)), "role": "mask"}),
    )
    .await
    .unwrap_err();
    assert!(matches!(
        unknown,
        HarnessError::CharacterUploadNotFound { .. }
    ));

    let reference_id = written["reference_id"].as_str().unwrap();
    let remove = json!({"character_id": id, "reference_id": reference_id});
    let shown = preview(&api, "remove_reference", remove.clone())
        .await
        .unwrap();
    assert_eq!(shown["reference"]["upload_id"], sketch);
    confirmed(&api, "remove_reference", "rm-1", remove.clone())
        .await
        .unwrap();
    assert_eq!(
        confirmed(&api, "remove_reference", "rm-1", remove.clone())
            .await
            .unwrap()["replayed"],
        true
    );
    let gone = preview(&api, "remove_reference", remove).await.unwrap_err();
    assert!(gone.to_string().contains("already removed"), "{gone}");
    let missing = preview(
        &api,
        "remove_reference",
        json!({"character_id": id, "reference_id": "charref-nope"}),
    )
    .await
    .unwrap_err();
    assert!(matches!(
        missing,
        HarnessError::CharacterReferenceNotFound { .. }
    ));
    assert_eq!(
        count(&api, "character_references").await,
        1,
        "soft removal keeps the row"
    );
}

fn client(api: &ApiHarness) -> Client {
    Client::with_base_url(&api.origin).unwrap()
}

fn message(text: &str, attachments: &[&str]) -> SendAssistantMessageRequest {
    SendAssistantMessageRequest {
        content: vec![AssistantChatContent::Text(text.to_owned())],
        attachments: attachments.iter().map(|id| (*id).to_owned()).collect(),
    }
}

#[derive(Default)]
struct Turn {
    required: Option<genaimage_api::AssistantConfirmationRequiredEvent>,
    awaiting: Option<genaimage_api::AssistantAwaitingConfirmationEvent>,
    tool_results: Vec<genaimage_api::AssistantToolResultEvent>,
    done: bool,
}

async fn drain(mut stream: genaimage_api::client::AssistantEventStream) -> Turn {
    let mut turn = Turn::default();
    while let Some(event) = stream.next().await {
        match event.unwrap() {
            AssistantStreamEvent::ConfirmationRequired(event) => turn.required = Some(event),
            AssistantStreamEvent::AwaitingConfirmation(event) => turn.awaiting = Some(event),
            AssistantStreamEvent::ToolResult(event) => turn.tool_results.push(event),
            AssistantStreamEvent::Done(_) => turn.done = true,
            AssistantStreamEvent::Error(event) => panic!("assistant failed: {event:?}"),
            _ => {}
        }
    }
    turn
}

fn decision(
    kind: AssistantConfirmationDecisionKind,
    token: Option<&str>,
) -> AssistantConfirmationRequest {
    AssistantConfirmationRequest {
        decision: kind,
        arguments: None,
        reason: None,
        preview_token: token.map(str::to_owned),
    }
}

fn problem_status(error: Error) -> StatusCode {
    match error {
        Error::Problem(problem) => StatusCode::from_u16(problem.status).unwrap(),
        other => panic!("expected a problem, got {other:?}"),
    }
}

#[tokio::test]
async fn a_sketch_and_a_described_character_become_compact_confirmations() {
    let (api, llm) = start().await;
    let client = client(&api);
    let sketch = upload(&api, 9).await;
    let conversation = client
        .create_assistant_conversation(&CreateAssistantConversationRequest {
            title: "Character".into(),
        })
        .await
        .unwrap();

    // Turn 1: the user attaches a sketch and describes a character.
    llm.set_scripts([
        tool_script(
            "create",
            "create_character",
            json!({"name": "Mara", "spec": spec(), "note": "from the user's description"}),
        ),
        text_script("Created Mara."),
    ]);
    let turn = drain(
        client
            .send_assistant_message(
                &conversation.id,
                &message(
                    "Here is my sketch of Mara, a lighthouse keeper.",
                    &[&sketch],
                ),
            )
            .await
            .unwrap(),
    )
    .await;
    let required = turn
        .required
        .unwrap_or_else(|| panic!("no confirmation: {:?}", turn.tool_results));
    assert_eq!(required.tier, AssistantConfirmationTier::Compact);
    assert_eq!(
        turn.awaiting.unwrap().tier,
        AssistantConfirmationTier::Compact
    );
    assert_eq!(required.preview.as_ref().unwrap()["spec_version"], 1);
    assert_eq!(
        count(&api, "characters").await,
        0,
        "nothing is written before the tap"
    );

    // The model was told about the sketch, never given its pixels.
    let requests = llm.recorded_requests();
    let wire = requests[0].to_string();
    assert!(
        wire.contains(&sketch),
        "the model is told the upload id: {wire}"
    );
    assert!(wire.contains("image/png"));
    assert!(
        !wire.contains("image_url"),
        "no image bytes reach the text role"
    );

    // Reload: the pending compact confirmation is still compact and pending.
    let reloaded = client
        .assistant_tool_calls(&conversation.id, &AssistantToolAuditQuery::default())
        .await
        .unwrap();
    let pending = reloaded
        .tool_calls
        .iter()
        .find(|record| record.decision == "pending")
        .unwrap();
    assert_eq!(
        pending.confirmation_tier,
        Some(AssistantConfirmationTier::Compact)
    );
    assert_eq!(pending.confirmation_status.as_deref(), Some("pending"));
    let detail = client
        .assistant_conversation(&conversation.id, &Default::default())
        .await
        .unwrap();
    assert_eq!(detail.messages[0].attachments.len(), 1);
    assert_eq!(detail.messages[0].attachments[0].upload_id, sketch);

    // A stale token is refused and nothing is written.
    let stale = client
        .decide_assistant_confirmation(
            &conversation.id,
            &required.confirmation_id,
            &decision(
                AssistantConfirmationDecisionKind::Confirm,
                Some(&"0".repeat(64)),
            ),
        )
        .await
        .err()
        .expect("stale token");
    assert_eq!(problem_status(stale), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(count(&api, "characters").await, 0);

    // The one-tap confirmation writes the character and its first version.
    let turn = drain(
        client
            .decide_assistant_confirmation(
                &conversation.id,
                &required.confirmation_id,
                &decision(
                    AssistantConfirmationDecisionKind::Confirm,
                    Some(&required.preview_token),
                ),
            )
            .await
            .unwrap(),
    )
    .await;
    assert!(turn.done);
    let created = turn.tool_results[0].result.clone().unwrap();
    let character_id = created["character_id"].as_str().unwrap().to_owned();
    assert_eq!(
        (
            count(&api, "characters").await,
            count(&api, "character_spec_versions").await
        ),
        (1, 1)
    );
    let again = client
        .decide_assistant_confirmation(
            &conversation.id,
            &required.confirmation_id,
            &decision(
                AssistantConfirmationDecisionKind::Confirm,
                Some(&required.preview_token),
            ),
        )
        .await
        .err()
        .expect("a decision is single-use");
    assert_eq!(problem_status(again), StatusCode::CONFLICT);
    assert_eq!(count(&api, "characters").await, 1);

    // Turn 2: the assistant proposes attaching the sketch the user gave.
    llm.set_scripts([
        tool_script(
            "attach",
            "attach_reference",
            json!({"character_id": character_id, "upload_id": sketch, "role": "sketch"}),
        ),
        text_script("Attached."),
    ]);
    let turn = drain(
        client
            .send_assistant_message(
                &conversation.id,
                &message("Attach the sketch to Mara.", &[]),
            )
            .await
            .unwrap(),
    )
    .await;
    let required = turn.required.expect("attach_reference is confirmed");
    assert_eq!(required.tier, AssistantConfirmationTier::Compact);
    assert_eq!(
        required.preview.as_ref().unwrap()["upload"]["upload_id"],
        sketch
    );
    let turn = drain(
        client
            .decide_assistant_confirmation(
                &conversation.id,
                &required.confirmation_id,
                &decision(
                    AssistantConfirmationDecisionKind::Confirm,
                    Some(&required.preview_token),
                ),
            )
            .await
            .unwrap(),
    )
    .await;
    assert!(turn.done);
    assert_eq!(count(&api, "character_references").await, 1);
    let audit = client
        .assistant_tool_calls(&conversation.id, &AssistantToolAuditQuery::default())
        .await
        .unwrap();
    assert!(audit
        .tool_calls
        .iter()
        .filter(|record| record.confirmation_id.is_some())
        .all(|record| record.confirmation_tier == Some(AssistantConfirmationTier::Compact)));
    assert!(audit
        .tool_calls
        .iter()
        .any(|record| record.confirmation_status.as_deref() == Some("succeeded")));
}

#[tokio::test]
async fn an_unattached_upload_is_refused_before_a_preview_and_writes_nothing() {
    let (api, llm) = start().await;
    let client = client(&api);
    let character = create_character(&api, json!({"name": "Mara"})).await;
    let attached = upload(&api, 10).await;
    let stranger = upload(&api, 11).await;
    let conversation = client
        .create_assistant_conversation(&CreateAssistantConversationRequest {
            title: "Uploads".into(),
        })
        .await
        .unwrap();
    let elsewhere = client
        .create_assistant_conversation(&CreateAssistantConversationRequest {
            title: "Elsewhere".into(),
        })
        .await
        .unwrap();
    llm.set_scripts([text_script("fine")]);
    drain(
        client
            .send_assistant_message(&elsewhere.id, &message("their image", &[&stranger]))
            .await
            .unwrap(),
    )
    .await;

    for (label, upload_id) in [
        (
            "never attached anywhere",
            format!("sha256:{}", "a".repeat(64)),
        ),
        ("attached in another conversation", stranger.clone()),
    ] {
        llm.set_scripts([
            tool_script(
                "attach",
                "attach_reference",
                json!({"character_id": character, "upload_id": upload_id, "role": "sketch"}),
            ),
            text_script("sorry"),
        ]);
        let turn = drain(
            client
                .send_assistant_message(&conversation.id, &message(label, &[&attached]))
                .await
                .unwrap(),
        )
        .await;
        assert!(turn.required.is_none(), "{label}: no confirmation card");
        assert!(turn.awaiting.is_none() && turn.done, "{label}");
        let refusal = &turn.tool_results[0];
        assert!(!refusal.ok, "{label}");
        let error = refusal.error.as_deref().unwrap();
        assert!(
            error.contains("not attached by the user in this conversation"),
            "{error}"
        );
        assert!(error.contains("nothing was done"), "{error}");
    }
    assert_eq!(count(&api, "character_references").await, 0);
    assert_eq!(count(&api, "assistant_tool_confirmations").await, 0);

    // The user's own attachment goes through.
    llm.set_scripts([
        tool_script(
            "attach",
            "attach_reference",
            json!({"character_id": character, "upload_id": attached, "role": "reference"}),
        ),
        text_script("attached"),
    ]);
    let turn = drain(
        client
            .send_assistant_message(&conversation.id, &message("use mine", &[]))
            .await
            .unwrap(),
    )
    .await;
    assert!(turn.required.is_some());

    // Replacement arguments cannot swap in an image the user did not attach.
    let required = turn.required.unwrap();
    let swapped = client
        .preview_assistant_confirmation(
            &conversation.id,
            &required.confirmation_id,
            &AssistantConfirmationPreviewRequest {
                arguments: json!({"character_id": character, "upload_id": stranger, "role": "reference"}),
            },
        )
        .await
        .expect_err("refused");
    assert_eq!(problem_status(swapped), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(count(&api, "character_references").await, 0);
}

#[tokio::test]
async fn messages_validate_their_attachments_before_anything_is_stored() {
    let (api, _llm) = start().await;
    let client = client(&api);
    let conversation = client
        .create_assistant_conversation(&CreateAssistantConversationRequest {
            title: "Bad".into(),
        })
        .await
        .unwrap();
    let real = upload(&api, 12).await;
    let nine: Vec<String> = (0..9).map(|index| format!("sha256:{index:064}")).collect();
    let nine: Vec<&str> = nine.iter().map(String::as_str).collect();
    for (label, attachments) in [
        (
            "unknown",
            vec![format!("sha256:{}", "b".repeat(64)).as_str().to_owned()],
        ),
        ("a path", vec!["/etc/passwd".to_owned()]),
        ("repeated", vec![real.clone(), real.clone()]),
        ("too many", nine.iter().map(|id| (*id).to_owned()).collect()),
    ] {
        let refs: Vec<&str> = attachments.iter().map(String::as_str).collect();
        let error = client
            .send_assistant_message(&conversation.id, &message("hi", &refs))
            .await
            .err()
            .unwrap_or_else(|| panic!("{label} must be refused"));
        assert_eq!(problem_status(error), StatusCode::BAD_REQUEST, "{label}");
    }
    let detail = client
        .assistant_conversation(&conversation.id, &Default::default())
        .await
        .unwrap();
    assert!(
        detail.messages.is_empty(),
        "a refused message stores nothing"
    );
}

async fn install_image_workflow(api: &ApiHarness) -> String {
    install_workflow(api);
    let manifest_path = api.core.config().workflows.join("contract.genaimage.json");
    let graph_path = api.core.config().workflows.join("workflow.api.json");
    let mut manifest: Value =
        serde_json::from_slice(&std::fs::read(&manifest_path).unwrap()).unwrap();
    manifest["parameters"]["source_image"] = json!({
        "node": "3", "input": "source_image", "kind": "image_upload", "required": false,
        "widget": "file"
    });
    std::fs::write(
        &manifest_path,
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
    let mut graph: Value = serde_json::from_slice(&std::fs::read(&graph_path).unwrap()).unwrap();
    graph["3"]["inputs"]["source_image"] = json!("existing.png");
    std::fs::write(&graph_path, serde_json::to_vec_pretty(&graph).unwrap()).unwrap();
    api.core
        .load_workflow_by_id("contract-workflow")
        .unwrap()
        .unwrap()
        .revision()
}

#[tokio::test]
async fn a_run_image_parameter_must_be_an_upload_the_user_attached_here() {
    let (api, llm) = start().await;
    let revision = install_image_workflow(&api).await;
    let client = client(&api);
    let mine = upload(&api, 13).await;
    let theirs = upload(&api, 14).await;
    let conversation = client
        .create_assistant_conversation(&CreateAssistantConversationRequest {
            title: "Runs".into(),
        })
        .await
        .unwrap();
    let run = |upload: &str| {
        json!({
            "workflow_id": "contract-workflow",
            "workflow_revision": revision,
            "preset": "fast",
            "parameters": {"seed": 1, "source_image": upload}
        })
    };

    // propose_run, which never submits, is held to the same rule as submit_run.
    for (tool_name, id) in [("propose_run", "p1"), ("submit_run", "s1")] {
        llm.set_scripts([
            tool_script(id, tool_name, run(&theirs)),
            text_script("refused"),
        ]);
        let turn = drain(
            client
                .send_assistant_message(
                    &conversation.id,
                    &message(&format!("{tool_name} with an image"), &[&mine]),
                )
                .await
                .unwrap(),
        )
        .await;
        assert!(
            turn.required.is_none(),
            "{tool_name}: no card for an unattached image"
        );
        let result = &turn.tool_results[0];
        assert!(!result.ok, "{tool_name}");
        assert!(
            result
                .error
                .as_deref()
                .unwrap()
                .contains("not attached by the user in this conversation"),
            "{tool_name}: {result:?}"
        );
    }
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 0);

    llm.set_scripts([
        tool_script("p2", "propose_run", run(&mine)),
        text_script("ok"),
    ]);
    let turn = drain(
        client
            .send_assistant_message(&conversation.id, &message("now mine", &[]))
            .await
            .unwrap(),
    )
    .await;
    assert!(turn.tool_results[0].ok, "{:?}", turn.tool_results[0]);

    // A run is still a full-tier confirmation.
    llm.set_scripts([
        tool_script("s2", "submit_run", run(&mine)),
        text_script("ok"),
    ]);
    let turn = drain(
        client
            .send_assistant_message(&conversation.id, &message("submit it", &[]))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(turn.required.unwrap().tier, AssistantConfirmationTier::Full);
    assert_eq!(turn.awaiting.unwrap().tier, AssistantConfirmationTier::Full);
}

#[tokio::test]
async fn a_pending_spec_edit_goes_stale_when_the_character_moves_on() {
    let (api, llm) = start().await;
    let client = client(&api);
    let id = create_character(&api, json!({"name": "Mara", "spec": spec()})).await;
    let mut proposed = spec();
    proposed["summary"] = json!("Proposed by the assistant");
    let conversation = client
        .create_assistant_conversation(&CreateAssistantConversationRequest {
            title: "Stale".into(),
        })
        .await
        .unwrap();
    llm.set_scripts([
        tool_script(
            "update",
            "update_character_spec",
            json!({"character_id": id, "based_on": 1, "spec": proposed}),
        ),
        text_script("updated"),
    ]);
    let turn = drain(
        client
            .send_assistant_message(&conversation.id, &message("tighten the summary", &[]))
            .await
            .unwrap(),
    )
    .await;
    let required = turn.required.unwrap();
    assert_eq!(required.tier, AssistantConfirmationTier::Compact);
    assert_eq!(required.preview.as_ref().unwrap()["new_version"], 2);

    // The user edits the character elsewhere while the card is open.
    let mut theirs = spec();
    theirs["summary"] = json!("Edited on the character page");
    api_json(
        &api,
        &format!("/api/v1/characters/{id}/specs"),
        &json!({"based_on": 1, "spec": theirs}),
    )
    .await;
    let error = client
        .decide_assistant_confirmation(
            &conversation.id,
            &required.confirmation_id,
            &decision(
                AssistantConfirmationDecisionKind::Confirm,
                Some(&required.preview_token),
            ),
        )
        .await
        .err()
        .expect("the preview no longer applies");
    assert_eq!(problem_status(error), StatusCode::CONFLICT);
    assert_eq!(
        count(&api, "character_spec_versions").await,
        2,
        "nothing was rebased or written"
    );
    let pending = client
        .assistant_tool_calls(&conversation.id, &AssistantToolAuditQuery::default())
        .await
        .unwrap();
    assert!(pending
        .tool_calls
        .iter()
        .any(|record| record.confirmation_status.as_deref() == Some("pending")));
}

#[tokio::test]
async fn a_spec_near_the_size_limit_is_previewed_and_written_in_full() {
    let (api, _llm) = start().await;
    let elements: Vec<Value> = (0..50)
        .map(|index| {
            json!({
                "id": format!("part-{index}"), "category": "other",
                "description": "d".repeat(1000), "requirement": "flexible"
            })
        })
        .collect();
    let big = json!({
        "summary": "s".repeat(2000), "elements": elements,
        "style_notes": "n".repeat(4000)
    });
    let arguments = json!({"name": "Large", "spec": big});
    let shown = preview(&api, "create_character", arguments.clone())
        .await
        .unwrap();
    let wire = serde_json::to_vec(&shown).unwrap().len();
    assert!(
        wire < 1024 * 1024,
        "{wire} bytes fit the 1 MiB decision body limit"
    );
    confirmed(&api, "create_character", "large-1", arguments)
        .await
        .unwrap();
    let id = get_json(&api, "/api/v1/characters").await["characters"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let stored = get_json(&api, &format!("/api/v1/characters/{id}/specs/1")).await;
    assert_eq!(stored["spec"]["elements"].as_array().unwrap().len(), 50);
    assert_eq!(stored["spec"]["summary"].as_str().unwrap().len(), 2000);

    // Over the whole-spec bound, the tool says so and writes nothing.
    let mut too_big = big;
    for index in 50..60 {
        too_big["elements"].as_array_mut().unwrap().push(json!({
            "id": format!("part-{index}"), "category": "other",
            "description": "d".repeat(1000), "requirement": "flexible"
        }));
    }
    let error = preview(
        &api,
        "update_character_spec",
        json!({"character_id": id, "based_on": 1, "spec": too_big}),
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("bytes"), "{error}");
    assert_eq!(count(&api, "character_spec_versions").await, 1);
}

async fn propose(
    api: &ApiHarness,
    llm: &FakeLlmServer,
    conversation: &str,
    tool_name: &str,
    arguments: Value,
    attachments: &[&str],
) -> Turn {
    llm.set_scripts([
        tool_script("call", tool_name, arguments),
        text_script("done"),
    ]);
    drain(
        client(api)
            .send_assistant_message(conversation, &message(tool_name, attachments))
            .await
            .unwrap(),
    )
    .await
}

async fn start_conversation(api: &ApiHarness, title: &str) -> String {
    client(api)
        .create_assistant_conversation(&CreateAssistantConversationRequest {
            title: title.into(),
        })
        .await
        .unwrap()
        .id
}

async fn confirm(
    api: &ApiHarness,
    conversation: &str,
    required: &genaimage_api::AssistantConfirmationRequiredEvent,
) -> Result<Turn, Error> {
    let stream = client(api)
        .decide_assistant_confirmation(
            conversation,
            &required.confirmation_id,
            &decision(
                AssistantConfirmationDecisionKind::Confirm,
                Some(&required.preview_token),
            ),
        )
        .await?;
    Ok(drain(stream).await)
}

#[tokio::test]
async fn an_undo_must_name_the_version_of_the_decision_it_clears() {
    let (api, llm) = start().await;
    install_workflow(&api);
    let id = create_character(&api, json!({"name": "Mara", "spec": spec()})).await;
    let output = completed_run(&api, 1, Some(json!({"id": id, "spec_version": 1}))).await;
    api_json(
        &api,
        &format!("/api/v1/characters/{id}/decisions"),
        &json!({"output_id": output, "spec_version": 1, "decision": "approved"}),
    )
    .await;
    let mut next = spec();
    next["summary"] = json!("A newer keeper");
    api_json(
        &api,
        &format!("/api/v1/characters/{id}/specs"),
        &json!({"based_on": 1, "spec": next}),
    )
    .await;
    let conversation = start_conversation(&api, "Undo").await;

    let wrong = json!({"character_id": id, "output_id": output, "spec_version": 2, "decision": "cleared", "clears": "approved"});
    let turn = propose(
        &api,
        &llm,
        &conversation,
        "decide_output",
        wrong.clone(),
        &[],
    )
    .await;
    assert!(turn.required.is_none(), "no card for a mismatched undo");
    let error = turn.tool_results[0].error.as_deref().unwrap();
    assert!(
        error.contains("approved against spec version 1, not approved against spec version 2"),
        "{error}"
    );
    // The service refuses it too, so a decision that raced the preview cannot
    // record the undo against another version.
    let raced = confirmed(&api, "decide_output", "undo-raced", wrong)
        .await
        .unwrap_err();
    assert!(
        matches!(raced, HarnessError::CharacterConflict(_)),
        "{raced}"
    );
    assert_eq!(count(&api, "character_output_decisions").await, 1);

    let exact = json!({"character_id": id, "output_id": output, "spec_version": 1, "decision": "cleared", "clears": "approved"});
    let turn = propose(&api, &llm, &conversation, "decide_output", exact, &[]).await;
    let required = turn.required.expect("the exact undo is a card");
    assert_eq!(required.preview.as_ref().unwrap()["undoable"], false);
    confirm(&api, &conversation, &required).await.unwrap();
    let history = get_json(&api, &format!("/api/v1/characters/{id}/decisions")).await;
    assert_eq!(history["decisions"][0]["decision"], "cleared");
    assert_eq!(history["decisions"][0]["spec_version"], 1);
    assert_eq!(count(&api, "character_output_decisions").await, 2);
}

#[tokio::test]
async fn an_undo_must_name_the_kind_of_the_decision_it_clears() {
    let (api, _llm) = start().await;
    install_workflow(&api);
    let id = create_character(&api, json!({"name": "Mara", "spec": spec()})).await;
    let output = completed_run(&api, 1, Some(json!({"id": id, "spec_version": 1}))).await;
    let decide = |decision: &str| {
        let (id, output) = (id.clone(), output.clone());
        let decision = decision.to_owned();
        let api = &api;
        async move {
            api_json(
                api,
                &format!("/api/v1/characters/{id}/decisions"),
                &json!({"output_id": output, "spec_version": 1, "decision": decision}),
            )
            .await
        }
    };
    decide("approved").await;
    let undo = |clears: Option<&str>| {
        let mut arguments = json!({
            "character_id": id, "output_id": output, "spec_version": 1, "decision": "cleared"
        });
        if let Some(clears) = clears {
            arguments["clears"] = json!(clears);
        }
        arguments
    };

    // The kind is part of the reviewed arguments: missing or misplaced is refused.
    let missing = preview(&api, "decide_output", undo(None))
        .await
        .unwrap_err();
    assert!(
        matches!(&missing, HarnessError::InvalidToolArguments(text) if text.contains("must name the decision it clears")),
        "{missing}"
    );
    let misplaced = preview(
        &api,
        "decide_output",
        json!({"character_id": id, "output_id": output, "spec_version": 1,
               "decision": "approved", "clears": "approved"}),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(misplaced, HarnessError::InvalidToolArguments(_)),
        "{misplaced}"
    );
    let wrong_kind = preview(&api, "decide_output", undo(Some("rejected")))
        .await
        .unwrap_err();
    assert!(
        matches!(wrong_kind, HarnessError::CharacterConflict(_))
            && wrong_kind
                .to_string()
                .contains("approved against spec version 1, not rejected against spec version 1"),
        "{wrong_kind}"
    );
    preview(&api, "decide_output", undo(Some("approved")))
        .await
        .unwrap();

    // The card showed approved at version 1; the output is rejected at the same
    // version before the user confirms. The write refuses, in its transaction.
    decide("rejected").await;
    let raced = confirmed(&api, "decide_output", "undo-kind", undo(Some("approved")))
        .await
        .unwrap_err();
    assert!(
        matches!(raced, HarnessError::CharacterConflict(_)),
        "{raced}"
    );
    assert_eq!(count(&api, "character_output_decisions").await, 2);
    let current = api
        .core
        .characters()
        .current_state(&id, &output)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.decision.as_str(), "rejected");

    confirmed(&api, "decide_output", "undo-kind-2", undo(Some("rejected")))
        .await
        .unwrap();
    assert!(api
        .core
        .characters()
        .current_state(&id, &output)
        .await
        .unwrap()
        .is_none());
    assert_eq!(count(&api, "character_output_decisions").await, 3);
}

#[tokio::test]
async fn another_characters_output_is_an_argument_error_in_the_preview_and_a_conflict_in_the_write()
{
    let (api, llm) = start().await;
    install_workflow(&api);
    let mara = create_character(&api, json!({"name": "Mara", "spec": spec()})).await;
    let other = create_character(&api, json!({"name": "Ines", "spec": spec()})).await;
    let output = completed_run(&api, 1, Some(json!({"id": mara, "spec_version": 1}))).await;
    let decide = |character: &str| json!({"character_id": character, "output_id": output, "spec_version": 1, "decision": "approved"});
    let conversation = start_conversation(&api, "Wrong character").await;

    let turn = propose(
        &api,
        &llm,
        &conversation,
        "decide_output",
        decide(&mara),
        &[],
    )
    .await;
    let required = turn.required.expect("the owning character is a card");

    // Reviewing the same card against another character is a malformed
    // argument, not a state that moved on: 422, not 409.
    let error = client(&api)
        .preview_assistant_confirmation(
            &conversation,
            &required.confirmation_id,
            &AssistantConfirmationPreviewRequest {
                arguments: decide(&other),
            },
        )
        .await
        .expect_err("refused");
    assert_eq!(problem_status(error), StatusCode::UNPROCESSABLE_ENTITY);
    let refused = preview(&api, "decide_output", decide(&other))
        .await
        .unwrap_err();
    assert!(
        matches!(refused, HarnessError::InvalidCharacterRequest(_))
            && refused.to_string().contains("was generated for character"),
        "{refused}"
    );

    // The write keeps the REST mapping, a conflict.
    let written = confirmed(&api, "decide_output", "wrong-character", decide(&other))
        .await
        .unwrap_err();
    assert!(
        matches!(written, HarnessError::CharacterConflict(_)),
        "{written}"
    );
    assert_eq!(count(&api, "character_output_decisions").await, 0);
}

#[tokio::test]
async fn a_stale_compact_card_is_a_conflict_not_an_argument_error() {
    let (api, llm) = start().await;
    install_workflow(&api);
    let id = create_character(&api, json!({"name": "Mara", "spec": spec()})).await;
    let output = completed_run(&api, 1, Some(json!({"id": id, "spec_version": 1}))).await;
    let sketch = upload(&api, 21).await;
    let other = upload(&api, 22).await;
    let held = api_json(
        &api,
        &format!("/api/v1/characters/{id}/references"),
        &json!({"upload_id": other, "role": "reference"}),
    )
    .await;
    let approve =
        json!({"character_id": id, "output_id": output, "spec_version": 1, "decision": "approved"});
    let attach = json!({"character_id": id, "upload_id": sketch, "role": "sketch"});
    let remove = json!({"character_id": id, "reference_id": held["id"]});
    // A pending confirmation blocks its conversation, so each card has its own.
    let (approve_chat, attach_chat, remove_chat) = (
        start_conversation(&api, "Approve").await,
        start_conversation(&api, "Attach").await,
        start_conversation(&api, "Remove").await,
    );
    let approving = propose(&api, &llm, &approve_chat, "decide_output", approve, &[])
        .await
        .required
        .unwrap();
    let attaching = propose(
        &api,
        &llm,
        &attach_chat,
        "attach_reference",
        attach,
        &[&sketch],
    )
    .await
    .required
    .unwrap();
    let removing = propose(&api, &llm, &remove_chat, "remove_reference", remove, &[])
        .await
        .required
        .unwrap();
    assert_eq!(approving.tier, AssistantConfirmationTier::Compact);
    assert_eq!(
        (
            count(&api, "character_output_decisions").await,
            count(&api, "character_references").await
        ),
        (0, 1)
    );

    // The same changes arrive elsewhere while the cards are open.
    api_json(
        &api,
        &format!("/api/v1/characters/{id}/decisions"),
        &json!({"output_id": output, "spec_version": 1, "decision": "approved"}),
    )
    .await;
    api_json(
        &api,
        &format!("/api/v1/characters/{id}/references"),
        &json!({"upload_id": sketch, "role": "sketch"}),
    )
    .await;
    let removed = api
        .request(
            Method::POST,
            &format!(
                "/api/v1/characters/{id}/references/{}/remove",
                held["id"].as_str().unwrap()
            ),
        )
        .send()
        .await
        .unwrap();
    assert!(removed.status().is_success());

    for (label, chat, required) in [
        ("already approved", &approve_chat, &approving),
        ("already attached", &attach_chat, &attaching),
        ("already removed", &remove_chat, &removing),
    ] {
        let error = confirm(&api, chat, required)
            .await
            .err()
            .unwrap_or_else(|| panic!("{label}: the card is stale"));
        match error {
            Error::Problem(problem) => {
                assert_eq!(problem.status, 409, "{label}: {problem:?}");
                assert!(problem.detail.contains(label), "{label}: {problem:?}");
            }
            other => panic!("{label}: {other:?}"),
        }
    }
    assert_eq!(count(&api, "character_output_decisions").await, 1);
    assert_eq!(count(&api, "character_references").await, 2);
}

#[tokio::test]
async fn a_reorder_is_shown_alone_and_beside_an_edit() {
    let (api, llm) = start().await;
    let id = create_character(&api, json!({"name": "Mara", "spec": spec()})).await;
    let conversation = start_conversation(&api, "Reorder").await;

    let mut reordered = spec();
    reordered["elements"].as_array_mut().unwrap().reverse();
    let turn = propose(
        &api,
        &llm,
        &conversation,
        "update_character_spec",
        json!({"character_id": id, "based_on": 1, "spec": reordered}),
        &[],
    )
    .await;
    let shown = turn
        .required
        .expect("a reorder is a proposal")
        .preview
        .unwrap();
    assert!(
        shown["headline"]
            .as_str()
            .unwrap()
            .contains("elements +0 -0 ~0 reordered; palette +0 -0 ~0; views +0 -0)"),
        "{shown}"
    );
    assert_eq!(shown["diff"]["elements"]["reordered"], true);
    assert_eq!(
        shown["diff"]["elements"]["order_after"],
        json!(["coat", "hat"])
    );
    assert_eq!(shown["diff"]["elements"]["changed"], json!([]));
    assert!(shown["diff"]["palette"].get("order_after").is_none());
    assert_eq!(shown["undoable"], false);

    let mut both = spec();
    both["elements"].as_array_mut().unwrap().reverse();
    both["elements"][1]["description"] = json!("Blue sou'wester");
    both["palette"].as_array_mut().unwrap().reverse();
    both["views"] = json!(["side", "front"]);
    let shown = preview(
        &api,
        "update_character_spec",
        json!({"character_id": id, "based_on": 1, "spec": both}),
    )
    .await
    .unwrap();
    assert!(
        shown["headline"].as_str().unwrap().contains(
            "elements +0 -0 ~1 reordered; palette +0 -0 ~0 reordered; views +0 -0 reordered)"
        ),
        "{shown}"
    );
    let diff = &shown["diff"];
    assert_eq!(diff["elements"]["changed"][0]["id"], "hat");
    assert_eq!(diff["elements"]["order_after"], json!(["coat", "hat"]));
    assert_eq!(diff["palette"]["order_after"], json!(["Sea", "Oilskin"]));
    assert_eq!(diff["views"]["order_after"], json!(["side", "front"]));
    assert_eq!(count(&api, "character_spec_versions").await, 1);
}

#[tokio::test]
async fn every_compact_preview_says_whether_it_can_be_undone() {
    let (api, _llm) = start().await;
    install_workflow(&api);
    let id = create_character(&api, json!({"name": "Mara", "spec": spec()})).await;
    let output = completed_run(&api, 1, Some(json!({"id": id, "spec_version": 1}))).await;
    let sketch = upload(&api, 30).await;
    let created = preview(&api, "create_character", json!({"name": "Ida"}))
        .await
        .unwrap();
    let attach = preview(
        &api,
        "attach_reference",
        json!({"character_id": id, "upload_id": sketch, "role": "sketch"}),
    )
    .await
    .unwrap();
    let approve = preview(
        &api,
        "decide_output",
        json!({"character_id": id, "output_id": output, "spec_version": 1, "decision": "approved"}),
    )
    .await
    .unwrap();
    let reference = api_json(
        &api,
        &format!("/api/v1/characters/{id}/references"),
        &json!({"upload_id": sketch, "role": "mask"}),
    )
    .await;
    let remove = preview(
        &api,
        "remove_reference",
        json!({"character_id": id, "reference_id": reference["id"]}),
    )
    .await
    .unwrap();
    assert_eq!(
        [&created, &attach, &approve, &remove].map(|shown| shown["undoable"].clone()),
        [json!(false), json!(true), json!(true), json!(false)]
    );
}

#[tokio::test]
async fn an_upload_id_anywhere_in_the_arguments_must_be_one_the_user_attached() {
    let (api, llm) = start().await;
    let mine = upload(&api, 40).await;
    let theirs = upload(&api, 41).await;
    let conversation = start_conversation(&api, "Scan").await;
    let hiding = |upload: &str| {
        let mut nested = spec();
        nested["elements"][0]["description"] = json!(upload);
        json!({"name": "Hider", "spec": nested})
    };

    // create_character declares no upload, so only the generic scan can refuse it.
    let turn = propose(
        &api,
        &llm,
        &conversation,
        "create_character",
        hiding(&theirs),
        &[&mine],
    )
    .await;
    assert!(turn.required.is_none());
    let error = turn.tool_results[0].error.as_deref().unwrap();
    assert!(
        error.contains("not attached by the user in this conversation"),
        "{error}"
    );
    assert!(error.contains("nothing was done"), "{error}");
    assert_eq!(count(&api, "assistant_tool_confirmations").await, 0);

    // A string that is not an upload ID, and an upload the user attached, pass.
    let elsewhere = start_conversation(&api, "Not an ID").await;
    let turn = propose(
        &api,
        &llm,
        &elsewhere,
        "create_character",
        hiding("sha256:short"),
        &[],
    )
    .await;
    assert!(turn.required.is_some(), "{:?}", turn.tool_results);
    let turn = propose(
        &api,
        &llm,
        &conversation,
        "create_character",
        hiding(&mine),
        &[],
    )
    .await;
    let required = turn.required.expect("an attached upload is allowed");

    // Replacement arguments are scanned too.
    let swapped = client(&api)
        .preview_assistant_confirmation(
            &conversation,
            &required.confirmation_id,
            &AssistantConfirmationPreviewRequest {
                arguments: hiding(&theirs),
            },
        )
        .await
        .expect_err("refused");
    assert_eq!(problem_status(swapped), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(count(&api, "characters").await, 0);

    // An Edit decision is scanned too, even with a token from a valid preview.
    let reviewed = client(&api)
        .preview_assistant_confirmation(
            &conversation,
            &required.confirmation_id,
            &AssistantConfirmationPreviewRequest {
                arguments: hiding(&mine),
            },
        )
        .await
        .unwrap();
    let edit = client(&api)
        .decide_assistant_confirmation(
            &conversation,
            &required.confirmation_id,
            &AssistantConfirmationRequest {
                decision: AssistantConfirmationDecisionKind::Edit,
                arguments: Some(hiding(&theirs)),
                reason: None,
                preview_token: Some(reviewed.preview_token),
            },
        )
        .await;
    let Err(Error::Problem(problem)) = edit else {
        panic!("an edit that swaps in an unattached upload must be refused");
    };
    assert_eq!(problem.status, 422);
    assert!(
        problem.detail.contains("not attached by the user"),
        "{}",
        problem.detail
    );
    assert_eq!(count(&api, "characters").await, 0);
}

#[tokio::test]
async fn only_a_stored_upload_is_enforced_so_a_lookalike_digest_passes() {
    let (api, llm) = start().await;
    let conversation = start_conversation(&api, "Lookalike").await;
    let lookalike = format!("sha256:{}", "ab".repeat(32));
    let mut nested = spec();
    nested["elements"][0]["description"] = json!(format!("cf. {lookalike}"));
    nested["style_notes"] = json!(lookalike);
    let turn = propose(
        &api,
        &llm,
        &conversation,
        "create_character",
        json!({"name": "Lookalike", "spec": nested}),
        &[],
    )
    .await;
    assert!(turn.required.is_some(), "{:?}", turn.tool_results);

    // The same shape that is a stored upload is enforced.
    let stored = upload(&api, 60).await;
    let other = start_conversation(&api, "Stored").await;
    let mut hiding = spec();
    hiding["style_notes"] = json!(stored);
    let turn = propose(
        &api,
        &llm,
        &other,
        "create_character",
        json!({"name": "Hider", "spec": hiding}),
        &[],
    )
    .await;
    assert!(turn.required.is_none());
    assert!(turn.tool_results[0]
        .error
        .as_deref()
        .unwrap()
        .contains("not attached by the user"));
}

fn mentions_upload(schema: &Value) -> bool {
    match schema {
        Value::Object(entries) => entries.iter().any(|(key, value)| {
            let named = key.contains("upload") || key.contains("image");
            let open_map = key == "parameters" && value.get("properties").is_none();
            named || open_map || mentions_upload(value)
        }),
        Value::Array(items) => items.iter().any(mentions_upload),
        _ => false,
    }
}

/// Fills the required properties of a schema, putting `upload` wherever a tool
/// could name one.
fn sample(schema: &Value, upload: &str) -> Value {
    if let Some(choices) = schema["enum"].as_array() {
        return choices[0].clone();
    }
    match schema["type"].as_str() {
        Some("object") => {
            let mut object = serde_json::Map::new();
            for (name, property) in schema["properties"].as_object().into_iter().flatten() {
                let required = schema["required"]
                    .as_array()
                    .is_some_and(|names| names.iter().any(|required| required == name));
                let value = match name.as_str() {
                    "workflow_id" => json!("contract-workflow"),
                    "parameters" => json!({"source_image": upload}),
                    _ if name.contains("upload") => json!(upload),
                    _ if required || name.contains("image") => sample(property, upload),
                    _ => continue,
                };
                object.insert(name.clone(), value);
            }
            Value::Object(object)
        }
        Some("array") => json!([sample(&schema["items"], upload)]),
        Some("integer") => json!(1),
        Some("number") => json!(1.0),
        Some("boolean") => json!(false),
        _ => json!("x"),
    }
}

#[tokio::test]
async fn every_tool_that_can_carry_an_upload_declares_it() {
    let (api, _llm) = start().await;
    install_image_workflow(&api).await;
    let sentinel = format!("sha256:{}", "e".repeat(64));
    let tools = builtin_assistant_tools(
        api.core.clone(),
        LlmRoles::new(&api.core.config().llm, None),
    );
    let mut checked = Vec::new();
    for tool in &tools {
        if !mentions_upload(&tool.json_schema()) {
            continue;
        }
        let mut arguments = sample(&tool.json_schema(), &sentinel);
        if let Some(object) = arguments.as_object_mut() {
            if object.contains_key("workflow_id") {
                object.insert("workflow_revision".into(), json!("any"));
            }
        }
        let declared = tool.referenced_uploads(&arguments).await.unwrap();
        assert!(
            declared.contains(&sentinel),
            "{} can carry an upload but does not declare it: {arguments}",
            tool.name()
        );
        checked.push(tool.name().to_owned());
    }
    checked.sort();
    assert_eq!(
        checked,
        [
            "attach_reference",
            "propose_run",
            "submit_run",
            "submit_variations"
        ]
    );
}

#[tokio::test]
async fn a_corrupt_upload_is_refused_before_anything_is_stored() {
    let (api, llm) = start().await;
    let client = client(&api);
    let character = create_character(&api, json!({"name": "Mara"})).await;
    let damaged = upload(&api, 50).await;
    let intact = upload(&api, 51).await;
    let conversation = start_conversation(&api, "Corrupt").await;
    llm.set_scripts([text_script("noted")]);
    drain(
        client
            .send_assistant_message(
                &conversation,
                &message("two sketches", &[&damaged, &intact]),
            )
            .await
            .unwrap(),
    )
    .await;
    let digest = damaged.strip_prefix("sha256:").unwrap();
    let image = api.core.config().uploads.join(digest).join("image");
    std::fs::write(&image, b"not the image that was uploaded").unwrap();

    // A new message cannot attach it.
    let error = client
        .send_assistant_message(&conversation, &message("here", &[&damaged]))
        .await
        .err()
        .expect("a corrupt attachment is refused");
    assert_eq!(problem_status(error), StatusCode::BAD_REQUEST);
    let detail = client
        .assistant_conversation(&conversation, &Default::default())
        .await
        .unwrap();
    assert_eq!(
        detail.messages.len(),
        2,
        "the refused message stored nothing"
    );

    // Nor can an earlier attachment that has since been damaged be attached to a character.
    let turn = propose(
        &api,
        &llm,
        &conversation,
        "attach_reference",
        json!({"character_id": character, "upload_id": damaged, "role": "sketch"}),
        &[],
    )
    .await;
    assert!(turn.required.is_none(), "no card for an unreadable image");
    let error = turn.tool_results[0].error.as_deref().unwrap();
    assert!(
        error.contains("cannot be read from the upload store"),
        "{error}"
    );
    assert_eq!(count(&api, "character_references").await, 0);
}

#[tokio::test]
async fn a_run_image_parameter_that_is_not_a_string_says_so() {
    let (api, llm) = start().await;
    let revision = install_image_workflow(&api).await;
    let conversation = start_conversation(&api, "Kind").await;
    for (value, kind) in [(json!(5), "a number"), (json!({"id": "x"}), "an object")] {
        let turn = propose(
            &api,
            &llm,
            &conversation,
            "propose_run",
            json!({
                "workflow_id": "contract-workflow",
                "workflow_revision": revision,
                "preset": "fast",
                "parameters": {"source_image": value}
            }),
            &[],
        )
        .await;
        let error = turn.tool_results[0].error.as_deref().unwrap();
        assert!(
            error.contains(
                "parameter 'source_image' is an image upload and must be the upload_id string"
            ) && error.contains(kind),
            "{error}"
        );
    }
}

#[tokio::test]
async fn a_preset_that_binds_an_image_is_shown_in_the_full_card() {
    let (api, llm) = start().await;
    let revision = install_image_workflow(&api).await;
    let preset_image = upload(&api, 60).await;
    let manifest_path = api.core.config().workflows.join("contract.genaimage.json");
    let mut manifest: Value =
        serde_json::from_slice(&std::fs::read(&manifest_path).unwrap()).unwrap();
    manifest["presets"]["fast"]["source_image"] = json!(preset_image);
    std::fs::write(
        &manifest_path,
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
    let revision_with_preset = api
        .core
        .load_workflow_by_id("contract-workflow")
        .unwrap()
        .unwrap()
        .revision();
    assert_ne!(revision, revision_with_preset);

    // The preset is workflow configuration, not an assistant choice, so no
    // attachment is needed and the image is shown with the other values.
    let conversation = start_conversation(&api, "Preset").await;
    let turn = propose(
        &api,
        &llm,
        &conversation,
        "submit_run",
        json!({
            "workflow_id": "contract-workflow",
            "workflow_revision": revision_with_preset,
            "preset": "fast",
            "parameters": {}
        }),
        &[],
    )
    .await;
    let required = turn
        .required
        .unwrap_or_else(|| panic!("a preset image is accepted: {:?}", turn.tool_results));
    assert_eq!(required.tier, AssistantConfirmationTier::Full);
    assert_eq!(
        required.preview.unwrap()["parameters"]["source_image"],
        preset_image
    );
}
