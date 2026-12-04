use std::sync::Mutex;

use tempfile::TempDir;
use tokio::{
    sync::{mpsc, Semaphore},
    time::timeout,
};

use super::*;
use crate::{
    async_trait,
    image_backend::{
        BackendEvent, EventMonitor, HistorySnapshot, OutputReference, PromptResponse,
        QueueSnapshot, UploadResponse,
    },
    ExtensionRegistry, HarnessConfig,
};

const IMAGE: &[u8] = b"fake image output";

#[derive(Default)]
struct FakeImageBackend {
    state: Arc<Mutex<FakeState>>,
    endpoint: String,
}

#[derive(Default)]
struct FakeState {
    lose_submit_response: bool,
    submission_warnings: bool,
    submission: Option<(Value, String, String)>,
    queue_position: Option<QueuePosition>,
    history_outcome: HistoryOutcome,
    delete_requested: bool,
    interrupt_requested: bool,
    downloads: usize,
    submit_gate: Option<Arc<Gate>>,
    object_info_gate: Option<Arc<Gate>>,
    uploaded_inputs: Vec<(PathBuf, Vec<u8>)>,
    upload_gate: Option<Arc<Gate>>,
    queue_gate: Option<Arc<Gate>>,
    history_gate: Option<Arc<Gate>>,
    download_gate: Option<Arc<Gate>>,
    queue_once_gate: Option<Arc<Gate>>,
    interrupt_gate: Option<Arc<Gate>>,
    fail_interrupt: bool,
}

struct Gate {
    entered: mpsc::UnboundedSender<()>,
    release: Semaphore,
}

impl Gate {
    async fn wait(&self) {
        self.entered.send(()).unwrap();
        self.release.acquire().await.unwrap().forget();
    }
}

fn new_gate() -> (Arc<Gate>, mpsc::UnboundedReceiver<()>) {
    let (entered, receiver) = mpsc::unbounded_channel();
    (
        Arc::new(Gate {
            entered,
            release: Semaphore::new(0),
        }),
        receiver,
    )
}

#[derive(Clone, Copy)]
enum QueuePosition {
    Pending,
    Running,
}

#[async_trait]
impl ImageBackend for FakeImageBackend {
    fn name(&self) -> &str {
        "fake backend"
    }

    fn base_url(&self) -> &str {
        if self.endpoint.is_empty() {
            "fake://local"
        } else {
            &self.endpoint
        }
    }

    async fn health(&self) -> Result<BackendHealth> {
        Ok(BackendHealth {
            system: json!({"ready": true}),
        })
    }

    async fn object_info(&self) -> Result<Value> {
        let gate = self.state.lock().unwrap().object_info_gate.take();
        if let Some(gate) = gate {
            gate.wait().await;
        }
        Ok(
            json!({"KSampler": {}, "CheckpointLoaderSimple": {}, "SaveImage": {}, "LoadImage": {}, "LoadImageMask": {}}),
        )
    }

    async fn submit(
        &self,
        workflow: &Value,
        client_id: &str,
        prompt_id: &str,
    ) -> Result<PromptResponse> {
        let (gate, response) = {
            let mut state = self.state.lock().unwrap();
            assert!(
                state.submission.is_none(),
                "must not submit the same run twice"
            );
            state.submission = Some((workflow.clone(), client_id.to_owned(), prompt_id.to_owned()));
            if state.lose_submit_response {
                return Err(HarnessError::Backend {
                    backend: self.name().to_owned(),
                    message: "submit response lost".to_owned(),
                });
            }
            state.queue_position = Some(QueuePosition::Pending);
            let response = PromptResponse {
                prompt_id: prompt_id.to_owned(),
                number: None,
                node_errors: if state.submission_warnings {
                    json!({"node": "invalid"})
                } else {
                    Value::Null
                },
            };
            (state.submit_gate.clone(), response)
        };
        if let Some(gate) = gate {
            gate.wait().await;
        }
        Ok(response)
    }

    async fn queue(&self) -> Result<QueueSnapshot> {
        let gate = {
            let mut state = self.state.lock().unwrap();
            state
                .queue_once_gate
                .take()
                .or_else(|| state.queue_gate.clone())
        };
        if let Some(gate) = gate {
            gate.wait().await;
        }
        let state = self.state.lock().unwrap();
        let mut snapshot = QueueSnapshot {
            running: vec![],
            pending: vec![],
            raw: Value::Null,
        };
        if let Some(position) = state.queue_position {
            let id = state.submission.as_ref().unwrap().2.clone();
            match position {
                QueuePosition::Pending => snapshot.pending.push(id),
                QueuePosition::Running => snapshot.running.push(id),
            }
        }
        Ok(snapshot)
    }

    async fn history(&self, prompt_id: &str) -> Result<HistorySnapshot> {
        let gate = self.state.lock().unwrap().history_gate.clone();
        if let Some(gate) = gate {
            gate.wait().await;
        }
        let state = self.state.lock().unwrap();
        assert_eq!(prompt_id, state.submission.as_ref().unwrap().2);
        let success = state.history_outcome == HistoryOutcome::Completed;
        Ok(HistorySnapshot {
            prompt_id: prompt_id.to_owned(),
            outcome: state.history_outcome,
            outputs: if success {
                vec![OutputReference {
                    node_id: "9".to_owned(),
                    kind: "images".to_owned(),
                    filename: "result.png".to_owned(),
                    subfolder: String::new(),
                    output_type: "output".to_owned(),
                }]
            } else {
                vec![]
            },
            raw: json!({"id": prompt_id, "outcome": state.history_outcome}),
        })
    }

    async fn delete_queued(&self, prompt_id: &str) -> Result<Value> {
        let mut state = self.state.lock().unwrap();
        assert_eq!(prompt_id, state.submission.as_ref().unwrap().2);
        assert!(matches!(state.queue_position, Some(QueuePosition::Pending)));
        state.delete_requested = true;
        Ok(Value::Null)
    }

    async fn interrupt(&self, prompt_id: &str) -> Result<Value> {
        let gate = self.state.lock().unwrap().interrupt_gate.clone();
        if let Some(gate) = gate {
            gate.wait().await;
        }
        let mut state = self.state.lock().unwrap();
        assert_eq!(prompt_id, state.submission.as_ref().unwrap().2);
        assert!(matches!(state.queue_position, Some(QueuePosition::Running)));
        state.interrupt_requested = true;
        if state.fail_interrupt {
            return Err(HarnessError::CancellationRejected(
                "test interrupt rejection".to_owned(),
            ));
        }
        Ok(Value::Null)
    }

    async fn upload_image(&self, path: &Path) -> Result<UploadResponse> {
        let gate = self.state.lock().unwrap().upload_gate.take();
        if let Some(gate) = gate {
            gate.wait().await;
        }
        let bytes = fs::read(path)?;
        self.state
            .lock()
            .unwrap()
            .uploaded_inputs
            .push((path.to_owned(), bytes));
        Ok(UploadResponse {
            name: path.file_name().unwrap().to_str().unwrap().to_owned(),
            subfolder: String::new(),
            kind: "input".into(),
        })
    }

    async fn download_output(&self, output: &OutputReference) -> Result<Vec<u8>> {
        let gate = self.state.lock().unwrap().download_gate.clone();
        if let Some(gate) = gate {
            gate.wait().await;
        }
        assert_eq!(output.filename, "result.png");
        self.state.lock().unwrap().downloads += 1;
        Ok(IMAGE.to_vec())
    }

    async fn monitor_events(&self, client_id: &str) -> Result<EventMonitor> {
        let state = self.state.lock().unwrap();
        let (_, submitted_client, prompt_id) = state.submission.as_ref().unwrap();
        assert_eq!(client_id, submitted_client);
        let (sender, receiver) = mpsc::channel(2);
        for id in ["unrelated-prompt", prompt_id] {
            sender
                .try_send(BackendEvent {
                    event_type: "progress".to_owned(),
                    prompt_id: Some(id.to_owned()),
                    node_id: Some("3".to_owned()),
                    value: Some(4),
                    maximum: Some(10),
                    message: None,
                    raw: Value::Null,
                })
                .unwrap();
        }
        Ok(EventMonitor::new(
            receiver,
            tokio::spawn(async { drop(sender) }),
        ))
    }
}

fn test_config(workspace: &Path) -> crate::ResolvedConfig {
    HarnessConfig::load_with(workspace, None, workspace, |key| match key {
        "HOME" | "XDG_CONFIG_HOME" | "XDG_DATA_HOME" => Some(workspace.display().to_string()),
        _ => None,
    })
    .unwrap()
}

fn setup(lose_submit_response: bool) -> (TempDir, Harness, Arc<Mutex<FakeState>>, RunRequest) {
    let workspace = tempfile::tempdir().unwrap();
    let mut config = test_config(workspace.path());
    config.state_database = workspace.path().join("state.sqlite3");
    config.runs = workspace.path().join("runs");
    fs::create_dir_all(&config.workflows).unwrap();
    fs::write(
        config.workflows.join("workflow.api.json"),
        include_str!("../../tests/fixtures/contract-workflow.api.json"),
    )
    .unwrap();
    fs::write(
        config.workflows.join("contract.genaimage.json"),
        include_str!("../../tests/fixtures/contract-workflow.genaimage.json"),
    )
    .unwrap();
    let state = Arc::new(Mutex::new(FakeState {
        lose_submit_response,
        ..FakeState::default()
    }));
    let registry = ExtensionRegistry::from_config(&config, |_| {
        Ok(FakeImageBackend {
            state: Arc::clone(&state),
            ..Default::default()
        })
    })
    .unwrap();
    assert!(registry.image_backend("local").is_none());
    let backend = registry
        .image_backend(crate::extensions::COMFYUI_BACKEND)
        .unwrap();
    let harness = Harness::new(config, backend).unwrap();
    let request = RunRequest {
        workflow_revision: None,
        checkpoint_profile: None,
        checkpoint_profile_revision: None,
        character: None,
        workflow: "contract-workflow".to_owned(),
        preset: Some("fast".to_owned()),
        parameters: BTreeMap::from([("seed".to_owned(), json!(123))]),
        version: None,
    };
    (workspace, harness, state, request)
}

