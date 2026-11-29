mod common;

use std::{fs, path::PathBuf, sync::atomic::Ordering, time::Duration};

use common::ApiHarness;
use genaimage_api::{
    BatchPreviewResponse, BatchResponse, BatchState, RunListResponse, WorkflowDetails,
};
use reqwest::{Method, Response, StatusCode};
use serde_json::{json, Value};
use tokio::time::{sleep, Instant};

const BATCHES: &str = "/api/v1/batches";
const CHECKPOINT: &str = "b.safetensors";

fn install_pack(api: &ApiHarness) {
    let dir = api.core.config().packs[0].join("gen");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("pack.toml"),
        "id = 'gen'\nversion = '1'\nworkflows = ['wf.genaimage.json']\ncheckpoint_profiles = 'checkpoints.toml'\n",
    )
    .unwrap();
    fs::write(
        dir.join("workflow.api.json"),
        r#"{"3": {"class_type": "KSampler", "inputs": {"seed": 1, "steps": 20, "cfg": 7.5}},
            "4": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": "a.ckpt"}},
            "9": {"class_type": "SaveImage", "inputs": {"filename_prefix": "g"}}}"#,
    )
    .unwrap();
    fs::write(
        dir.join("wf.genaimage.json"),
        r#"{
            "schema_version": 2, "id": "gen-flow", "version": "1", "workflow": "workflow.api.json",
            "parameters": {
                "seed": {"node": "3", "input": "seed", "kind": "seed", "default": 5},
                "steps": {"node": "3", "input": "steps", "kind": "integer", "default": 20, "minimum": 1, "maximum": 100},
                "cfg": {"node": "3", "input": "cfg", "kind": "number", "default": 7.5},
                "checkpoint": {"node": "4", "input": "ckpt_name", "kind": "string", "default": "b.safetensors"}
            },
            "presets": {"portrait": {"steps": 30}},
            "outputs": [{"node": "9", "kind": "image"}]
        }"#,
    )
    .unwrap();
    write_profiles(&dir, "2.0");
    *api.fake.object_info_override.lock().unwrap() = Some(json!({
        "KSampler": {},
        "SaveImage": {},
        "CheckpointLoaderSimple": {"input": {"required": {"ckpt_name": [[CHECKPOINT], {}]}}}
    }));
}

fn write_profiles(dir: &std::path::Path, cfg: &str) {
    fs::write(
        dir.join("checkpoints.toml"),
        format!(
            "[[profiles]]\nid = 'base'\nlabel = 'Base'\ncheckpoints = ['{CHECKPOINT}']\n[profiles.values]\nsteps = 28\ncfg = {cfg}\n"
        ),
    )
    .unwrap();
}

async fn profile_revision(api: &ApiHarness) -> String {
    let details: WorkflowDetails = api.get_json("/api/v1/workflows/gen-flow").await;
    details.checkpoint_profiles[0].revision.clone()
}

async fn create_character(api: &ApiHarness) -> String {
    let created: Value = api
        .post_json(
            "/api/v1/characters",
            &json!({"name": "Mara", "spec": {
                "summary": "A lighthouse keeper", "elements": [], "palette": [],
                "views": ["front"], "style_notes": "Gouache"
            }}),
        )
        .await;
    created["character"]["id"].as_str().unwrap().to_owned()
}

async fn linked_request(api: &ApiHarness, character: &str) -> Value {
    let details: WorkflowDetails = api.get_json("/api/v1/workflows/gen-flow").await;
    json!({
        "workflow": "gen-flow",
        "workflow_revision": details.revision.unwrap(),
        "preset": "portrait",
        "parameters": {"checkpoint": CHECKPOINT, "cfg": 3.5},
        "sweep": {"seeds": {"parameter": "seed", "values": [18446744073709551615_u64, 7, 9007199254740993_u64]}},
        "max_items": 3,
        "checkpoint_profile": "base",
        "checkpoint_profile_revision": profile_revision(api).await,
        "character": {"id": character, "spec_version": 1}
    })
}

async fn post(api: &ApiHarness, path: &str, key: Option<&str>, body: &Value) -> Response {
    let mut request = api.request(Method::POST, path);
    if let Some(key) = key {
        request = request.header("Idempotency-Key", key);
    }
    request.json(body).send().await.unwrap()
}

