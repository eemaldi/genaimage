//! A fake ComfyUI that keeps its queue and history in memory, as the real one
//! does, so that a restart empties both.

use std::{collections::BTreeMap, sync::Mutex};

use tempfile::TempDir;
use tokio::{sync::mpsc, time::timeout};

use super::*;
use crate::{
    async_trait,
    image_backend::{
        EventMonitor, HistorySnapshot, OutputReference, QueueSnapshot, UploadResponse,
    },
    HarnessConfig,
};

#[derive(Default)]
struct Comfy {
    unreachable: bool,
    running: Vec<String>,
    pending: Vec<String>,
    finished: Vec<String>,
    submissions: usize,
    history_reads: usize,
    finish_on_history_read: Option<usize>,
    socket_noise: bool,
}

#[derive(Clone, Default)]
struct FakeComfy(Arc<Mutex<Comfy>>);

impl FakeComfy {
    fn start(&self, prompt_id: &str) {
        let mut comfy = self.0.lock().unwrap();
        comfy.pending.retain(|id| id != prompt_id);
        comfy.running.push(prompt_id.to_owned());
    }

    fn finish(&self, prompt_id: &str) {
        let mut comfy = self.0.lock().unwrap();
        comfy.running.retain(|id| id != prompt_id);
        comfy.pending.retain(|id| id != prompt_id);
        comfy.finished.push(prompt_id.to_owned());
    }

    fn restart(&self) {
        let mut comfy = self.0.lock().unwrap();
        comfy.running.clear();
        comfy.pending.clear();
        comfy.finished.clear();
    }

    fn set_unreachable(&self, unreachable: bool) {
        self.0.lock().unwrap().unreachable = unreachable;
    }

    fn reachable(&self) -> Result<()> {
        if self.0.lock().unwrap().unreachable {
            return Err(HarnessError::ComfyUi("connection refused".to_owned()));
        }
        Ok(())
    }
}

#[async_trait]
impl ImageBackend for FakeComfy {
    fn name(&self) -> &str {
        "fake comfyui"
    }

    fn base_url(&self) -> &str {
        "fake://comfyui"
    }

    async fn health(&self) -> Result<BackendHealth> {
        self.reachable()?;
        Ok(BackendHealth {
            system: json!({"system": {"comfyui_version": "0.46.0"}}),
        })
    }

    async fn object_info(&self) -> Result<Value> {
        self.reachable()?;
        Ok(
            json!({"KSampler": {}, "CheckpointLoaderSimple": {}, "SaveImage": {}, "LoadImage": {}, "LoadImageMask": {}}),
        )
    }

    async fn queue(&self) -> Result<QueueSnapshot> {
        self.reachable()?;
        let comfy = self.0.lock().unwrap();
        Ok(QueueSnapshot {
            running: comfy.running.clone(),
            pending: comfy.pending.clone(),
            raw: Value::Null,
        })
    }

    async fn submit(&self, _: &Value, _: &str, prompt_id: &str) -> Result<PromptResponse> {
        self.reachable()?;
        let mut comfy = self.0.lock().unwrap();
        comfy.submissions += 1;
        comfy.pending.push(prompt_id.to_owned());
        Ok(PromptResponse {
            prompt_id: prompt_id.to_owned(),
            number: None,
            node_errors: Value::Null,
        })
    }

    async fn history(&self, prompt_id: &str) -> Result<HistorySnapshot> {
        self.reachable()?;
        let finished = {
            let mut comfy = self.0.lock().unwrap();
            comfy.history_reads += 1;
            if comfy.finish_on_history_read == Some(comfy.history_reads) {
                comfy.running.retain(|id| id != prompt_id);
                comfy.pending.retain(|id| id != prompt_id);
                comfy.finished.push(prompt_id.to_owned());
            }
            comfy.finished.iter().any(|id| id == prompt_id)
        };
        let (outcome, outputs) = if finished {
            (
                HistoryOutcome::Completed,
                vec![OutputReference {
                    node_id: "9".to_owned(),
                    kind: "images".to_owned(),
                    filename: "result.png".to_owned(),
                    subfolder: String::new(),
                    output_type: "output".to_owned(),
                }],
            )
        } else {
            (HistoryOutcome::NotFound, vec![])
        };
        Ok(HistorySnapshot {
            prompt_id: prompt_id.to_owned(),
            outcome,
            outputs,
            raw: json!({}),
        })
    }