#[tokio::test]
async fn path_only_backend_uploads_verified_snapshots_for_submit_and_rerun() {
    let (workspace, harness, state, mut request) = setup(true);
    let root = &harness.config.workflows;
    let graph_path = root.join("workflow.api.json");
    let manifest_path = root.join("contract.genaimage.json");
    let mut graph: Value = serde_json::from_slice(&fs::read(&graph_path).unwrap()).unwrap();
    let mut manifest: Value = serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    let references = [
        ("reference", "12", "LoadImage", b"original".as_slice()),
        ("reference_mask", "13", "LoadImageMask", b"mask".as_slice()),
    ];
    for (parameter, node, class, bytes) in references {
        graph[node] = json!({"class_type": class, "inputs": {"image": "default.png"}});
        manifest["parameters"][parameter] =
            json!({"node":node, "input":"image", "kind":"image_upload", "required":true});
        let filename = format!("{parameter}.png");
        fs::write(workspace.path().join(&filename), bytes).unwrap();
        request.parameters.insert(parameter.into(), json!(filename));
    }
    fs::write(&graph_path, serde_json::to_vec(&graph).unwrap()).unwrap();
    let original_manifest = serde_json::to_vec(&manifest).unwrap();
    fs::write(&manifest_path, &original_manifest).unwrap();
    let (gate, mut entered) = new_gate();
    state.lock().unwrap().upload_gate = Some(gate.clone());
    let submit = {
        let harness = harness.clone();
        tokio::spawn(async move { harness.submit(request).await.unwrap() })
    };
    timeout(Duration::from_secs(2), entered.recv())
        .await
        .unwrap()
        .unwrap();
    let first_reference = workspace.path().join("reference.png");
    fs::write(&first_reference, b"modified").unwrap();
    gate.release.add_permits(1);
    let source = submit.await.unwrap();
    fs::write(&first_reference, b"original").unwrap();
    assert_eq!(source.status, RunStatus::UnknownSubmission);
    let before = serde_json::to_value(harness.repository.get(&source.id).unwrap()).unwrap();
    let source_preflight = Path::new(&source.output_dir).join("preflight.json");
    let preflight_before = fs::read(&source_preflight).unwrap();
    let preflight: Value = serde_json::from_slice(&preflight_before).unwrap();
    assert_eq!(
        preflight["source_inputs"][0]["sha256"],
        hex::encode(Sha256::digest(b"original"))
    );

    let (gate, mut entered) = new_gate();
    {
        let mut state = state.lock().unwrap();
        state.object_info_gate = Some(gate.clone());
        state.submission = None;
        state.lose_submit_response = false;
    }
    let rerun = {
        let harness = harness.clone();
        let id = source.id.clone();
        tokio::spawn(async move { harness.rerun("rerun".into(), id).await.unwrap() })
    };
    timeout(Duration::from_secs(2), entered.recv())
        .await
        .unwrap()
        .unwrap();
    for (parameter, ..) in references {
        fs::write(
            workspace.path().join(format!("{parameter}.png")),
            b"modified",
        )
        .unwrap();
    }
    fs::write(&graph_path, b"{}").unwrap();
    fs::write(&manifest_path, b"{}").unwrap();
    gate.release.add_permits(1);
    let result = rerun.await.unwrap();
    let run = result.run;
    assert!(!result.replayed);
    assert_ne!(run.id, source.id);
    assert_ne!(run.prompt_id, source.prompt_id);
    assert_eq!(run.rerun_of.as_deref(), Some(source.id.as_str()));
    assert_eq!(run.parameters, source.parameters);
    assert_eq!(run.workflow_version, source.workflow_version);
    assert_eq!(run.workflow_sha256, source.workflow_sha256);
    assert_eq!(
        run.workflow_manifest_sha256,
        source.workflow_manifest_sha256
    );
    {
        let state = state.lock().unwrap();
        let expected = references.iter().cycle().take(4);
        assert_eq!(state.uploaded_inputs.len(), 4);
        for ((path, actual), (parameter, _, _, bytes)) in state.uploaded_inputs.iter().zip(expected)
        {
            let filename = format!("{parameter}.png");
            assert_eq!(path.file_name().unwrap(), filename.as_str());
            assert_ne!(*path, workspace.path().join(filename));
            assert_eq!(actual.as_slice(), *bytes);
            assert!(
                !path.exists(),
                "snapshot should be removed: {}",
                path.display()
            );
        }
        let prompt = &state.submission.as_ref().unwrap().0;
        assert_eq!(prompt["3"]["inputs"], json!({"seed": 123, "steps": 10}));
    }
    assert_eq!(
        fs::read(Path::new(&run.output_dir).join("workflow-manifest.json")).unwrap(),
        original_manifest
    );
    assert_eq!(
        serde_json::to_value(harness.repository.get(&source.id).unwrap()).unwrap(),
        before
    );
    assert_eq!(fs::read(source_preflight).unwrap(), preflight_before);
    let replay = harness.rerun("rerun".into(), source.id).await.unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.run.id, run.id);
}

fn character_spec() -> crate::characters::CharacterSpec {
    crate::characters::CharacterSpec {
        summary: "A lighthouse keeper".into(),
        elements: vec![],
        palette: vec![],
        views: vec![],
        style_notes: None,
    }
}

async fn character_link(harness: &Harness) -> CharacterLink {
    let created = harness
        .characters()
        .create_character(
            crate::characters::NewCharacter {
                name: "Keeper".into(),
                spec: Some(character_spec()),
                note: None,
            },
            None,
        )
        .await
        .unwrap();
    CharacterLink {
        id: created.character.id,
        spec_version: 1,
    }
}

#[test]
fn a_request_without_a_character_keeps_its_idempotency_fingerprint_bytes() {
    let (_workspace, _harness, _state, request) = setup(false);
    assert!(request.character.is_none());
    let unpinned = serde_json::to_string(&request).unwrap();
    assert_eq!(
        unpinned,
        r#"{"workflow":"contract-workflow","preset":"fast","parameters":{"seed":123},"version":null}"#
    );
    let pinned = RunRequest {
        workflow_revision: Some("rev".into()),
        ..request.clone()
    };
    assert_eq!(
        serde_json::to_string(&pinned).unwrap(),
        r#"{"workflow":"contract-workflow","preset":"fast","parameters":{"seed":123},"version":null,"workflow_revision":"rev"}"#
    );
    let linked = RunRequest {
        character: Some(CharacterLink {
            id: "char-1".into(),
            spec_version: 2,
        }),
        ..request
    };
    assert_eq!(
        serde_json::to_string(&linked).unwrap(),
        format!(
            r#"{},"character":{{"id":"char-1","spec_version":2}}}}"#,
            unpinned.trim_end_matches('}')
        )
    );
    let parsed: RunRequest = serde_json::from_str(&unpinned).unwrap();
    assert!(parsed.character.is_none());
}