async fn settled(api: &ApiHarness, id: &str) -> BatchResponse {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let current: BatchResponse = api.get_json(&format!("{BATCHES}/{id}")).await;
        if current.state != BatchState::Submitting {
            return current;
        }
        assert!(Instant::now() < deadline, "batch stayed submitting");
        sleep(Duration::from_millis(10)).await;
    }
}

fn preflight(api: &ApiHarness, run_id: &str) -> Value {
    let run = api.core.get_run(run_id).unwrap();
    serde_json::from_slice(&fs::read(PathBuf::from(run.output_dir).join("preflight.json")).unwrap())
        .unwrap()
}

fn assert_nothing_written(api: &ApiHarness) {
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 0);
    assert!(api.core.list_runs(10).unwrap().is_empty());
}

#[tokio::test]
async fn a_linked_batch_previews_sources_and_records_the_link_and_profile_in_every_run() {
    let api = ApiHarness::start().await;
    install_pack(&api);
    let character = create_character(&api).await;
    let body = linked_request(&api, &character).await;

    let preview: BatchPreviewResponse = post(&api, &format!("{BATCHES}/preview"), None, &body)
        .await
        .json()
        .await
        .unwrap();
    let pin = preview.checkpoint_profile.as_ref().unwrap();
    assert_eq!(
        (pin.id.as_str(), pin.revision.as_str()),
        (
            "base",
            body["checkpoint_profile_revision"].as_str().unwrap()
        )
    );
    assert_eq!(preview.character.as_ref().unwrap().id, character);
    let first = &preview.items[0];
    let sources: Value = serde_json::to_value(&first.value_sources).unwrap();
    assert_eq!(
        sources,
        json!({"seed": "user", "steps": "preset", "cfg": "user", "checkpoint": "user"})
    );
    assert_eq!(
        serde_json::to_string(&first.effective_parameters).unwrap(),
        r#"{"cfg":3.5,"checkpoint":"b.safetensors","seed":18446744073709551615,"steps":30}"#
    );
    assert_nothing_written(&api);
    assert!(api.core.list_runs(10).unwrap().is_empty());

    let response = post(&api, BATCHES, Some("linked"), &body).await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let created: BatchResponse = response.json().await.unwrap();
    assert_eq!(created.character.as_ref().unwrap().id, character);
    assert_eq!(created.checkpoint_profile.as_deref(), Some("base"));
    let batch = settled(&api, &created.id).await;
    assert_eq!(batch.state, BatchState::Submitted);
    assert_eq!(api.fake.prompt_calls.load(Ordering::SeqCst), 3);

    let graphs = api.fake.submitted_graphs.lock().unwrap().clone();
    let seeds: Vec<String> = graphs
        .iter()
        .map(|graph| graph["3"]["inputs"]["seed"].to_string())
        .collect();
    assert_eq!(seeds, ["18446744073709551615", "7", "9007199254740993"]);
    for graph in &graphs {
        assert_eq!(
            graph["3"]["inputs"]["steps"], 30,
            "the preset beats the profile"
        );
        assert_eq!(graph["3"]["inputs"]["cfg"].to_string(), "3.5");
    }
    for item in &batch.items {
        let run_id = item.run_id.as_deref().unwrap();
        let recorded = preflight(&api, run_id);
        assert_eq!(recorded["checkpoint_profile"], "base");
        assert_eq!(
            recorded["checkpoint_profile_revision"],
            body["checkpoint_profile_revision"]
        );
        assert_eq!(
            recorded["character"],
            json!({"id": character, "spec_version": 1})
        );
        assert_eq!(
            api.core.get_run(run_id).unwrap().character.unwrap().id,
            character
        );
    }

    let of_character: RunListResponse = api
        .get_json(&format!("/api/v1/characters/{character}/runs"))
        .await;
    assert_eq!(of_character.runs.len(), 3);

    api.fake.complete.store(true, Ordering::SeqCst);
    let last = batch.items[2].run_id.clone().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while api.core.get_run(&last).unwrap().status != genaimage_core::RunStatus::Completed {
        assert!(Instant::now() < deadline, "the last run did not complete");
        sleep(Duration::from_millis(50)).await;
    }
    let manifest: Value = api.get_json(&format!("/api/v1/runs/{last}/manifest")).await;
    assert_eq!(
        manifest["character"],
        json!({"id": character, "spec_version": 1})
    );
    assert_eq!(manifest["checkpoint_profile"], "base");
    let outputs = api
        .core
        .characters()
        .list_outputs(
            &character,
            genaimage_core::characters::CharacterRunQuery::default(),
        )
        .await
        .unwrap();
    assert_eq!(outputs.outputs.len(), 1);
    assert_eq!(outputs.outputs[0].output.run_id, last);
}