    async fn delete_queued(&self, prompt_id: &str) -> Result<Value> {
        self.0.lock().unwrap().pending.retain(|id| id != prompt_id);
        Ok(Value::Null)
    }

    async fn interrupt(&self, _: &str) -> Result<Value> {
        Ok(Value::Null)
    }

    async fn upload_image(&self, _: &Path) -> Result<UploadResponse> {
        unreachable!("these tests upload nothing")
    }

    async fn download_output(&self, _: &OutputReference) -> Result<Vec<u8>> {
        self.reachable()?;
        Ok(b"fake image output".to_vec())
    }

    async fn monitor_events(&self, _: &str) -> Result<EventMonitor> {
        let noisy = self.0.lock().unwrap().socket_noise;
        let (sender, receiver) = mpsc::channel(1);
        Ok(EventMonitor::new(
            receiver,
            tokio::spawn(async move {
                if noisy {
                    loop {
                        let event = BackendEvent {
                            event_type: "websocket_error".to_owned(),
                            prompt_id: None,
                            node_id: None,
                            value: None,
                            maximum: None,
                            message: Some("WebSocket connection failed".to_owned()),
                            raw: Value::Null,
                        };
                        if sender.send(event).await.is_err() {
                            return;
                        }
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                }
                let _sender = sender;
                std::future::pending::<()>().await;
            }),
        ))
    }
}

const FAST: MonitorPolicy = MonitorPolicy {
    poll: Duration::from_millis(10),
    backoff_max: Duration::from_millis(40),
    give_up: Duration::from_secs(30),
    absence_recheck: Duration::from_millis(5),
};

async fn setup(policy: MonitorPolicy) -> (TempDir, Harness, FakeComfy, RunRecord) {
    let workspace = tempfile::tempdir().unwrap();
    let mut config =
        HarnessConfig::load_with(workspace.path(), None, workspace.path(), |key| match key {
            "HOME" | "XDG_CONFIG_HOME" | "XDG_DATA_HOME" => {
                Some(workspace.path().display().to_string())
            }
            _ => None,
        })
        .unwrap();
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
    let comfy = FakeComfy::default();
    let harness = Harness::new(config, Arc::new(comfy.clone()))
        .unwrap()
        .with_monitor_policy(policy);
    let run = harness
        .submit(RunRequest {
            workflow: "contract-workflow".to_owned(),
            preset: Some("fast".to_owned()),
            parameters: BTreeMap::from([("seed".to_owned(), json!(123))]),
            version: None,
            workflow_revision: None,
            checkpoint_profile: None,
            checkpoint_profile_revision: None,
            character: None,
        })
        .await
        .unwrap();
    (workspace, harness, comfy, run)
}

fn event_types(harness: &Harness, run: &RunRecord) -> Vec<String> {
    harness
        .run_events(&run.id, 200)
        .unwrap()
        .into_iter()
        .map(|event| event.event_type)
        .collect()
}

async fn until(mut condition: impl FnMut() -> bool) {
    timeout(Duration::from_secs(5), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("condition was not met in time");
}

fn spawn_monitor(harness: &Harness, run: &RunRecord) -> tokio::task::JoinHandle<Result<()>> {
    let (harness, id) = (harness.clone(), run.id.clone());
    tokio::spawn(async move {
        harness
            .monitor_run(&id, &CancellationToken::new(), &CancellationToken::new())
            .await
    })
}

#[tokio::test]
async fn restart_mid_run_settles_the_run_as_lost_without_resubmitting() {
    let (_workspace, harness, comfy, run) = setup(FAST).await;
    comfy.start(&run.prompt_id);
    assert_eq!(
        harness.reconcile(&run.id).await.unwrap().run.status,
        RunStatus::Running
    );
    let mut bus = harness.events().subscribe();
    comfy.restart();

    let result = harness.reconcile(&run.id).await.unwrap();
    assert_eq!(result.outcome, ReconcileOutcome::Terminal);
    assert_eq!(result.run.status, RunStatus::Lost);
    assert_eq!(result.run.lost_reason, Some(LostReason::PromptAbsent));
    assert!(result.run.completed_at.is_some());
    assert!(result.run.manifest_path.is_none());
    assert!(result.outputs.is_empty());
    assert!(result
        .run
        .error
        .as_deref()
        .unwrap()
        .contains("no longer holds"));
    let lost = harness
        .run_events(&run.id, 50)
        .unwrap()
        .into_iter()
        .find(|event| event.event_type == "run_lost")
        .unwrap();
    assert_eq!(lost.payload["reason"], "prompt_absent");
    assert_eq!(lost.payload["previous_status"], "running");
    loop {
        match timeout(Duration::from_secs(2), bus.recv())
            .await
            .unwrap()
            .unwrap()
            .event
        {
            Event::RunLost { run: lost } => {
                assert_eq!(lost.status, RunStatus::Lost);
                break;
            }
            Event::RunCompleted { .. } | Event::RunFailed { .. } => {
                panic!("a lost run settled as finished")
            }
            _ => {}
        }
    }

    let again = harness.reconcile(&run.id).await.unwrap();
    assert_eq!(again.outcome, ReconcileOutcome::Terminal);
    assert_eq!(
        event_types(&harness, &run)
            .iter()
            .filter(|kind| *kind == "run_lost")
            .count(),
        1
    );
    assert_eq!(comfy.0.lock().unwrap().submissions, 1);

    let reloaded = Harness::new(harness.config().clone(), Arc::new(comfy.clone())).unwrap();
    let stored = reloaded.get_run(&run.id).unwrap();
    assert_eq!(stored.status, RunStatus::Lost);
    assert_eq!(stored.error, result.run.error);
    assert_eq!(stored.lost_reason, Some(LostReason::PromptAbsent));
    assert_eq!(stored.completed_at, result.run.completed_at);
    assert!(reloaded.repository().active().unwrap().is_empty());
    assert!(reloaded.reconcile_all().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_late_result_never_reopens_a_lost_run() {
    let (_workspace, harness, comfy, run) = setup(FAST).await;
    comfy.start(&run.prompt_id);
    comfy.restart();
    assert_eq!(
        harness.reconcile(&run.id).await.unwrap().run.status,
        RunStatus::Lost
    );

    comfy.finish(&run.prompt_id);
    let result = harness.reconcile(&run.id).await.unwrap();
    assert_eq!(result.run.status, RunStatus::Lost);
    assert!(result.outputs.is_empty());
    assert!(!event_types(&harness, &run).contains(&"run_completed".to_owned()));

    // A completion racing the settlement loses the compare-and-set too.
    for next in [RunStatus::Completed, RunStatus::Failed, RunStatus::Running] {
        assert!(harness
            .repository()
            .compare_and_set_status(&run.id, RunStatus::Running, next, None, None)
            .unwrap()
            .is_none());
    }
    assert!(harness
        .repository()
        .compare_and_set_lost(
            &run.id,
            RunStatus::Running,
            LostReason::PromptAbsent,
            "again"
        )
        .unwrap()
        .is_none());
    assert_eq!(harness.get_run(&run.id).unwrap().status, RunStatus::Lost);
}

#[tokio::test]
async fn a_result_that_appears_on_the_second_look_is_adopted_not_lost() {
    let (_workspace, harness, comfy, run) = setup(FAST).await;
    comfy.restart();
    comfy.0.lock().unwrap().finish_on_history_read = Some(2);

    let result = harness.reconcile(&run.id).await.unwrap();
    assert_eq!(result.run.status, RunStatus::Queued);
    assert_eq!(result.outcome, ReconcileOutcome::StillAmbiguous);

    let result = harness.reconcile(&run.id).await.unwrap();
    assert_eq!(result.run.status, RunStatus::Completed);
    assert_eq!(result.outputs.len(), 1);
}

#[tokio::test]
async fn a_run_with_a_pending_cancellation_is_settled_as_lost_too() {
    let (_workspace, harness, comfy, run) = setup(FAST).await;
    comfy.start(&run.prompt_id);
    harness.reconcile(&run.id).await.unwrap();
    assert_eq!(
        harness.cancel(&run.id).await.unwrap().status,
        RunStatus::Cancelling
    );
    comfy.restart();
    let result = harness.reconcile(&run.id).await.unwrap();
    assert_eq!(result.run.status, RunStatus::Lost);
    assert_eq!(
        result.run.lost_reason,
        Some(LostReason::CancellationUnconfirmed)
    );
    assert!(result.run.error.unwrap().contains("never confirmed"));
    let lost = harness
        .run_events(&run.id, 50)
        .unwrap()
        .into_iter()
        .find(|event| event.event_type == "run_lost")
        .unwrap();
    assert_eq!(lost.payload["previous_status"], "cancelling");
}

#[tokio::test]
async fn an_unreachable_comfyui_is_never_a_lost_run() {
    let (_workspace, harness, comfy, run) = setup(FAST).await;
    comfy.start(&run.prompt_id);
    comfy.set_unreachable(true);
    assert!(matches!(
        harness.reconcile(&run.id).await,
        Err(HarnessError::ComfyUi(_))
    ));
    assert_eq!(harness.get_run(&run.id).unwrap().status, RunStatus::Queued);
}

#[tokio::test]
async fn monitor_waits_out_an_outage_and_reports_the_result() {
    let (_workspace, harness, comfy, run) = setup(FAST).await;
    comfy.start(&run.prompt_id);
    comfy.set_unreachable(true);
    let mut bus = harness.events().subscribe();
    let monitor = spawn_monitor(&harness, &run);

    until(|| event_types(&harness, &run).contains(&"backend_unreachable".to_owned())).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(!harness.get_run(&run.id).unwrap().status.is_terminal());

    comfy.set_unreachable(false);
    comfy.finish(&run.prompt_id);
    timeout(Duration::from_secs(5), monitor)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        harness.get_run(&run.id).unwrap().status,
        RunStatus::Completed
    );
    let kinds = event_types(&harness, &run);
    for kind in ["backend_unreachable", "backend_recovered", "run_completed"] {
        assert_eq!(
            kinds.iter().filter(|seen| *seen == kind).count(),
            1,
            "{kind}"
        );
    }
    let mut announced = Vec::new();
    while let Ok(Ok(envelope)) = timeout(Duration::from_millis(50), bus.recv()).await {
        if let Event::RunProgress {
            backend_event: Some(event),
            ..
        } = envelope.event
        {
            announced.push(event.event_type);
        }
    }
    assert!(announced.contains(&"backend_unreachable".to_owned()));
    assert!(announced.contains(&"backend_recovered".to_owned()));
}

#[tokio::test]
async fn monitor_settles_a_run_lost_to_a_restart() {
    let (_workspace, harness, comfy, run) = setup(FAST).await;
    comfy.start(&run.prompt_id);
    let monitor = spawn_monitor(&harness, &run);
    until(|| harness.get_run(&run.id).unwrap().status == RunStatus::Running).await;
    comfy.restart();
    timeout(Duration::from_secs(5), monitor)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(harness.get_run(&run.id).unwrap().status, RunStatus::Lost);
}

#[tokio::test]
async fn monitor_stops_after_a_long_outage_without_settling() {
    let policy = MonitorPolicy {
        give_up: Duration::from_millis(150),
        ..FAST
    };
    let (_workspace, harness, comfy, run) = setup(policy).await;
    comfy.start(&run.prompt_id);
    comfy.set_unreachable(true);
    let result = timeout(Duration::from_secs(5), spawn_monitor(&harness, &run))
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(result, Err(HarnessError::ComfyUi(_))));
    assert!(!harness.get_run(&run.id).unwrap().status.is_terminal());
    let kinds = event_types(&harness, &run);
    assert!(kinds.contains(&"backend_unreachable".to_owned()));
    assert!(kinds.contains(&"monitor_stopped".to_owned()));

    comfy.set_unreachable(false);
    comfy.finish(&run.prompt_id);
    assert_eq!(
        harness.reconcile(&run.id).await.unwrap().run.status,
        RunStatus::Completed
    );
}

#[test]
fn back_off_doubles_up_to_its_bound_without_overflow() {
    let policy = MonitorPolicy::default();
    let delays: Vec<u64> = [0, 1, 2, 3, 4, 5, 6, u32::MAX]
        .into_iter()
        .map(|failures| policy.delay_after(failures).as_secs())
        .collect();
    assert_eq!(delays, [1, 2, 4, 8, 16, 30, 30, 30]);
}

#[tokio::test]
async fn a_websocket_that_cannot_connect_is_recorded_once_during_an_outage() {
    let (_workspace, harness, comfy, run) = setup(FAST).await;
    comfy.start(&run.prompt_id);
    comfy.0.lock().unwrap().socket_noise = true;
    comfy.set_unreachable(true);
    let monitor = spawn_monitor(&harness, &run);
    until(|| event_types(&harness, &run).contains(&"backend_unreachable".to_owned())).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let count = |kind: &str| {
        event_types(&harness, &run)
            .iter()
            .filter(|seen| *seen == kind)
            .count()
    };
    assert_eq!(count("websocket_error"), 1, "about 200 were sent");

    comfy.set_unreachable(false);
    comfy.finish(&run.prompt_id);
    timeout(Duration::from_secs(5), monitor)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(count("websocket_error"), 1);
}

#[tokio::test]
async fn monitor_stops_on_shutdown_in_the_middle_of_a_back_off() {
    let policy = MonitorPolicy {
        backoff_max: Duration::from_secs(60),
        ..FAST
    };
    let (_workspace, harness, comfy, run) = setup(policy).await;
    comfy.start(&run.prompt_id);
    comfy.set_unreachable(true);
    let (stop, deadline) = (CancellationToken::new(), CancellationToken::new());
    let monitor = {
        let (harness, id, stop, deadline) = (
            harness.clone(),
            run.id.clone(),
            stop.clone(),
            deadline.clone(),
        );
        tokio::spawn(async move { harness.monitor_run(&id, &stop, &deadline).await })
    };
    until(|| event_types(&harness, &run).contains(&"backend_unreachable".to_owned())).await;
    // Delays double from 10 ms; after this the next one is far longer than the test.
    tokio::time::sleep(Duration::from_millis(400)).await;
    stop.cancel();
    timeout(Duration::from_millis(500), monitor)
        .await
        .expect("shutdown must not wait for the back-off")
        .unwrap()
        .unwrap();
    assert!(!harness.get_run(&run.id).unwrap().status.is_terminal());
}

fn second_view(harness: &Harness) -> (Harness, FakeComfy) {
    let comfy = FakeComfy::default();
    let other = Harness::new(harness.config().clone(), Arc::new(comfy.clone()))
        .unwrap()
        .with_monitor_policy(FAST);
    (other, comfy)
}

#[tokio::test]
async fn a_completion_committed_first_beats_a_stale_loss_and_keeps_its_outputs() {
    let (_workspace, harness, comfy, run) = setup(FAST).await;
    comfy.start(&run.prompt_id);
    let stale = harness.reconcile(&run.id).await.unwrap().run;
    assert_eq!(stale.status, RunStatus::Running);
    // A second process sees the finished prompt; this one still sees an empty ComfyUI.
    let (other, other_comfy) = second_view(&harness);
    other_comfy.finish(&run.prompt_id);
    let done = other.reconcile(&run.id).await.unwrap();
    assert_eq!(done.run.status, RunStatus::Completed);
    assert_eq!(done.outputs.len(), 1);
    comfy.restart();

    harness
        .settle_if_lost(&stale, &CancellationToken::new())
        .await
        .unwrap();
    let stored = harness.get_run(&run.id).unwrap();
    assert_eq!(stored.status, RunStatus::Completed);
    assert!(stored.lost_reason.is_none() && stored.error.is_none());
    assert_eq!(harness.reconcile(&run.id).await.unwrap().outputs.len(), 1);
    assert!(!event_types(&harness, &run).contains(&"run_lost".to_owned()));
}

#[tokio::test]
async fn a_loss_committed_first_beats_a_stale_completion_and_records_no_outputs() {
    let (_workspace, harness, comfy, run) = setup(FAST).await;
    comfy.start(&run.prompt_id);
    harness.reconcile(&run.id).await.unwrap();
    let (other, other_comfy) = second_view(&harness);
    other_comfy.finish(&run.prompt_id);
    comfy.restart();
    assert_eq!(
        harness.reconcile(&run.id).await.unwrap().run.status,
        RunStatus::Lost
    );

    let result = other.reconcile(&run.id).await.unwrap();
    assert_eq!(result.outcome, ReconcileOutcome::Terminal);
    assert_eq!(result.run.status, RunStatus::Lost);
    assert_eq!(result.run.lost_reason, Some(LostReason::PromptAbsent));
    assert!(result.outputs.is_empty());
    assert!(!event_types(&other, &run).contains(&"run_completed".to_owned()));
}