#[tokio::test]
async fn runs_record_their_character_link_in_provenance_and_the_manifest() {
    let (_workspace, harness, state, mut request) = setup(false);
    let link = character_link(&harness).await;
    request.character = Some(link.clone());

    let plain = harness
        .submit(RunRequest {
            character: None,
            ..request.clone()
        })
        .await
        .unwrap();
    let plain_preflight: Value = serde_json::from_slice(
        &fs::read(Path::new(&plain.output_dir).join("preflight.json")).unwrap(),
    )
    .unwrap();
    assert!(plain.character.is_none());
    assert!(plain_preflight.get("character").is_none());
    state.lock().unwrap().submission = None;

    let run = harness.submit(request.clone()).await.unwrap();
    assert_eq!(run.character.as_ref(), Some(&link));
    let preflight: Value = serde_json::from_slice(
        &fs::read(Path::new(&run.output_dir).join("preflight.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        preflight["character"],
        json!({"id": link.id, "spec_version": 1})
    );
    let created = harness
        .run_events(&run.id, 20)
        .unwrap()
        .into_iter()
        .find(|event| event.event_type == "run_created")
        .unwrap();
    assert_eq!(created.payload["character"]["id"], json!(link.id));
    let plain_created = harness
        .run_events(&plain.id, 20)
        .unwrap()
        .into_iter()
        .find(|event| event.event_type == "run_created")
        .unwrap();
    assert!(plain_created.payload.get("character").is_none());

    {
        let mut state = state.lock().unwrap();
        state.queue_position = None;
        state.history_outcome = HistoryOutcome::Completed;
    }
    let completed = harness.reconcile(&run.id).await.unwrap().run;
    assert_eq!(completed.status, RunStatus::Completed);
    let manifest: artifacts::RunManifest =
        serde_json::from_slice(&fs::read(completed.manifest_path.unwrap()).unwrap()).unwrap();
    assert_eq!(manifest.character.as_ref(), Some(&link));
    let stored: Value = serde_json::from_slice(
        &fs::read(Path::new(&run.output_dir).join("run-manifest.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(stored["character"]["spec_version"], json!(1));

    // The link is database state, not process memory.
    let reopened = RunRepository::open(&harness.config().state_database).unwrap();
    assert_eq!(reopened.get(&run.id).unwrap().character, Some(link.clone()));
    assert_eq!(reopened.get(&plain.id).unwrap().character, None);
    let listed = harness
        .characters()
        .list_runs(&link.id, Default::default())
        .await
        .unwrap();
    assert_eq!(
        listed
            .runs
            .iter()
            .map(|run| run.id.as_str())
            .collect::<Vec<_>>(),
        [run.id.as_str()]
    );
    let outputs = harness
        .characters()
        .list_outputs(&link.id, Default::default())
        .await
        .unwrap();
    assert_eq!(outputs.outputs.len(), 1);
    assert_eq!(outputs.outputs[0].output.run_id, run.id);
}

#[tokio::test]
async fn an_unknown_character_or_version_is_rejected_before_anything_is_written() {
    let (_workspace, harness, state, mut request) = setup(false);
    let link = character_link(&harness).await;
    for bad in [
        CharacterLink {
            id: "char-missing".into(),
            spec_version: 1,
        },
        CharacterLink {
            id: link.id.clone(),
            spec_version: 2,
        },
        CharacterLink {
            id: link.id.clone(),
            spec_version: 0,
        },
    ] {
        request.character = Some(bad.clone());
        let keyed = harness
            .submit_keyed("character-key".into(), request.clone())
            .await;
        let legacy = harness.submit(request.clone()).await;
        for result in [keyed.map(|_| ()), legacy.map(|_| ())] {
            match result {
                Err(HarnessError::CharacterNotFound { character_id }) => {
                    assert_eq!(character_id, bad.id)
                }
                Err(HarnessError::CharacterSpecVersionNotFound {
                    character_id,
                    version,
                }) => assert_eq!((character_id, version), (bad.id.clone(), bad.spec_version)),
                other => panic!("expected a character rejection, got {other:?}"),
            }
        }
    }
    assert!(harness.repository.list(10).unwrap().is_empty());
    assert!(state.lock().unwrap().submission.is_none());
    assert!(
        !harness.config().runs.exists()
            || fs::read_dir(&harness.config().runs)
                .unwrap()
                .next()
                .is_none()
    );
}

#[tokio::test]
async fn a_key_cannot_be_reused_for_another_character_and_reruns_keep_the_link() {
    let (_workspace, harness, state, mut request) = setup(false);
    let link = character_link(&harness).await;
    harness
        .characters()
        .create_spec_version(
            &link.id,
            crate::characters::NewSpecVersion {
                based_on: Some(1),
                spec: character_spec(),
                note: None,
            },
            None,
        )
        .await
        .unwrap();
    request.character = Some(link.clone());
    let first = harness
        .submit_keyed("character-key".into(), request.clone())
        .await
        .unwrap();
    assert!(!first.replayed);
    assert_eq!(first.run.character.as_ref(), Some(&link));

    let replay = harness
        .submit_keyed("character-key".into(), request.clone())
        .await
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.run.id, first.run.id);
    let other_version = RunRequest {
        character: Some(CharacterLink {
            spec_version: 2,
            ..link.clone()
        }),
        ..request.clone()
    };
    assert!(matches!(
        harness
            .submit_keyed("character-key".into(), other_version)
            .await,
        Err(HarnessError::IdempotencyConflict)
    ));
    let without = RunRequest {
        character: None,
        ..request
    };
    assert!(matches!(
        harness.submit_keyed("character-key".into(), without).await,
        Err(HarnessError::IdempotencyConflict)
    ));

    state.lock().unwrap().submission = None;
    let rerun = harness
        .rerun("character-rerun".into(), first.run.id.clone())
        .await
        .unwrap();
    assert_ne!(rerun.run.id, first.run.id);
    assert_eq!(rerun.run.rerun_of.as_deref(), Some(first.run.id.as_str()));
    assert_eq!(rerun.run.character.as_ref(), Some(&link));
}

#[test]
fn discovery_reports_reserved_dot_segment_ids() {
    let (_workspace, harness, _, _) = setup(false);
    let path = harness.config().workflows.join("contract.genaimage.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for id in [".", ".."] {
        manifest["id"] = json!(id);
        fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        let discovery = harness.discover_workflows().unwrap();
        assert!(discovery.workflows.is_empty());
        assert!(discovery.indexable_manifest_paths.is_empty());
        assert_eq!(discovery.diagnostics.len(), 1);
        let message = discovery.diagnostics[0].error.to_string();
        assert!(message.contains("reserved URL path segment"));
        assert!(message.contains("choose a different ID"));
    }
}

#[tokio::test(start_paused = true)]
async fn runs_to_completion_with_progress_and_checksummed_output() {
    let (_workspace, harness, state, request) = setup(false);
    assert_eq!(harness.health().await.unwrap().system["ready"], true);
    let run = harness.submit(request).await.unwrap();
    assert_eq!(run.status, RunStatus::Queued);
    {
        let mut state = state.lock().unwrap();
        let (submitted, client_id, prompt_id) = state.submission.as_ref().unwrap();
        assert_eq!(submitted["3"]["inputs"], json!({"seed": 123, "steps": 10}));
        assert_eq!(submitted["9"]["inputs"]["filename_prefix"], "genaimage");
        assert_eq!(client_id, &run.client_id);
        assert_eq!(prompt_id, &run.prompt_id);
        state.queue_position = Some(QueuePosition::Running);
    }
    let mut receiver = harness.events().subscribe();
    let waiter = {
        let harness = harness.clone();
        let id = run.id.clone();
        tokio::spawn(async move { harness.wait_for_run(&id).await.unwrap() })
    };
    timeout(Duration::from_secs(3), async {
        let mut progress_seen = false;
        let mut running_seen = false;
        while !progress_seen || !running_seen {
            let update = receiver.recv().await.unwrap();
            if let Event::RunProgress {
                run: updated_run,
                backend_event,
            } = update.event
            {
                if let Some(event) = backend_event {
                    assert_eq!(event.prompt_id.as_deref(), Some(run.prompt_id.as_str()));
                    assert_eq!(event.value, Some(4));
                    assert!(!progress_seen, "only one event belongs to this run");
                    progress_seen = true;
                }
                running_seen |= updated_run.status == RunStatus::Running;
            }
        }
    })
    .await
    .unwrap();
    {
        let mut state = state.lock().unwrap();
        state.queue_position = None;
        state.history_outcome = HistoryOutcome::Completed;
    }
    let completed = timeout(Duration::from_secs(3), waiter)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(completed.status, RunStatus::Completed);
    let mut replay = harness.events().subscribe_since(0).unwrap();
    assert!(matches!(
        replay.recv().await.unwrap().event,
        Event::BackendHealthChanged { .. }
    ));
    assert!(matches!(
        replay.recv().await.unwrap().event,
        Event::RunQueued { .. }
    ));
    let mut started = false;
    let mut output_seen = false;
    loop {
        match replay.recv().await.unwrap().event {
            Event::RunStarted { run: started_run } => {
                assert_eq!(started_run.id, run.id);
                started = true;
            }
            Event::RunOutput { run_id, output } => {
                assert_eq!(run_id, run.id);
                assert_eq!(output.run_id, run.id);
                output_seen = true;
            }
            Event::RunCompleted { run: finished } => {
                assert_eq!(finished.status, RunStatus::Completed);
                break;
            }
            _ => {}
        }
    }
    assert!(started && output_seen);
    let result = harness.reconcile(&run.id).await.unwrap();
    let [output] = result.outputs.as_slice() else {
        panic!("expected one output")
    };
    assert_eq!(fs::read(&output.local_path).unwrap(), IMAGE);
    assert_eq!(
        output.sha256,
        artifacts::checksum_file(Path::new(&output.local_path))
            .unwrap()
            .sha256
    );
    let manifest: artifacts::RunManifest =
        serde_json::from_slice(&fs::read(completed.manifest_path.unwrap()).unwrap()).unwrap();
    assert_eq!(manifest.parameters["seed"], 123);
    assert_eq!(manifest.comfyui_base_url, "fake://local");
    assert_eq!(manifest.outputs[0].sha256, output.sha256);
    assert_eq!(state.lock().unwrap().downloads, 1);
    let events = harness.run_events(&run.id, 20).unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|event| event.event_type == "progress")
            .count(),
        1
    );
}

#[tokio::test]
async fn failed_history_never_materialises_outputs() {
    let (_workspace, harness, state, request) = setup(false);
    let run = harness.submit(request).await.unwrap();
    {
        let mut state = state.lock().unwrap();
        state.queue_position = None;
        state.history_outcome = HistoryOutcome::Failed;
    }
    let result = harness.reconcile(&run.id).await.unwrap();
    assert_eq!(result.run.status, RunStatus::Failed);
    assert!(result.run.manifest_path.is_none());
    assert!(result.outputs.is_empty());
    assert_eq!(state.lock().unwrap().downloads, 0);
    let mut replay = harness.events().subscribe_since(0).unwrap();
    assert!(matches!(
        replay.recv().await.unwrap().event,
        Event::RunQueued { .. }
    ));
    assert!(
        matches!(replay.recv().await.unwrap().event, Event::RunFailed { run } if run.status == RunStatus::Failed)
    );
}

#[tokio::test]
async fn cancellation_waits_for_backend_evidence_for_pending_and_running_prompts() {
    for position in [QueuePosition::Pending, QueuePosition::Running] {
        let (_workspace, harness, state, request) = setup(false);
        let run = harness.submit(request).await.unwrap();
        state.lock().unwrap().queue_position = Some(position);
        assert_eq!(
            harness.cancel(&run.id).await.unwrap().status,
            RunStatus::Cancelling
        );
        assert_eq!(
            harness.reconcile(&run.id).await.unwrap().run.status,
            RunStatus::Cancelling
        );
        {
            let mut state = state.lock().unwrap();
            assert_eq!(
                state.delete_requested,
                matches!(position, QueuePosition::Pending)
            );
            assert_eq!(
                state.interrupt_requested,
                matches!(position, QueuePosition::Running)
            );
            state.queue_position = None;
            state.history_outcome = HistoryOutcome::Cancelled;
        }
        let result = harness.reconcile(&run.id).await.unwrap();
        assert_eq!(result.run.status, RunStatus::Cancelled);
        assert!(result.outputs.is_empty());
        let mut replay = harness.events().subscribe_since(0).unwrap();
        assert!(matches!(
            replay.recv().await.unwrap().event,
            Event::RunQueued { .. }
        ));
        assert!(
            matches!(replay.recv().await.unwrap().event, Event::RunCancelled { run } if run.status == RunStatus::Cancelled)
        );
    }
}

#[tokio::test]
async fn ordinary_execution_failure_after_cancel_is_failed_not_cancelled() {
    let (_workspace, harness, state, request) = setup(false);
    let run = harness.submit(request).await.unwrap();
    state.lock().unwrap().queue_position = Some(QueuePosition::Running);
    assert_eq!(
        harness.cancel(&run.id).await.unwrap().status,
        RunStatus::Cancelling
    );
    {
        let mut state = state.lock().unwrap();
        state.queue_position = None;
        state.history_outcome = HistoryOutcome::Failed;
    }
    let result = harness.reconcile(&run.id).await.unwrap();
    assert_eq!(result.run.status, RunStatus::Failed);
    assert!(result.outputs.is_empty());
}

#[tokio::test]
async fn queue_and_history_gap_after_cancel_leaves_run_open_for_later_success() {
    let (_workspace, harness, state, request) = setup(false);
    let run = harness.submit(request).await.unwrap();
    state.lock().unwrap().queue_position = Some(QueuePosition::Running);
    assert_eq!(
        harness.cancel(&run.id).await.unwrap().status,
        RunStatus::Cancelling
    );
    state.lock().unwrap().queue_position = None;
    let result = harness.reconcile(&run.id).await.unwrap();
    assert_eq!(result.run.status, RunStatus::Cancelling);
    assert!(result.outputs.is_empty());

    state.lock().unwrap().history_outcome = HistoryOutcome::Completed;
    let result = harness.reconcile(&run.id).await.unwrap();
    assert_eq!(result.run.status, RunStatus::Completed);
    assert_eq!(fs::read(&result.outputs[0].local_path).unwrap(), IMAGE);
}

#[tokio::test]
async fn settled_not_found_still_allows_late_adoption_from_queue_or_history() {
    for seen_in_queue in [false, true] {
        let (_workspace, harness, state, request) = setup(true);
        let run = harness.submit(request).await.unwrap();
        assert_eq!(run.status, RunStatus::UnknownSubmission);
        let mut replay = harness.events().subscribe_since(0).unwrap();
        assert!(
            matches!(replay.recv().await.unwrap().event, Event::RunUnknownSubmission { run } if run.status == RunStatus::UnknownSubmission)
        );
        state.lock().unwrap().history_outcome = HistoryOutcome::NotFound;
        let settling = harness.reconcile(&run.id).await.unwrap();
        assert_eq!(settling.outcome, ReconcileOutcome::StillAmbiguous);
        assert!(settling.settles_at.unwrap() > Utc::now());
        let db = rusqlite::Connection::open(&harness.config().state_database).unwrap();
        db.execute("UPDATE run_events SET created_at = '2000-01-01T00:00:00Z' WHERE run_id = ?1 AND event_type = 'submission_attempted'", [&run.id]).unwrap();
        for (history, expected) in [
            (HistoryOutcome::Unresolved, ReconcileOutcome::StillAmbiguous),
            (HistoryOutcome::NotFound, ReconcileOutcome::NotFound),
        ] {
            state.lock().unwrap().history_outcome = history;
            let result = harness.reconcile(&run.id).await.unwrap();
            assert_eq!(result.run.status, RunStatus::UnknownSubmission);
            assert_eq!(result.run.updated_at, run.updated_at);
            assert_eq!(result.outcome, expected);
            let events = harness.run_events(&run.id, 10).unwrap();
            assert_eq!(events.last().unwrap().event_type, "run_reconciled");
            assert_eq!(events.last().unwrap().payload, json!({"outcome": expected}));
        }
        // Admission can still happen after the window and a not-found result.
        if seen_in_queue {
            state.lock().unwrap().queue_position = Some(QueuePosition::Pending);
            let result = harness.reconcile(&run.id).await.unwrap();
            assert_eq!(result.run.status, RunStatus::Queued);
            assert_eq!(result.outcome, ReconcileOutcome::Active);
            assert_eq!(result.run.prompt_id, run.prompt_id);
            {
                let mut state = state.lock().unwrap();
                state.queue_position = None;
                state.history_outcome = HistoryOutcome::Unresolved;
            }
            let result = harness.reconcile(&run.id).await.unwrap();
            assert_eq!(result.run.status, RunStatus::Queued);
            assert_eq!(result.outcome, ReconcileOutcome::StillAmbiguous);
        }
        {
            let mut state = state.lock().unwrap();
            state.queue_position = None;
            state.history_outcome = HistoryOutcome::Completed;
        }
        let result = harness.reconcile(&run.id).await.unwrap();
        assert_eq!(result.run.status, RunStatus::Completed);
        assert_eq!(result.outcome, ReconcileOutcome::Terminal);
        assert_eq!(result.run.prompt_id, run.prompt_id);
        assert_eq!(result.outputs.len(), 1);
    }
}

#[test]
fn registry_does_not_replace_an_extension_or_fall_back_on_factory_failure() {
    let workspace = tempfile::tempdir().unwrap();
    let config = test_config(workspace.path());
    let error = ExtensionRegistry::from_config::<FakeImageBackend>(&config, |profile| {
        assert_eq!(profile.base_url, config.comfyui.base_url);
        Err(HarnessError::Configuration(
            "factory refused the profile".to_owned(),
        ))
    });
    assert!(
        matches!(error, Err(HarnessError::Configuration(message)) if message == "factory refused the profile")
    );

    let mut registry =
        ExtensionRegistry::from_config(&config, |_| Ok(FakeImageBackend::default())).unwrap();
    let original = registry
        .image_backend(crate::extensions::COMFYUI_BACKEND)
        .unwrap();
    assert!(registry
        .register_image_backend(
            crate::extensions::COMFYUI_BACKEND,
            Arc::new(FakeImageBackend::default())
        )
        .is_err());
    assert!(Arc::ptr_eq(
        &original,
        &registry
            .image_backend(crate::extensions::COMFYUI_BACKEND)
            .unwrap()
    ));
}

#[tokio::test]
async fn shared_database_refuses_cross_workspace_reconciliation() {
    let (_workspace, harness, _state, request) = setup(false);
    let run = harness.submit(request).await.unwrap();
    harness
        .repository
        .update_status(&run.id, RunStatus::Cancelling, None, None)
        .unwrap();
    let second = tempfile::tempdir().unwrap();
    let mut config = harness.config().clone();
    config.workspace = second.path().canonicalize().unwrap();
    config.claim_legacy_state = true;
    let async_error =
        match Harness::new_async(config.clone(), Arc::new(FakeImageBackend::default())).await {
            Ok(_) => panic!("a foreign workspace must not open the database asynchronously"),
            Err(error) => error.to_string(),
        };
    assert!(
        async_error.contains("separate state database"),
        "{async_error}"
    );
    let error = match Harness::new(config, Arc::new(FakeImageBackend::default())) {
        Ok(_) => panic!("a foreign workspace must not open the database"),
        Err(error) => error.to_string(),
    };
    assert!(
        error.contains("workspace") && error.contains("separate state database"),
        "{error}"
    );
    let wrong_endpoint = FakeImageBackend {
        endpoint: "fake://other".into(),
        ..Default::default()
    };
    let error = match Harness::new(harness.config().clone(), Arc::new(wrong_endpoint)) {
        Ok(_) => panic!("a foreign endpoint must not open the database"),
        Err(error) => error.to_string(),
    };
    assert!(
        error.contains("fake://local") && error.contains("fake://other"),
        "{error}"
    );
    assert_eq!(
        harness.get_run(&run.id).unwrap().status,
        RunStatus::Cancelling
    );
}

#[tokio::test]
async fn verified_legacy_state_reconciles_using_original_paths() {
    let (_workspace, harness, state, request) = setup(false);
    let run = harness.submit(request).await.unwrap();
    let mut config = harness.config().clone();
    let original_dir = run.output_dir.clone();
    drop(harness);
    let db = rusqlite::Connection::open(&config.state_database).unwrap();
    db.execute_batch("ALTER TABLE assistant_conversations DROP COLUMN title_renamed; ALTER TABLE runs DROP COLUMN lost_reason; ALTER TABLE runs DROP COLUMN derived_from; ALTER TABLE assistant_tool_confirmations DROP COLUMN tier; ALTER TABLE assistant_messages DROP COLUMN attachments_json; DROP TRIGGER runs_character_link_insert; DROP TRIGGER runs_character_link_no_replace; DROP TRIGGER runs_character_link_update; DROP INDEX runs_linked_character_idx; ALTER TABLE runs DROP COLUMN linked_character_spec_version; ALTER TABLE runs DROP COLUMN linked_character_id; DROP TABLE character_idempotency_keys; DROP TABLE character_output_decisions; DROP TABLE character_references; DROP TABLE character_spec_versions; DROP TABLE characters; DROP INDEX runs_batch_item_idx; ALTER TABLE runs DROP COLUMN batch_index; ALTER TABLE runs DROP COLUMN batch_id; DROP TABLE batch_items; DROP TABLE batches; ALTER TABLE runs DROP COLUMN rerun_of; ALTER TABLE runs DROP COLUMN workflow_manifest_sha256; ALTER TABLE runs DROP COLUMN preflight_sha256; ALTER TABLE runs DROP COLUMN resolved_workflow_sha256; ALTER TABLE runs DROP COLUMN uses_submission_lock; ALTER TABLE runs DROP COLUMN submission_acknowledged; ALTER TABLE runs DROP COLUMN node_warnings_json; DROP TABLE run_submission_keys; DROP INDEX runs_created_id_idx; DROP TABLE genaimage_database_identity; DROP TABLE run_media; DROP INDEX outputs_created_id_idx; PRAGMA user_version=2;")
        .unwrap();
    drop(db);
    let make_backend = || {
        Arc::new(FakeImageBackend {
            state: Arc::clone(&state),
            ..Default::default()
        })
    };
    assert!(Harness::new(config.clone(), make_backend()).is_err());
    config.claim_legacy_state = true;
    let restored = Harness::new(config, make_backend()).unwrap();
    {
        let mut state = state.lock().unwrap();
        state.queue_position = None;
        state.history_outcome = HistoryOutcome::Completed;
    }
    let result = restored.reconcile(&run.id).await.unwrap();
    assert_eq!(result.run.status, RunStatus::Completed);
    assert_eq!(result.run.output_dir, original_dir);
    assert!(Path::new(&result.outputs[0].local_path).starts_with(original_dir));
    assert!(Path::new(result.run.manifest_path.as_ref().unwrap()).is_file());
}

#[tokio::test]
async fn workspaces_can_use_the_same_explicit_run_version() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    let mut harnesses = Vec::new();
    for name in ["first", "second"] {
        let workspace = root.path().join(name);
        fs::create_dir_all(&workspace).unwrap();
        let config = HarnessConfig::load_with(&workspace, None, root.path(), |key| match key {
            "HOME" | "XDG_CONFIG_HOME" => Some(root.path().display().to_string()),
            "XDG_DATA_HOME" => Some(data.display().to_string()),
            _ => None,
        })
        .unwrap();
        fs::create_dir_all(&config.workflows).unwrap();
        fs::write(
            config.workflows.join("workflow.api.json"),
            include_str!("../../tests/fixtures/contract-workflow.api.json"),
        )
        .unwrap();
        fs::write(
            config.workflows.join("contract.genaimage.json"),
            include_str!("../../tests/fixtures/contract-workflow.genaimage.json"),
        )
        .unwrap();
        harnesses.push(Harness::new(config, Arc::new(FakeImageBackend::default())).unwrap());
    }
    let request = RunRequest {
        workflow_revision: None,
        checkpoint_profile: None,
        checkpoint_profile_revision: None,
        character: None,
        workflow: "contract-workflow".into(),
        preset: Some("fast".into()),
        parameters: BTreeMap::new(),
        version: Some("v1".into()),
    };
    let first = harnesses[0].submit(request.clone()).await.unwrap();
    let second = harnesses[1].submit(request).await.unwrap();
    assert_ne!(first.output_dir, second.output_dir);
    assert!(Path::new(&first.output_dir).is_dir() && Path::new(&second.output_dir).is_dir());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_reconciles_publish_each_transition_once() {
    for independent in [false, true] {
        let (_workspace, harness, state, request) = setup(false);
        let other = if independent {
            Harness::with_event_bus(
                harness.config().clone(),
                harness.backend.clone(),
                harness.events().clone(),
            )
            .unwrap()
        } else {
            harness.clone()
        };
        let run = harness.submit(request).await.unwrap();
        let mut events = harness.events().subscribe();
        let (gate, mut entered) = new_gate();
        {
            let mut state = state.lock().unwrap();
            state.queue_position = Some(QueuePosition::Running);
            state.queue_gate = Some(gate.clone());
        }
        let first = {
            let harness = harness.clone();
            let id = run.id.clone();
            tokio::spawn(async move { harness.reconcile(&id).await.unwrap() })
        };
        timeout(Duration::from_secs(2), entered.recv())
            .await
            .unwrap()
            .unwrap();
        let second = {
            let harness = other.clone();
            let id = run.id.clone();
            tokio::spawn(async move { harness.reconcile(&id).await.unwrap() })
        };
        assert!(
            timeout(Duration::from_millis(100), entered.recv())
                .await
                .is_err(),
            "second reconcile entered the backend concurrently"
        );
        gate.release.add_permits(2);
        first.await.unwrap();
        second.await.unwrap();
        assert!(matches!(
            events.recv().await.unwrap().event,
            Event::RunStarted { .. }
        ));
        assert!(timeout(Duration::from_millis(50), events.recv())
            .await
            .is_err());

        {
            let mut state = state.lock().unwrap();
            state.queue_gate = None;
            state.queue_position = None;
            state.history_outcome = HistoryOutcome::Completed;
        }
        let (gate, mut entered) = new_gate();
        state.lock().unwrap().history_gate = Some(gate.clone());
        let first = {
            let harness = harness.clone();
            let id = run.id.clone();
            tokio::spawn(async move { harness.reconcile(&id).await.unwrap() })
        };
        timeout(Duration::from_secs(2), entered.recv())
            .await
            .unwrap()
            .unwrap();
        let second = {
            let harness = other.clone();
            let id = run.id.clone();
            tokio::spawn(async move { harness.reconcile(&id).await.unwrap() })
        };
        assert!(
            timeout(Duration::from_millis(100), entered.recv())
                .await
                .is_err(),
            "second reconcile entered history concurrently"
        );
        gate.release.add_permits(2);
        assert_eq!(first.await.unwrap().run.status, RunStatus::Completed);
        assert_eq!(second.await.unwrap().run.status, RunStatus::Completed);
        assert!(matches!(
            events.recv().await.unwrap().event,
            Event::RunOutput { .. }
        ));
        assert!(matches!(
            events.recv().await.unwrap().event,
            Event::RunCompleted { .. }
        ));
        assert!(timeout(Duration::from_millis(50), events.recv())
            .await
            .is_err());
        assert_eq!(state.lock().unwrap().downloads, 1);
    }
}

#[tokio::test]
async fn failed_terminal_record_forces_live_and_replay_resync() {
    for (outcome, status, event_type) in [
        (
            HistoryOutcome::Completed,
            RunStatus::Completed,
            "run_completed",
        ),
        (HistoryOutcome::Failed, RunStatus::Failed, "run_failed"),
        (
            HistoryOutcome::Cancelled,
            RunStatus::Cancelled,
            "run_cancelled",
        ),
    ] {
        let (_workspace, harness, state, request) = setup(false);
        let run = harness.submit(request).await.unwrap();
        let mut events = harness.events().subscribe();
        let db = rusqlite::Connection::open(&harness.config().state_database).unwrap();
        db.execute_batch(&format!("CREATE TRIGGER reject_terminal BEFORE INSERT ON run_events WHEN NEW.event_type = '{event_type}' BEGIN SELECT RAISE(FAIL, 'test failure'); END;")).unwrap();
        {
            let mut state = state.lock().unwrap();
            state.queue_position = None;
            state.history_outcome = outcome;
        }
        assert!(harness.reconcile(&run.id).await.is_err());
        assert_eq!(harness.get_run(&run.id).unwrap().status, status);
        let invalidated = loop {
            match timeout(Duration::from_secs(2), events.recv())
                .await
                .unwrap()
            {
                Ok(_) => {}
                Err(crate::ReceiveError::ResyncRequired(crate::ResyncReason::Invalidated {
                    id,
                })) => break id,
                other => panic!("expected invalidation, got {other:?}"),
            }
        };
        assert_eq!(
            harness.events().subscribe_since(1).err(),
            Some(crate::ResyncReason::Invalidated { id: invalidated })
        );
        assert_eq!(events.recv().await.err(), Some(crate::ReceiveError::Closed));
        assert_eq!(harness.reconcile(&run.id).await.unwrap().run.status, status);
    }
}

#[tokio::test]
async fn acknowledged_submission_record_failure_invalidates_the_stream() {
    let (_workspace, harness, state, request) = setup(false);
    state.lock().unwrap().submission_warnings = true;
    let mut events = harness.events().subscribe();
    let db = rusqlite::Connection::open(&harness.config().state_database).unwrap();
    db.execute_batch("CREATE TRIGGER reject_acknowledgement BEFORE INSERT ON run_events WHEN NEW.event_type = 'prompt_queued' BEGIN SELECT RAISE(FAIL, 'test failure'); END;").unwrap();
    assert!(harness.submit(request).await.is_err());
    let runs = harness.list_runs(1).unwrap();
    assert_eq!(runs[0].status, RunStatus::Queued);
    assert!(matches!(
        events.recv().await,
        Err(crate::ReceiveError::ResyncRequired(
            crate::ResyncReason::Invalidated { .. }
        ))
    ));
}

#[tokio::test]
async fn cancelled_reconcile_caller_does_not_cancel_terminal_publication() {
    let (_workspace, harness, state, request) = setup(false);
    let run = harness.submit(request).await.unwrap();
    let mut events = harness.events().subscribe();
    let (gate, mut entered) = new_gate();
    {
        let mut state = state.lock().unwrap();
        state.queue_position = None;
        state.history_outcome = HistoryOutcome::Failed;
        state.history_gate = Some(gate.clone());
    }
    let caller = {
        let harness = harness.clone();
        let id = run.id.clone();
        tokio::spawn(async move { harness.reconcile(&id).await })
    };
    timeout(Duration::from_secs(2), entered.recv())
        .await
        .unwrap()
        .unwrap();
    caller.abort();
    assert!(caller.await.unwrap_err().is_cancelled());
    gate.release.add_permits(1);
    assert!(
        matches!(timeout(Duration::from_secs(2), events.recv()).await.unwrap().unwrap().event, Event::RunFailed { run } if run.status == RunStatus::Failed)
    );
    assert_eq!(harness.get_run(&run.id).unwrap().status, RunStatus::Failed);
}

#[tokio::test]
async fn wait_reports_terminal_progress_for_externally_finalised_run() {
    let (_workspace, harness, _state, request) = setup(false);
    let run = harness.submit(request).await.unwrap();
    let mut events = harness.events().subscribe();
    // Simulate another process committing the terminal state on its own bus.
    harness
        .repository()
        .update_status(&run.id, RunStatus::Completed, None, None)
        .unwrap();
    let completed = harness.wait_for_run(&run.id).await.unwrap();
    assert_eq!(completed.status, RunStatus::Completed);
    loop {
        match timeout(Duration::from_secs(2), events.recv())
            .await
            .unwrap()
            .unwrap()
            .event
        {
            Event::RunProgress {
                run,
                backend_event: None,
            } => {
                assert_eq!(run.status, RunStatus::Completed);
                break;
            }
            Event::RunCompleted { .. } => panic!("the other process did not publish on this bus"),
            _ => {}
        }
    }
}

#[tokio::test]
async fn cli_progress_subscription_keeps_every_update_even_when_broadcast_lags() {
    let (_workspace, harness, _state, request) = setup(false);
    let run = harness.submit(request).await.unwrap();
    let bus = EventBus::new(2);
    let mut progress = bus.subscribe_run_progress(&run.id);
    let mut live = bus.subscribe();
    let mut unrelated = run.clone();
    unrelated.id = "another-run".to_owned();
    bus.publish(Event::RunProgress {
        run: unrelated,
        backend_event: None,
    });
    for _ in 0..100 {
        bus.publish(Event::RunProgress {
            run: run.clone(),
            backend_event: None,
        });
    }
    assert!(matches!(
        live.recv().await,
        Err(crate::ReceiveError::ResyncRequired(
            crate::ResyncReason::Lagged { .. }
        ))
    ));
    for expected in 2..=101 {
        let event = progress.recv().await.unwrap();
        assert_eq!(event.id, expected);
        assert!(matches!(event.event, Event::RunProgress { run: seen, .. } if seen.id == run.id));
    }
    bus.invalidate();
    bus.publish(Event::RunProgress {
        run: run.clone(),
        backend_event: None,
    });
    assert!(matches!(
        progress.recv().await,
        Err(crate::ReceiveError::ResyncRequired(
            crate::ResyncReason::Invalidated { .. }
        ))
    ));
    assert!(
        matches!(progress.recv().await.unwrap().event, Event::RunProgress { run: seen, .. } if seen.id == run.id)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delayed_submission_response_cannot_undo_cancellation() {
    let (_workspace, harness, state, request) = setup(false);
    let mut events = harness.events().subscribe();
    let (gate, mut entered) = new_gate();
    state.lock().unwrap().submit_gate = Some(gate.clone());
    let submit = {
        let harness = harness.clone();
        tokio::spawn(async move { harness.submit(request).await })
    };
    timeout(Duration::from_secs(2), entered.recv())
        .await
        .unwrap()
        .unwrap();
    let run = harness.list_runs(1).unwrap().remove(0);
    state.lock().unwrap().queue_position = Some(QueuePosition::Running);
    assert_eq!(
        timeout(Duration::from_secs(2), harness.cancel(&run.id))
            .await
            .unwrap()
            .unwrap()
            .status,
        RunStatus::Cancelling
    );
    gate.release.add_permits(1);
    assert_eq!(submit.await.unwrap().unwrap().status, RunStatus::Cancelling);
    let event = timeout(Duration::from_secs(2), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(event.event, Event::RunProgress { run, .. } if run.status == RunStatus::Cancelling)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancellation_interrupts_while_reconcile_history_is_stalled() {
    for outcome in [HistoryOutcome::Unresolved, HistoryOutcome::Completed] {
        let (_workspace, harness, state, request) = setup(false);
        let run = harness.submit(request).await.unwrap();
        let (gate, mut entered) = new_gate();
        {
            let mut state = state.lock().unwrap();
            state.queue_position = Some(QueuePosition::Running);
            state.history_outcome = outcome;
            state.history_gate = Some(gate.clone());
        }
        let reconcile = {
            let harness = harness.clone();
            let id = run.id.clone();
            tokio::spawn(async move { harness.reconcile(&id).await })
        };
        timeout(Duration::from_secs(2), entered.recv())
            .await
            .unwrap()
            .unwrap();
        let cancelled = timeout(Duration::from_secs(2), harness.cancel(&run.id))
            .await
            .expect("cancel must not wait for history")
            .unwrap();
        assert_eq!(cancelled.status, RunStatus::Cancelling);
        assert!(state.lock().unwrap().interrupt_requested);
        gate.release.add_permits(1);
        let reconciled = timeout(Duration::from_secs(2), reconcile)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(
            reconciled.run.status,
            if outcome == HistoryOutcome::Completed {
                RunStatus::Completed
            } else {
                RunStatus::Cancelling
            }
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancellation_interrupts_while_output_download_is_stalled() {
    let (_workspace, harness, state, request) = setup(false);
    let run = harness.submit(request).await.unwrap();
    let (gate, mut entered) = new_gate();
    {
        let mut state = state.lock().unwrap();
        state.queue_position = Some(QueuePosition::Running);
        state.history_outcome = HistoryOutcome::Completed;
        state.download_gate = Some(gate.clone());
    }
    let reconcile = {
        let harness = harness.clone();
        let id = run.id.clone();
        tokio::spawn(async move { harness.reconcile(&id).await })
    };
    timeout(Duration::from_secs(2), entered.recv())
        .await
        .unwrap()
        .unwrap();
    let cancelled = timeout(Duration::from_secs(2), harness.cancel(&run.id))
        .await
        .expect("cancel must not wait for downloads")
        .unwrap();
    assert_eq!(cancelled.status, RunStatus::Cancelling);
    assert!(state.lock().unwrap().interrupt_requested);
    gate.release.add_permits(1);
    assert_eq!(
        reconcile.await.unwrap().unwrap().run.status,
        RunStatus::Completed
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_queue_observation_cannot_undo_cancellation_or_publish_started() {
    let (_workspace, harness, state, request) = setup(false);
    let run = harness.submit(request).await.unwrap();
    let mut events = harness.events().subscribe();
    let (gate, mut entered) = new_gate();
    {
        let mut state = state.lock().unwrap();
        state.queue_position = Some(QueuePosition::Running);
        state.queue_once_gate = Some(gate.clone());
    }
    let reconcile = {
        let harness = harness.clone();
        let id = run.id.clone();
        tokio::spawn(async move { harness.reconcile(&id).await })
    };
    timeout(Duration::from_secs(2), entered.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(2), harness.cancel(&run.id))
            .await
            .unwrap()
            .unwrap()
            .status,
        RunStatus::Cancelling
    );
    gate.release.add_permits(1);
    assert_eq!(
        reconcile.await.unwrap().unwrap().run.status,
        RunStatus::Cancelling
    );
    assert!(
        timeout(Duration::from_millis(100), events.recv())
            .await
            .is_err(),
        "stale start must not be published"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_interrupt_does_not_roll_back_a_concurrent_terminal_state() {
    let (_workspace, harness, state, request) = setup(false);
    let run = harness.submit(request).await.unwrap();
    let (gate, mut entered) = new_gate();
    {
        let mut state = state.lock().unwrap();
        state.queue_position = Some(QueuePosition::Running);
        state.history_outcome = HistoryOutcome::Completed;
        state.interrupt_gate = Some(gate.clone());
        state.fail_interrupt = true;
    }
    let cancel = {
        let harness = harness.clone();
        let id = run.id.clone();
        tokio::spawn(async move { harness.cancel(&id).await })
    };
    timeout(Duration::from_secs(2), entered.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        harness.reconcile(&run.id).await.unwrap().run.status,
        RunStatus::Completed
    );
    gate.release.add_permits(1);
    assert!(cancel.await.unwrap().is_err());
    assert_eq!(
        harness.get_run(&run.id).unwrap().status,
        RunStatus::Completed
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn persisted_compare_and_set_deduplicates_across_separate_buses() {
    let (_workspace, harness, state, request) = setup(false);
    let other = Harness::with_event_bus(
        harness.config().clone(),
        harness.backend.clone(),
        EventBus::default(),
    )
    .unwrap();
    let run = harness.submit(request).await.unwrap();
    let mut first_events = harness.events().subscribe();
    let mut second_events = other.events().subscribe();
    let (gate, mut entered) = new_gate();
    {
        let mut state = state.lock().unwrap();
        state.queue_position = Some(QueuePosition::Running);
        state.queue_gate = Some(gate.clone());
    }
    let first = {
        let harness = harness.clone();
        let id = run.id.clone();
        tokio::spawn(async move { harness.reconcile(&id).await })
    };
    let second = {
        let other = other.clone();
        let id = run.id.clone();
        tokio::spawn(async move { other.reconcile(&id).await })
    };
    timeout(Duration::from_secs(2), entered.recv())
        .await
        .unwrap()
        .unwrap();
    timeout(Duration::from_secs(2), entered.recv())
        .await
        .unwrap()
        .unwrap();
    gate.release.add_permits(2);
    assert_eq!(first.await.unwrap().unwrap().run.status, RunStatus::Running);
    assert_eq!(
        second.await.unwrap().unwrap().run.status,
        RunStatus::Running
    );
    let mut starts = 0;
    for receiver in [&mut first_events, &mut second_events] {
        if let Ok(result) = timeout(Duration::from_millis(100), receiver.recv()).await {
            assert!(matches!(result.unwrap().event, Event::RunStarted { .. }));
            starts += 1;
            assert!(timeout(Duration::from_millis(50), receiver.recv())
                .await
                .is_err());
        }
    }
    assert_eq!(starts, 1);
}

#[tokio::test]
async fn abandoned_reservation_is_recovered_without_resending() {
    for replay_first in [true, false] {
        let (_workspace, harness, state, request) = setup(false);
        let (gate, mut entered) = new_gate();
        state.lock().unwrap().submit_gate = Some(gate);
        let live = {
            let harness = harness.clone();
            let request = request.clone();
            tokio::spawn(async move {
                harness
                    .submit_keyed_until("durable-key".into(), request, &CancellationToken::new())
                    .await
            })
        };
        timeout(Duration::from_secs(2), entered.recv())
            .await
            .unwrap()
            .unwrap();
        let run = harness.list_runs(1).unwrap().remove(0);
        let config = harness.config().clone();
        let reopen = || {
            Harness::new(
                config.clone(),
                Arc::new(FakeImageBackend {
                    state: Arc::clone(&state),
                    ..Default::default()
                }),
            )
            .unwrap()
        };
        // Opening a second harness must not confuse a live owner with a crash.
        let observer = reopen();
        let replay = observer
            .submit_keyed("durable-key".into(), request.clone())
            .await
            .unwrap();
        assert_eq!(replay.run.status, RunStatus::Submitting);
        let result = observer.reconcile(&run.id).await.unwrap();
        assert_eq!(result.outcome, ReconcileOutcome::InProgressElsewhere);
        assert_eq!(result.run.status, RunStatus::Submitting);
        drop(observer);
        live.abort();
        assert!(matches!(live.await, Err(error) if error.is_cancelled()));
        drop(harness);
        state.lock().unwrap().queue_position = None;
        let reopened = reopen();
        if !replay_first {
            assert_eq!(
                reopened.reconcile(&run.id).await.unwrap().run.status,
                RunStatus::UnknownSubmission
            );
        }
        let replay = reopened
            .submit_keyed("durable-key".into(), request)
            .await
            .unwrap();
        assert!(replay.replayed);
        assert_eq!(replay.run.id, run.id);
        assert_eq!(replay.run.status, RunStatus::UnknownSubmission);
        assert_eq!(
            reopened.reconcile(&run.id).await.unwrap().run.status,
            RunStatus::UnknownSubmission
        );
        // The fake rejects any additional submission; the original is intact.
        assert_eq!(
            state.lock().unwrap().submission.as_ref().unwrap().2,
            run.prompt_id
        );
        assert_eq!(
            reopened
                .run_events(&run.id, 10)
                .unwrap()
                .iter()
                .filter(|event| event.event_type == "submission_unknown")
                .count(),
            1
        );
    }
}

#[tokio::test]
async fn failed_cancel_after_prompt_ack_restores_queued_and_preserves_warnings() {
    let (_workspace, harness, state, request) = setup(false);
    let (submit_gate, mut submitting) = new_gate();
    let (interrupt_gate, mut interrupting) = new_gate();
    {
        let mut state = state.lock().unwrap();
        state.submit_gate = Some(submit_gate.clone());
        state.interrupt_gate = Some(interrupt_gate.clone());
        state.submission_warnings = true;
        state.fail_interrupt = true;
    }
    let submit = {
        let harness = harness.clone();
        let request = request.clone();
        tokio::spawn(async move { harness.submit_keyed("ack-and-cancel".into(), request).await })
    };
    timeout(Duration::from_secs(2), submitting.recv())
        .await
        .unwrap()
        .unwrap();
    let run = harness.list_runs(1).unwrap().remove(0);
    state.lock().unwrap().queue_position = Some(QueuePosition::Running);
    let cancel = {
        let harness = harness.clone();
        let id = run.id.clone();
        tokio::spawn(async move { harness.cancel(&id).await })
    };
    timeout(Duration::from_secs(2), interrupting.recv())
        .await
        .unwrap()
        .unwrap();
    submit_gate.release.add_permits(1);
    let accepted = submit.await.unwrap().unwrap().run;
    assert_eq!(accepted.status, RunStatus::Cancelling);
    assert_eq!(accepted.node_warnings, Some(json!({"node": "invalid"})));
    interrupt_gate.release.add_permits(1);
    assert!(cancel.await.unwrap().is_err());
    let replay = harness
        .submit_keyed("ack-and-cancel".into(), request)
        .await
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.run.id, accepted.id);
    assert_eq!(replay.run.prompt_id, accepted.prompt_id);
    assert_eq!(replay.run.node_warnings, accepted.node_warnings);
    assert_eq!(replay.run.status, RunStatus::Queued);
    assert!(harness
        .run_events(&accepted.id, 10)
        .unwrap()
        .iter()
        .any(|event| event.event_type == "submission_acknowledged"
            && event.payload["node_errors"] == json!({"node": "invalid"})));
}

#[tokio::test]
async fn legacy_submitting_record_requires_backend_evidence() {
    let (_workspace, harness, state, request) = setup(false);
    let (gate, mut entered) = new_gate();
    state.lock().unwrap().submit_gate = Some(gate);
    let task = {
        let harness = harness.clone();
        let request = request.clone();
        tokio::spawn(async move {
            harness
                .submit_keyed_until("legacy".into(), request, &CancellationToken::new())
                .await
        })
    };
    timeout(Duration::from_secs(2), entered.recv())
        .await
        .unwrap()
        .unwrap();
    let run = harness.list_runs(1).unwrap().remove(0);
    let config = harness.config().clone();
    task.abort();
    assert!(matches!(task.await, Err(error) if error.is_cancelled()));
    drop(harness);
    let db = rusqlite::Connection::open(&config.state_database).unwrap();
    db.execute_batch("ALTER TABLE assistant_conversations DROP COLUMN title_renamed; ALTER TABLE runs DROP COLUMN lost_reason; ALTER TABLE runs DROP COLUMN derived_from; ALTER TABLE assistant_tool_confirmations DROP COLUMN tier; ALTER TABLE assistant_messages DROP COLUMN attachments_json; DROP TRIGGER runs_character_link_insert; DROP TRIGGER runs_character_link_no_replace; DROP TRIGGER runs_character_link_update; DROP INDEX runs_linked_character_idx; ALTER TABLE runs DROP COLUMN linked_character_spec_version; ALTER TABLE runs DROP COLUMN linked_character_id; DROP TABLE character_idempotency_keys; DROP TABLE character_output_decisions; DROP TABLE character_references; DROP TABLE character_spec_versions; DROP TABLE characters; DROP INDEX runs_batch_item_idx; ALTER TABLE runs DROP COLUMN batch_index; ALTER TABLE runs DROP COLUMN batch_id; DROP TABLE batch_items; DROP TABLE batches; ALTER TABLE runs DROP COLUMN rerun_of; ALTER TABLE runs DROP COLUMN workflow_manifest_sha256; ALTER TABLE runs DROP COLUMN preflight_sha256; ALTER TABLE runs DROP COLUMN resolved_workflow_sha256; ALTER TABLE runs DROP COLUMN uses_submission_lock; ALTER TABLE runs DROP COLUMN submission_acknowledged; DROP TABLE run_media; DROP INDEX outputs_created_id_idx; PRAGMA user_version=5;").unwrap();
    drop(db);
    let lock_dir = config.state_database.with_extension("sqlite3.submissions");
    fs::remove_dir_all(&lock_dir).unwrap();
    let reopened = Harness::new(
        config,
        Arc::new(FakeImageBackend {
            state: state.clone(),
            ..Default::default()
        }),
    )
    .unwrap();
    state.lock().unwrap().queue_position = None;
    let replay = reopened
        .submit_keyed("legacy".into(), request)
        .await
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.run.id, run.id);
    assert_eq!(replay.run.status, RunStatus::Submitting);
    assert_eq!(
        reopened.reconcile(&run.id).await.unwrap().run.status,
        RunStatus::Submitting
    );
    assert!(!lock_dir.exists());
    state.lock().unwrap().queue_position = Some(QueuePosition::Running);
    assert_eq!(
        reopened.reconcile(&run.id).await.unwrap().run.status,
        RunStatus::Running
    );
}

fn install_pack(harness: &Harness, pack: &str, workflow_id: &str) -> PathBuf {
    let dir = harness.config().packs[0].join(pack);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("pack.toml"),
        format!("id = '{pack}'\nversion = '1'\nworkflows = ['wf.genaimage.json']\n"),
    )
    .unwrap();
    fs::write(
        dir.join("workflow.api.json"),
        include_str!("../../tests/fixtures/contract-workflow.api.json"),
    )
    .unwrap();
    let mut manifest: Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/contract-workflow.genaimage.json"
    ))
    .unwrap();
    manifest["id"] = json!(workflow_id);
    fs::write(
        dir.join("wf.genaimage.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    dir
}

#[test]
fn discovery_merges_the_user_root_and_packs_with_their_sources() {
    let (_workspace, harness, _, _) = setup(false);
    install_pack(&harness, "extras", "pack-flow");
    let discovery = harness.discover_workflows().unwrap();
    let sources: Vec<_> = discovery
        .workflows
        .iter()
        .map(|w| (w.manifest.id.clone(), w.source.to_string()))
        .collect();
    assert_eq!(
        sources,
        [
            ("contract-workflow".to_owned(), "user".to_owned()),
            ("pack-flow".to_owned(), "pack:extras".to_owned())
        ]
    );
    assert!(discovery.diagnostics.is_empty());
    let loaded = harness.load_workflow_by_id("pack-flow").unwrap().unwrap();
    assert!(loaded.manifest_path.starts_with(&harness.config().packs[0]));
}

#[test]
fn a_duplicate_id_across_roots_is_a_diagnostic_and_unavailable() {
    let (_workspace, harness, _, _) = setup(false);
    install_pack(&harness, "extras", "contract-workflow");
    let discovery = harness.discover_workflows().unwrap();
    assert_eq!(discovery.unresolvable_ids.len(), 1);
    assert!(discovery.unresolvable_ids.contains("contract-workflow"));
    assert!(!discovery
        .indexable_manifest_paths
        .contains_key("contract-workflow"));
    let message = discovery
        .diagnostics
        .iter()
        .map(|item| item.error.to_string())
        .find(|message| message.contains("declared more than once"))
        .expect("duplicate diagnostic");
    assert!(message.contains("user '") && message.contains("pack:extras '"));
    assert!(harness.load_workflow_by_id("contract-workflow").is_err());
}

#[test]
fn a_broken_pack_is_reported_without_hiding_other_workflows() {
    let (_workspace, harness, _, _) = setup(false);
    install_pack(&harness, "good", "good-flow");
    let broken = harness.config().packs[0].join("broken");
    fs::create_dir_all(&broken).unwrap();
    fs::write(broken.join("pack.toml"), "id = 'broken'\nunknown = 1\n").unwrap();
    let discovery = harness.discover_workflows().unwrap();
    let ids: Vec<_> = discovery
        .workflows
        .iter()
        .map(|w| w.manifest.id.as_str())
        .collect();
    assert_eq!(ids, ["contract-workflow", "good-flow"]);
    assert_eq!(discovery.diagnostics.len(), 1);
    assert!(discovery.diagnostics[0].path.ends_with("broken/pack.toml"));
}

#[cfg(unix)]
#[test]
fn a_pack_workflow_graph_outside_the_pack_is_rejected() {
    let (workspace, harness, _, _) = setup(false);
    let dir = install_pack(&harness, "leaky", "leaky-flow");
    let outside = workspace.path().join("outside.json");
    fs::write(&outside, "OUTSIDE-SECRET-CONTENT").unwrap();
    fs::remove_file(dir.join("workflow.api.json")).unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("workflow.api.json")).unwrap();
    let discovery = harness.discover_workflows().unwrap();
    assert!(discovery
        .workflows
        .iter()
        .all(|w| w.manifest.id != "leaky-flow"));
    assert!(discovery.unresolvable_ids.contains("leaky-flow"));
    let message = discovery
        .diagnostics
        .iter()
        .map(|item| item.error.to_string())
        .find(|message| message.contains("outside the pack directory"))
        .expect("escape diagnostic");
    assert!(!message.contains("OUTSIDE-SECRET-CONTENT"), "{message}");
    assert!(!message.starts_with("workflow pack invalid: workflow pack invalid"));
}

#[cfg(unix)]
#[test]
fn a_pack_workflow_manifest_symlinked_outside_the_pack_is_rejected_unread() {
    let (workspace, harness, _, _) = setup(false);
    let dir = install_pack(&harness, "leaky", "leaky-flow");
    let outside = workspace.path().join("outside.genaimage.json");
    fs::rename(dir.join("wf.genaimage.json"), &outside).unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("wf.genaimage.json")).unwrap();
    let discovery = harness.discover_workflows().unwrap();
    assert!(discovery
        .workflows
        .iter()
        .all(|w| w.manifest.id != "leaky-flow"));
    assert!(discovery.diagnostics.iter().any(|item| item
        .error
        .to_string()
        .contains("outside the pack directory")));
}

#[test]
fn duplicate_claimants_stay_listed_but_unavailable_and_name_each_other() {
    let (_workspace, harness, _, _) = setup(false);
    install_pack(&harness, "extras", "contract-workflow");
    let discovery = harness.discover_workflows().unwrap();
    let claimants: Vec<_> = discovery
        .workflows
        .iter()
        .filter(|w| w.manifest.id == "contract-workflow")
        .collect();
    assert_eq!(claimants.len(), 2);
    for claimant in &claimants {
        let reason = claimant.unavailable_reason.as_deref().expect("unavailable");
        let other = if claimant.source == WorkflowSource::User {
            "pack:extras '"
        } else {
            "user '"
        };
        assert!(reason.contains(other), "{reason}");
    }
    let error = harness
        .load_workflow_by_id("contract-workflow")
        .unwrap_err();
    let HarnessError::WorkflowAmbiguous(message) = error else {
        panic!("expected an ambiguity error, got {error}");
    };
    assert!(message.contains("user '") && message.contains("pack:extras '"));
    let error = harness.load_api_workflow("contract-workflow", Some("any-revision"));
    assert!(matches!(error, Err(HarnessError::WorkflowAmbiguous(_))));
    let problems = discovery.pack_problems(discovery.packs.pack("extras").unwrap());
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("user '"));
}

#[test]
fn a_pack_directory_in_the_user_root_keeps_its_workflows_and_is_explained() {
    let (_workspace, harness, _, _) = setup(false);
    let stray = harness.config().workflows.join("stray");
    fs::create_dir_all(&stray).unwrap();
    fs::write(stray.join("pack.toml"), "id = 'stray'\nversion = '1'\n").unwrap();
    fs::write(
        stray.join("workflow.api.json"),
        include_str!("../../tests/fixtures/contract-workflow.api.json"),
    )
    .unwrap();
    let mut manifest: Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/contract-workflow.genaimage.json"
    ))
    .unwrap();
    manifest["id"] = json!("stray-flow");
    fs::write(
        stray.join("stray.genaimage.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    let discovery = harness.discover_workflows().unwrap();
    let user: Vec<_> = discovery
        .workflows
        .iter()
        .filter(|w| w.source == WorkflowSource::User)
        .map(|w| w.manifest.id.as_str())
        .collect();
    assert!(user.contains(&"stray-flow"), "{user:?}");
    assert!(discovery.packs.packs.is_empty());
    assert!(discovery.diagnostics.iter().any(|item| {
        item.path.ends_with("stray/pack.toml") && item.error.to_string().contains("`paths.packs`")
    }));
}

#[tokio::test]
async fn a_pack_with_missing_declared_files_is_never_validated_as_ok() {
    let (_workspace, harness, _, _) = setup(false);
    let dir = harness.config().packs[0].join("thin");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("pack.toml"),
        "id = 'thin'\nversion = '1'\nworkflows = ['gone.genaimage.json']\ntemplates = ['gone.md']\n",
    )
    .unwrap();
    let validation = harness.validate_pack("thin").await.unwrap().unwrap();
    assert_eq!(
        validation.status,
        crate::pack_requirements::PackStatus::Missing
    );
    assert_eq!(
        validation.diagnostics.len(),
        2,
        "{:?}",
        validation.diagnostics
    );
    assert!(validation.node_classes.is_empty() && validation.models.is_empty());
}

#[test]
fn the_refresh_id_is_reserved_for_the_route() {
    let (_workspace, harness, _, _) = setup(false);
    install_pack(&harness, "extras", "refresh");
    let discovery = harness.discover_workflows().unwrap();
    assert!(discovery
        .workflows
        .iter()
        .all(|w| w.manifest.id != "refresh"));
    assert!(discovery
        .diagnostics
        .iter()
        .any(|d| d.error.to_string().contains("reserved URL path segment")));
}

const PROFILED_GRAPH: &str = r#"{
  "3": {"class_type": "KSampler", "inputs": {"seed": 1, "steps": 20, "cfg": 7.5, "sampler_name": "euler", "bias": 0.5, "denoise": 1.0, "grain": 1}},
  "4": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": "base.safetensors"}},
  "9": {"class_type": "SaveImage", "inputs": {"filename_prefix": "genaimage"}}
}"#;

fn profiled_manifest() -> Value {
    json!({
        "schema_version": 2, "id": "profiled", "version": "1", "workflow": "workflow.api.json",
        "parameters": {
            "seed": {"node": "3", "input": "seed", "kind": "seed", "default": 1},
            "steps": {"node": "3", "input": "steps", "kind": "integer", "default": 20, "minimum": 1, "maximum": 100},
            "cfg": {"node": "3", "input": "cfg", "kind": "number", "default": 7.5, "minimum": 0, "maximum": 30},
            "sampler": {"node": "3", "input": "sampler_name", "kind": "string", "default": "euler"},
            "bias": {"node": "3", "input": "bias", "kind": "number", "default": 0.5, "minimum": -1, "maximum": 1},
            "denoise": {"node": "3", "input": "denoise", "kind": "number", "default": 1.0},
            "grain": {"node": "3", "input": "grain", "kind": "integer", "default": 1},
            "checkpoint": {"node": "4", "input": "ckpt_name", "kind": "string", "default": "base.safetensors"}
        },
        "presets": {"wide": {"steps": 30, "cfg": 5.0}},
        "preset_info": {"wide": {"label": "Wide", "kind": "layout"}},
        "outputs": [{"node": "9", "kind": "image"}]
    })
}

const PROFILES: &str = r#"
[[profiles]]
id = "base-profile"
label = "Base"
checkpoints = ["base.safetensors"]
note = "Tuned for the base checkpoint."

[profiles.values]
steps = 28
cfg = 2.0
sampler = "dpmpp_2m"
grain = 9007199254740993
bias = -0.0

[[profiles]]
id = "other-profile"
label = "Other"
checkpoints = ["other.safetensors"]

[profiles.values]
steps = 12
"#;

fn install_profiled_pack(harness: &Harness, profiles: &str) -> PathBuf {
    let dir = harness.config().packs[0].join("chars");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("pack.toml"),
        "id = 'chars'\nversion = '1'\nworkflows = ['wf.genaimage.json']\ncheckpoint_profiles = 'checkpoints.toml'\n",
    )
    .unwrap();
    fs::write(dir.join("workflow.api.json"), PROFILED_GRAPH).unwrap();
    fs::write(
        dir.join("wf.genaimage.json"),
        serde_json::to_vec(&profiled_manifest()).unwrap(),
    )
    .unwrap();
    fs::write(dir.join("checkpoints.toml"), profiles).unwrap();
    dir
}

fn profiled_request(preset: Option<&str>, profile: Option<&str>, user: Value) -> RunRequest {
    RunRequest {
        workflow: "profiled".into(),
        preset: preset.map(str::to_owned),
        parameters: serde_json::from_value(user).unwrap(),
        version: None,
        workflow_revision: None,
        checkpoint_profile: profile.map(str::to_owned),
        character: None,
        checkpoint_profile_revision: None,
    }
}

fn submitted_inputs(state: &Arc<Mutex<FakeState>>) -> Value {
    state.lock().unwrap().submission.as_ref().unwrap().0["3"]["inputs"].clone()
}

#[tokio::test]
async fn precedence_is_default_then_profile_then_preset_then_user_with_sources() {
    let (_workspace, harness, state, _) = setup(false);
    install_profiled_pack(&harness, PROFILES);
    let workflow = harness.load_workflow_by_id("profiled").unwrap().unwrap();
    let user = BTreeMap::from([("cfg".to_owned(), json!(9.5))]);
    let layered = harness
        .layer_bindings(&workflow, Some("wide"), Some("base-profile"), None, &user)
        .unwrap();
    let profile = layered.profile.as_ref().unwrap();
    let sources: BTreeMap<_, _> = workflow
        .effective_values(Some("wide"), &profile.values, &user)
        .unwrap()
        .into_iter()
        .map(|value| (value.parameter, (value.value.to_string(), value.source)))
        .collect();
    use crate::workflow::ValueSource::*;
    let expect = |value: &str, source| (value.to_owned(), source);
    assert_eq!(sources["cfg"], expect("9.5", User));
    assert_eq!(sources["steps"], expect("30", Preset));
    assert_eq!(
        sources["sampler"],
        expect("\"dpmpp_2m\"", CheckpointProfile)
    );
    assert_eq!(sources["denoise"], expect("1.0", Default));
    assert_eq!(
        sources["checkpoint"],
        expect("\"base.safetensors\"", Default)
    );

    let run = harness
        .submit(profiled_request(
            Some("wide"),
            Some("base-profile"),
            json!({"cfg": 9.5}),
        ))
        .await
        .unwrap();
    assert_eq!(run.parameters["cfg"].to_string(), "9.5");
    let inputs = submitted_inputs(&state);
    assert_eq!(inputs["steps"].to_string(), "30");
    assert_eq!(inputs["cfg"].to_string(), "9.5");
    assert_eq!(inputs["sampler_name"], "dpmpp_2m");
    assert_eq!(inputs["denoise"].to_string(), "1.0");
}

#[tokio::test]
async fn profile_numbers_stay_exact_through_binding_and_provenance() {
    let (_workspace, harness, state, _) = setup(false);
    install_profiled_pack(&harness, PROFILES);
    let run = harness
        .submit(profiled_request(None, Some("base-profile"), json!({})))
        .await
        .unwrap();
    let inputs = submitted_inputs(&state);
    assert_eq!(inputs["cfg"].to_string(), "2.0");
    assert_eq!(inputs["grain"].to_string(), "9007199254740993");
    assert_eq!(inputs["bias"].to_string(), "-0.0");
    assert_eq!(inputs["steps"].to_string(), "28");
    assert_eq!(run.parameters["cfg"].to_string(), "2.0");
    assert_eq!(run.parameters["grain"].to_string(), "9007199254740993");
    assert_eq!(run.parameters["bias"].to_string(), "-0.0");
    let preflight = fs::read_to_string(Path::new(&run.output_dir).join("preflight.json")).unwrap();
    assert!(preflight.contains("\"cfg\": 2.0"), "{preflight}");
    assert!(preflight.contains("9007199254740993"), "{preflight}");
}

#[tokio::test]
async fn a_profile_is_never_applied_unless_named() {
    let (_workspace, harness, state, _) = setup(false);
    install_profiled_pack(&harness, PROFILES);
    harness
        .submit(profiled_request(
            None,
            None,
            json!({"checkpoint": "base.safetensors"}),
        ))
        .await
        .unwrap();
    assert_eq!(
        submitted_inputs(&state),
        json!({"seed": 1, "steps": 20, "cfg": 7.5, "sampler_name": "euler", "bias": 0.5, "denoise": 1.0, "grain": 1})
    );
    let run = harness.repository.list(10).unwrap().remove(0);
    let preflight: Value = serde_json::from_slice(
        &fs::read(Path::new(&run.output_dir).join("preflight.json")).unwrap(),
    )
    .unwrap();
    assert!(preflight.get("checkpoint_profile").is_none());
}

#[test]
fn an_unnamed_profile_leaves_request_fingerprints_unchanged() {
    let without = profiled_request(Some("wide"), None, json!({"cfg": 9.5}));
    assert_eq!(
        serde_json::to_string(&without).unwrap(),
        r#"{"workflow":"profiled","preset":"wide","parameters":{"cfg":9.5},"version":null}"#
    );
    let with = profiled_request(Some("wide"), Some("base-profile"), json!({"cfg": 9.5}));
    assert!(serde_json::to_string(&with)
        .unwrap()
        .ends_with(r#""checkpoint_profile":"base-profile"}"#));
    let old: RunRequest =
        serde_json::from_str(r#"{"workflow":"profiled","parameters":{}}"#).unwrap();
    assert_eq!(old.checkpoint_profile, None);
}

#[tokio::test]
async fn a_named_profile_needs_an_exact_checkpoint_match_and_writes_nothing_otherwise() {
    let (_workspace, harness, state, _) = setup(false);
    install_profiled_pack(&harness, PROFILES);
    for checkpoint in [
        "Base.safetensors",
        "base.safetensors ",
        "base",
        "other.safetensors",
    ] {
        let error = harness
            .submit(profiled_request(
                None,
                Some("base-profile"),
                json!({"checkpoint": checkpoint}),
            ))
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("matching is exact"), "{checkpoint}: {error}");
        assert!(error.contains("base.safetensors"), "{error}");
    }
    let unknown = harness
        .submit(profiled_request(None, Some("base"), json!({})))
        .await
        .unwrap_err()
        .to_string();
    assert!(
        unknown.contains("no checkpoint profile 'base'"),
        "{unknown}"
    );
    assert!(state.lock().unwrap().submission.is_none());
    assert!(harness.repository.list(10).unwrap().is_empty());
}

#[tokio::test]
async fn a_profile_cannot_be_named_for_a_user_workflow() {
    let (_workspace, harness, _, mut request) = setup(false);
    request.checkpoint_profile = Some("base-profile".into());
    let error = harness.submit(request).await.unwrap_err().to_string();
    assert!(error.contains("does not belong to a pack"), "{error}");
}

#[tokio::test]
async fn the_profile_is_recorded_and_a_rerun_replays_the_pinned_values() {
    let (_workspace, harness, state, _) = setup(false);
    let dir = install_profiled_pack(&harness, PROFILES);
    let source = harness
        .submit(profiled_request(None, Some("base-profile"), json!({})))
        .await
        .unwrap();
    let first_prompt = state.lock().unwrap().submission.clone().unwrap().0;
    let preflight = |run: &RunRecord| -> Value {
        serde_json::from_slice(
            &fs::read(Path::new(&run.output_dir).join("preflight.json")).unwrap(),
        )
        .unwrap()
    };
    assert_eq!(preflight(&source)["checkpoint_profile"], "base-profile");

    fs::write(
        dir.join("checkpoints.toml"),
        "[[profiles]]\nid = 'x'\nlabel = 'X'\ncheckpoints = ['z']\n",
    )
    .unwrap();
    state.lock().unwrap().submission = None;
    let rerun = harness
        .rerun("again".into(), source.id.clone())
        .await
        .unwrap()
        .run;
    assert_eq!(rerun.parameters, source.parameters);
    let second_prompt = state.lock().unwrap().submission.clone().unwrap().0;
    assert_eq!(
        serde_json::to_string(&second_prompt).unwrap(),
        serde_json::to_string(&first_prompt).unwrap()
    );
    assert_eq!(preflight(&rerun)["checkpoint_profile"], "base-profile");
    {
        let mut state = state.lock().unwrap();
        state.queue_position = None;
        state.history_outcome = HistoryOutcome::Completed;
    }
    harness.reconcile(&rerun.id).await.unwrap();
    let manifest: Value = serde_json::from_slice(
        &fs::read(Path::new(&rerun.output_dir).join("run-manifest.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["checkpoint_profile"], "base-profile");
}

#[test]
fn pack_problems_name_every_malformed_or_invalid_profile_file() {
    let broken = [
        ("not toml [", "expected"),
        ("[[profiles]]\nid = 'a'\nlabel = 'A'\ncheckpoints = ['x']\nfamily = 'sdxl'\n", "unknown field"),
        ("[[profiles]]\nid = 'a'\nlabel = 'A'\ncheckpoints = []\n", "exact checkpoint names"),
        ("[[profiles]]\nid = 'a'\nlabel = 'A'\ncheckpoints = ['x','x']\n", "listed twice"),
        ("[[profiles]]\nid = 'a'\nlabel = 'A'\ncheckpoints = ['x']\n[[profiles]]\nid = 'a'\nlabel = 'B'\ncheckpoints = ['y']\n", "declared twice"),
        ("[[profiles]]\nid = 'A b'\nlabel = 'A'\ncheckpoints = ['x']\n", "must be"),
        ("[[profiles]]\nid = 'a'\nlabel = 'A'\ncheckpoints = ['x']\n[profiles.values]\nsteps = [1]\n", "must be a string"),
        ("[[profiles]]\nid = 'a'\nlabel = 'A'\ncheckpoints = ['x']\n[profiles.values]\nsteps = 'many'\n", "is invalid for workflow 'profiled'"),
        ("[[profiles]]\nid = 'a'\nlabel = 'A'\ncheckpoints = ['x']\n[profiles.values]\nsteps = 101\n", "above maximum"),
        ("[[profiles]]\nid = 'a'\nlabel = 'A'\ncheckpoints = ['x']\n[profiles.values]\nstyle_prefix = 'x'\n", "no workflow of pack 'chars' defines"),
        ("[[profiles]]\nid = 'a'\nlabel = 'A'\ncheckpoints = ['x']\n[profiles.values]\ncfg = nan\n", "must be a string"),
        ("[[profiles]]\nid = 'a'\nlabel = 'A'\ncheckpoints = ['x']\n[profiles.values]\ncfg = inf\n", "must be a string"),
        ("[[profiles]]\nid = 'a'\nlabel = 'A'\ncheckpoints = ['x']\n[profiles.values]\ncfg = -inf\n", "must be a string"),
        ("[[profiles]]\nid = 'a'\nlabel = 'A'\ncheckpoints = ['x']\n[profiles.values]\nseed = 5\n", "must not set 'seed' of workflow 'profiled': it is a seed"),
        ("[[profiles]]\nid = 'a'\nlabel = 'A'\ncheckpoints = ['x']\n[profiles.values]\ncheckpoint = 'y.safetensors'\n", "must not set the checkpoint parameter 'checkpoint' of workflow 'profiled'"),
    ];
    for (source, expected) in broken {
        let (_workspace, harness, _, _) = setup(false);
        install_profiled_pack(&harness, source);
        let discovery = harness.discover_workflows().unwrap();
        let problems = discovery.pack_problems(discovery.packs.pack("chars").unwrap());
        assert!(
            problems.iter().any(|problem| problem.contains(expected)),
            "{source}: {problems:?}"
        );
    }
    let (_workspace, harness, _, _) = setup(false);
    install_profiled_pack(&harness, PROFILES);
    let discovery = harness.discover_workflows().unwrap();
    assert_eq!(
        discovery.pack_problems(discovery.packs.pack("chars").unwrap()),
        Vec::<String>::new()
    );
    let pack = discovery.packs.pack("chars").unwrap();
    assert_eq!(pack.checkpoint_profiles.len(), 2);
}

#[test]
fn a_malformed_profile_file_loads_no_profiles_at_all() {
    let (_workspace, harness, _, _) = setup(false);
    let source =
        format!("{PROFILES}\n[[profiles]]\nid = 'broken'\nlabel = 'B'\ncheckpoints = []\n");
    install_profiled_pack(&harness, &source);
    let discovery = harness.discover_workflows().unwrap();
    assert!(discovery
        .packs
        .pack("chars")
        .unwrap()
        .checkpoint_profiles
        .is_empty());
}

#[test]
fn profile_files_are_path_confined_and_missing_files_are_reported() {
    let (workspace, harness, _, _) = setup(false);
    let dir = install_profiled_pack(&harness, PROFILES);
    fs::remove_file(dir.join("checkpoints.toml")).unwrap();
    let discovery = harness.discover_workflows().unwrap();
    let pack = discovery.packs.pack("chars").unwrap();
    assert!(discovery
        .pack_problems(pack)
        .iter()
        .any(|problem| problem.contains("checkpoint profiles 'checkpoints.toml'")));
    #[cfg(unix)]
    {
        let outside = workspace.path().join("outside.toml");
        fs::write(&outside, PROFILES).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("checkpoints.toml")).unwrap();
        let discovery = harness.discover_workflows().unwrap();
        assert!(discovery.packs.pack("chars").is_none());
        assert!(discovery.diagnostics.iter().any(|item| item
            .error
            .to_string()
            .contains("outside the pack directory")));
    }
    let _ = workspace;
}

fn pack_profile(harness: &Harness, id: &str) -> crate::checkpoint_profiles::CheckpointProfile {
    harness
        .discover_workflows()
        .unwrap()
        .packs
        .pack("chars")
        .unwrap()
        .checkpoint_profiles
        .iter()
        .find(|profile| profile.id == id)
        .unwrap()
        .clone()
}

#[tokio::test]
async fn a_profile_that_sets_a_seed_an_image_or_the_checkpoint_is_refused_at_run_time_too() {
    for (value, expected) in [
        ("seed = 5", "must not set 'seed'"),
        (
            "checkpoint = 'base.safetensors'",
            "must not set the checkpoint parameter",
        ),
    ] {
        let (_workspace, harness, state, _) = setup(false);
        install_profiled_pack(
            &harness,
            &format!("[[profiles]]\nid = 'a'\nlabel = 'A'\ncheckpoints = ['base.safetensors']\n[profiles.values]\n{value}\n"),
        );
        let error = harness
            .submit(profiled_request(None, Some("a"), json!({})))
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains(expected), "{value}: {error}");
        assert!(state.lock().unwrap().submission.is_none());
        assert!(harness.repository.list(10).unwrap().is_empty());
    }
}

#[test]
fn values_for_parameters_a_workflow_lacks_are_dropped_but_reported() {
    let (_workspace, harness, _, _) = setup(false);
    install_profiled_pack(
        &harness,
        "[[profiles]]\nid = 'a'\nlabel = 'A'\ncheckpoints = ['base.safetensors']\n[profiles.values]\nsteps = 12\nstyle_prefix = 'x'\n",
    );
    let workflow = harness.load_workflow_by_id("profiled").unwrap().unwrap();
    let user = BTreeMap::new();
    let layered = harness
        .layer_bindings(&workflow, None, Some("a"), None, &user)
        .unwrap();
    let profile = layered.profile.unwrap();
    assert_eq!(profile.ignored, ["style_prefix"]);
    assert_eq!(profile.values.keys().collect::<Vec<_>>(), ["steps"]);
    assert_eq!(
        layered.overrides,
        BTreeMap::from([("steps".to_owned(), json!(12))])
    );
}

#[test]
fn the_revision_covers_every_field_and_the_exact_number_text() {
    let base = |extra: &str| {
        crate::checkpoint_profiles::parse_profiles(&format!(
            "[[profiles]]\nid = 'a'\nlabel = 'A'\ncheckpoints = ['x']\n{extra}"
        ))
        .unwrap()
        .remove(0)
        .revision()
    };
    let plain = base("");
    assert!(
        plain.starts_with("sha256:") && plain.len() == 7 + 64,
        "{plain}"
    );
    assert_eq!(plain, base(""));
    let revisions = [
        base("note = 'n'\n"),
        base("[profiles.values]\ncfg = 2.0\n"),
        base("[profiles.values]\ncfg = 2\n"),
        base("[profiles.values]\ncfg = 2.5\n"),
        base("[profiles.values]\nsteps = 9007199254740993\n"),
        base("[profiles.values]\nsteps = 9007199254740992\n"),
    ];
    let mut all: Vec<_> = revisions.iter().chain([&plain]).collect();
    all.sort();
    all.dedup();
    assert_eq!(all.len(), 7, "{revisions:?}");
}

#[tokio::test]
async fn a_matching_revision_is_accepted_and_recorded_and_a_mismatch_writes_nothing() {
    let (_workspace, harness, state, _) = setup(false);
    let dir = install_profiled_pack(&harness, PROFILES);
    let revision = pack_profile(&harness, "base-profile").revision();
    let mut request = profiled_request(None, Some("base-profile"), json!({}));
    request.checkpoint_profile_revision = Some(format!("{revision}0"));
    let error = harness.submit(request.clone()).await.unwrap_err();
    assert!(
        matches!(error, HarnessError::CheckpointProfileChanged),
        "{error}"
    );
    assert_eq!(
        error.to_string(),
        "The checkpoint profile changed since it was reviewed."
    );
    assert!(state.lock().unwrap().submission.is_none());
    assert!(harness.repository.list(10).unwrap().is_empty());

    request.checkpoint_profile_revision = Some(revision.clone());
    let run = harness.submit(request.clone()).await.unwrap();
    let preflight: Value = serde_json::from_slice(
        &fs::read(Path::new(&run.output_dir).join("preflight.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(preflight["checkpoint_profile_revision"], revision.as_str());
    {
        let mut state = state.lock().unwrap();
        state.queue_position = None;
        state.history_outcome = HistoryOutcome::Completed;
    }
    harness.reconcile(&run.id).await.unwrap();
    let manifest: Value = serde_json::from_slice(
        &fs::read(Path::new(&run.output_dir).join("run-manifest.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["checkpoint_profile_revision"], revision.as_str());

    let edited = PROFILES.replace("steps = 28", "steps = 29");
    fs::write(dir.join("checkpoints.toml"), edited).unwrap();
    state.lock().unwrap().submission = None;
    let error = harness.submit(request).await.unwrap_err();
    assert!(
        matches!(error, HarnessError::CheckpointProfileChanged),
        "{error}"
    );
    assert!(state.lock().unwrap().submission.is_none());
    assert_eq!(harness.repository.list(10).unwrap().len(), 1);
}

#[tokio::test]
async fn a_revision_without_a_profile_is_an_invalid_request() {
    let (_workspace, harness, state, _) = setup(false);
    install_profiled_pack(&harness, PROFILES);
    let mut request = profiled_request(None, None, json!({}));
    request.checkpoint_profile_revision = Some("sha256:00".into());
    let error = harness.submit(request).await.unwrap_err();
    assert!(
        matches!(error, HarnessError::InvalidRunRequest(_)),
        "{error}"
    );
    assert!(state.lock().unwrap().submission.is_none());
}

#[tokio::test]
async fn a_rerun_records_the_original_revision_even_after_the_profile_changed() {
    let (_workspace, harness, state, _) = setup(false);
    let dir = install_profiled_pack(&harness, PROFILES);
    let revision = pack_profile(&harness, "base-profile").revision();
    let mut request = profiled_request(None, Some("base-profile"), json!({}));
    request.checkpoint_profile_revision = Some(revision.clone());
    let source = harness.submit(request).await.unwrap();
    fs::write(
        dir.join("checkpoints.toml"),
        PROFILES.replace("steps = 28", "steps = 29"),
    )
    .unwrap();
    state.lock().unwrap().submission = None;
    let rerun = harness.rerun("again".into(), source.id).await.unwrap().run;
    let preflight: Value = serde_json::from_slice(
        &fs::read(Path::new(&rerun.output_dir).join("preflight.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(preflight["checkpoint_profile_revision"], revision.as_str());
}

#[tokio::test]
async fn a_non_string_checkpoint_is_not_reported_as_missing() {
    let (_workspace, harness, state, _) = setup(false);
    install_profiled_pack(&harness, PROFILES);
    let error = harness
        .submit(profiled_request(
            None,
            Some("base-profile"),
            json!({"checkpoint": 5}),
        ))
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("to be a checkpoint name (a string); got 5"),
        "{error}"
    );
    assert!(!error.contains("none was given"), "{error}");
    assert!(state.lock().unwrap().submission.is_none());
}

#[tokio::test]
async fn a_pack_whose_profile_file_failed_to_load_says_so() {
    let (_workspace, harness, _, _) = setup(false);
    install_profiled_pack(
        &harness,
        "[[profiles]]\nid = 'a'\nlabel = 'A'\ncheckpoints = []\n",
    );
    let error = harness
        .submit(profiled_request(None, Some("a"), json!({})))
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("failed to load") && error.contains("doctor"),
        "{error}"
    );
    assert!(!error.contains("list the profiles"), "{error}");
}

#[tokio::test]
async fn a_profile_that_sets_an_image_upload_is_a_pack_problem_and_refused_at_run_time() {
    let (_workspace, harness, state, _) = setup(false);
    let dir = install_profiled_pack(
        &harness,
        "[[profiles]]\nid = 'a'\nlabel = 'A'\ncheckpoints = ['base.safetensors']\n[profiles.values]\nreference = 'cat.png'\n",
    );
    let mut graph: Value = serde_json::from_str(PROFILED_GRAPH).unwrap();
    graph["5"] = json!({"class_type": "LoadImage", "inputs": {"image": "example.png"}});
    fs::write(dir.join("workflow.api.json"), graph.to_string()).unwrap();
    let mut manifest = profiled_manifest();
    manifest["parameters"]["reference"] =
        json!({"node": "5", "input": "image", "kind": "image_upload"});
    fs::write(dir.join("wf.genaimage.json"), manifest.to_string()).unwrap();

    let discovery = harness.discover_workflows().unwrap();
    let problems = discovery.pack_problems(discovery.packs.pack("chars").unwrap());
    assert!(
        problems.iter().any(|problem| problem
            .contains("must not set 'reference' of workflow 'profiled': it is an image upload")),
        "{problems:?}"
    );
    let error = harness
        .submit(profiled_request(None, Some("a"), json!({})))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("must not set 'reference'"), "{error}");
    assert!(state.lock().unwrap().submission.is_none());
    assert!(harness.repository.list(10).unwrap().is_empty());
}