#[tokio::test]
async fn a_stale_profile_revision_on_a_batch_is_a_409_with_nothing_written() {
    let api = ApiHarness::start().await;
    install_pack(&api);
    let character = create_character(&api).await;
    let body = linked_request(&api, &character).await;
    write_profiles(&api.core.config().packs[0].join("gen"), "2.5");
    for (path, key) in [
        (format!("{BATCHES}/preview"), None),
        (BATCHES.into(), Some("stale")),
    ] {
        let response = post(&api, &path, key, &body).await;
        let problem = ApiHarness::assert_typed_problem(
            response,
            StatusCode::CONFLICT,
            "urn:genaimage:problem:checkpoint-profile-changed",
        )
        .await;
        assert!(
            problem.detail.contains("checkpoint profile"),
            "{}",
            problem.detail
        );
    }
    assert_nothing_written(&api);
    let batches: genaimage_api::BatchListResponse = api.get_json(BATCHES).await;
    assert!(batches.batches.is_empty());
}

#[tokio::test]
async fn an_inconsistent_link_is_refused_before_anything_is_written() {
    let api = ApiHarness::start().await;
    install_pack(&api);
    let character = create_character(&api).await;
    let good = linked_request(&api, &character).await;

    let mut orphan_revision = good.clone();
    orphan_revision
        .as_object_mut()
        .unwrap()
        .remove("checkpoint_profile");
    let mut unknown_character = good.clone();
    unknown_character["character"]["id"] = json!("char-nope");
    let mut missing_version = good.clone();
    missing_version["character"]["spec_version"] = json!(9);
    let mut unlisted_checkpoint = good.clone();
    unlisted_checkpoint["parameters"]["checkpoint"] = json!("other.safetensors");
    for (body, status, kind) in [
        (orphan_revision, StatusCode::BAD_REQUEST, "about:blank"),
        (
            unknown_character,
            StatusCode::NOT_FOUND,
            "urn:genaimage:problem:character-not-found",
        ),
        (
            missing_version,
            StatusCode::NOT_FOUND,
            "urn:genaimage:problem:character-spec-version-not-found",
        ),
        (
            unlisted_checkpoint,
            StatusCode::UNPROCESSABLE_ENTITY,
            "about:blank",
        ),
    ] {
        let response = post(&api, BATCHES, Some("refused"), &body).await;
        ApiHarness::assert_typed_problem(response, status, kind).await;
    }
    assert_nothing_written(&api);
    // The key was never reserved by a refused request.
    let response = post(&api, BATCHES, Some("refused"), &good).await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
}

#[tokio::test]
async fn a_batch_without_a_link_names_no_profile_and_applies_none() {
    let api = ApiHarness::start().await;
    install_pack(&api);
    let mut body = linked_request(&api, "unused").await;
    for field in [
        "checkpoint_profile",
        "checkpoint_profile_revision",
        "character",
    ] {
        body.as_object_mut().unwrap().remove(field);
    }
    let preview: BatchPreviewResponse = post(&api, &format!("{BATCHES}/preview"), None, &body)
        .await
        .json()
        .await
        .unwrap();
    assert!(preview.checkpoint_profile.is_none() && preview.character.is_none());
    let raw: Value = serde_json::to_value(&preview).unwrap();
    assert!(raw.get("checkpoint_profile").is_none() && raw.get("character").is_none());
    let created: BatchResponse = post(&api, BATCHES, Some("plain"), &body)
        .await
        .json()
        .await
        .unwrap();
    let batch = settled(&api, &created.id).await;
    let recorded = preflight(&api, batch.items[0].run_id.as_deref().unwrap());
    assert!(recorded.get("checkpoint_profile").is_none() && recorded.get("character").is_none());
    let graphs = api.fake.submitted_graphs.lock().unwrap().clone();
    assert_eq!(graphs[0]["3"]["inputs"]["steps"], 30);
}
