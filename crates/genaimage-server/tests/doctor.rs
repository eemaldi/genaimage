mod common;

use std::{
    sync::{atomic::Ordering, Arc},
    time::Duration,
};

use common::{install_workflow, ApiHarness};
use genaimage_api::{client::Client, DoctorCheck, DoctorReport, DoctorStatus};
use genaimage_core::{
    doctor::{self, DoctorOptions, CHECK_IDS},
    ChatMessage, ChatRequest, LlmRoles,
};
use genaimage_llm::{OpenAiCompatibleProvider, OpenAiCompatibleProviderOptions};
use genaimage_test_support::{FakeLlmScript, FakeLlmServer};
use serde_json::json;

const SECRET: &str = "sk-doctor-secret-4711";

fn models(vision: bool) -> serde_json::Value {
    json!({"object": "list", "data": [
        {"id": "assistant", "supports_tools": true, "supports_vision": false},
        {"id": "looker", "supports_tools": true, "supports_vision": vision},
    ]})
}

async fn llm(script: FakeLlmScript) -> (FakeLlmServer, String) {
    let server = FakeLlmServer::start(script).await;
    let url = server.base_url();
    (server, url)
}

async fn configured(url: &str, extra: &[(&str, &str)]) -> ApiHarness {
    let mut env = extra.to_vec();
    env.push(("GENAIMAGE_LLM_URL", url));
    if !extra
        .iter()
        .any(|(name, _)| *name == "GENAIMAGE_LLM_TEXT_MODEL")
    {
        env.push(("GENAIMAGE_LLM_TEXT_MODEL", "assistant"));
    }
    let api = ApiHarness::start_with_config(5, &env).await;
    install_workflow(&api);
    api
}

async fn report(api: &ApiHarness) -> DoctorReport {
    Client::with_base_url(&api.origin)
        .unwrap()
        .doctor()
        .await
        .unwrap()
}

fn check<'a>(report: &'a DoctorReport, id: &str) -> &'a DoctorCheck {
    report
        .checks
        .iter()
        .find(|check| check.id == id)
        .unwrap_or_else(|| panic!("no check {id}"))
}

fn assert_failing(report: &DoctorReport, id: &str, status: DoctorStatus, fix_names: &str) {
    let found = check(report, id);
    assert_eq!(found.status, status, "{id}: {}", found.summary);
    let fix = found.fix.as_deref().unwrap_or_default();
    assert!(
        fix.contains(fix_names),
        "{id} fix should name {fix_names}: {fix}"
    );
    assert!(!found.summary.is_empty());
}

fn direct_roles(api: &ApiHarness) -> LlmRoles {
    let config = &api.core.config().llm;
    if config.base_url.is_empty() {
        return LlmRoles::new(config, None);
    }
    let provider = OpenAiCompatibleProvider::new(OpenAiCompatibleProviderOptions {
        base_url: config.base_url.clone(),
        api_key: config.api_key.clone(),
        allowed_hosts: config.allowed_hosts.clone(),
        connect_timeout: Duration::from_secs(2),
        first_byte_timeout: Duration::from_secs(2),
        idle_timeout: Duration::from_secs(2),
        context_window: config.context_window,
    })
    .unwrap();
    LlmRoles::new(
        config,
        Some(Arc::new(provider) as Arc<dyn genaimage_core::LlmProvider>),
    )
}

fn generous() -> DoctorOptions {
    DoctorOptions {
        disk_warning_bytes: 0,
        disk_error_bytes: 0,
        ..DoctorOptions::default()
    }
}

#[tokio::test]
async fn a_healthy_setup_reports_every_check_ok_without_fixes() {
    let (_llm, url) = llm(FakeLlmScript::default().with_models_response(models(true))).await;
    let api = configured(
        &url,
        &[
            ("GENAIMAGE_LLM_VISION_MODEL", "looker"),
            ("GENAIMAGE_LLM_CONTEXT_WINDOW", "32768"),
        ],
    )
    .await;
    let options = DoctorOptions {
        first_turn: Some(ChatRequest {
            model: "assistant".into(),
            messages: vec![ChatMessage::System("Be helpful.".into())],
            tools: Vec::new(),
        }),
        ..generous()
    };
    let report = doctor::run(&api.core, &direct_roles(&api), &[], &options).await;
    let ids: Vec<&str> = report
        .checks
        .iter()
        .map(|check| check.id.as_str())
        .collect();
    assert_eq!(ids, CHECK_IDS);
    for check in &report.checks {
        assert_eq!(
            (check.status, &check.fix),
            (doctor::DoctorStatus::Ok, &None),
            "{}: {}",
            check.id,
            check.summary
        );
    }
    api.shutdown().await;
}

#[tokio::test]
async fn the_endpoint_returns_the_fixed_check_list() {
    let api = ApiHarness::start().await;
    let report = report(&api).await;
    let ids: Vec<&str> = report
        .checks
        .iter()
        .map(|check| check.id.as_str())
        .collect();
    assert_eq!(ids, CHECK_IDS);
    assert_eq!(check(&report, "server").status, DoctorStatus::Ok);
    for check in &report.checks {
        assert_eq!(
            check.fix.is_none(),
            check.status == DoctorStatus::Ok,
            "{}",
            check.id
        );
    }
    api.shutdown().await;
}

#[tokio::test]
async fn an_unreachable_comfyui_fails_reachability_and_skips_dependants() {
    let api = ApiHarness::start().await;
    api.fake.health_unavailable.store(true, Ordering::SeqCst);
    let report = report(&api).await;
    assert_failing(
        &report,
        "comfyui.reachable",
        DoctorStatus::Error,
        "comfyui.base_url",
    );
    for id in [
        "comfyui.version",
        "comfyui.object_info",
        "workflows.nodes",
        "gpu",
    ] {
        let skipped = check(&report, id);
        assert_eq!(skipped.status, DoctorStatus::Skipped, "{id}");
        assert!(
            skipped
                .fix
                .as_deref()
                .is_some_and(|fix| fix.contains("comfyui.")),
            "{id}"
        );
    }
    api.shutdown().await;
}

#[tokio::test]
async fn a_failing_object_info_is_an_error_and_workflow_nodes_are_skipped() {
    let api = ApiHarness::start().await;
    install_workflow(&api);
    api.fake
        .object_info_unavailable
        .store(true, Ordering::SeqCst);
    let report = report(&api).await;
    assert_eq!(check(&report, "comfyui.reachable").status, DoctorStatus::Ok);
    assert_failing(
        &report,
        "comfyui.object_info",
        DoctorStatus::Error,
        "ComfyUI console",
    );
    assert_eq!(
        check(&report, "workflows.nodes").status,
        DoctorStatus::Skipped
    );
    api.shutdown().await;
}

#[tokio::test]
async fn a_workflow_node_missing_from_object_info_is_listed_with_an_install_fix() {
    let api = ApiHarness::start().await;
    install_workflow(&api);
    *api.fake.missing_classes.lock().unwrap() = vec!["KSampler".into()];
    let report = report(&api).await;
    assert_failing(
        &report,
        "workflows.nodes",
        DoctorStatus::Error,
        "custom nodes",
    );
    let nodes = check(&report, "workflows.nodes");
    assert_eq!(nodes.items, ["contract-workflow: missing KSampler"]);
    assert!(nodes.summary.starts_with("1 of 1"));
    api.shutdown().await;
}

#[tokio::test]
async fn missing_nodes_in_some_workflows_are_a_warning_and_the_list_is_bounded() {
    let api = ApiHarness::start().await;
    install_workflow(&api);
    let dir = api.core.config().workflows.clone();
    let graph = (0..15)
        .map(|n| {
            (
                n.to_string(),
                json!({"class_type": format!("Absent{n:02}"), "inputs": {}}),
            )
        })
        .chain([(
            "99".to_owned(),
            json!({"class_type": "SaveImage", "inputs": {}}),
        )])
        .collect::<serde_json::Map<_, _>>();
    std::fs::write(
        dir.join("many.api.json"),
        serde_json::to_vec(&graph).unwrap(),
    )
    .unwrap();
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("contract.genaimage.json")).unwrap())
            .unwrap();
    manifest["id"] = json!("many");
    manifest["workflow"] = json!("many.api.json");
    manifest["parameters"] = json!({});
    manifest["presets"] = json!({});
    manifest["outputs"] = json!([{"node": "99", "kind": "image"}]);
    std::fs::write(
        dir.join("many.genaimage.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    let report = report(&api).await;
    assert_failing(
        &report,
        "workflows.nodes",
        DoctorStatus::Warning,
        "custom nodes",
    );
    let nodes = check(&report, "workflows.nodes");
    assert_eq!(nodes.items.len(), 1, "{:?}", nodes.items);
    assert!(
        nodes.items[0].starts_with("many: missing Absent00, ")
            && nodes.items[0].ends_with("(+5 more)")
    );
    api.shutdown().await;
}

#[tokio::test]
async fn an_unconfigured_llm_is_skipped_with_an_optional_fix() {
    let api = ApiHarness::start().await;
    let report = report(&api).await;
    for id in ["llm.reachable", "llm.text", "llm.vision"] {
        let skipped = check(&report, id);
        assert_eq!(skipped.status, DoctorStatus::Skipped, "{id}");
        assert!(
            skipped.fix.as_deref().unwrap().contains("llm.base_url"),
            "{id}"
        );
    }
    assert!(check(&report, "llm.reachable")
        .fix
        .as_deref()
        .unwrap()
        .contains("optional"));
    api.shutdown().await;
}

#[tokio::test]
async fn a_missing_llm_model_names_the_setting_and_the_available_models() {
    let (_llm, url) = llm(FakeLlmScript::default().with_models_response(models(true))).await;
    let api = configured(&url, &[("GENAIMAGE_LLM_TEXT_MODEL", "ghost")]).await;
    let report = report(&api).await;
    assert_eq!(check(&report, "llm.reachable").status, DoctorStatus::Ok);
    assert_failing(&report, "llm.text", DoctorStatus::Error, "llm.text_model");
    assert!(check(&report, "llm.text")
        .fix
        .as_deref()
        .unwrap()
        .contains("assistant"));
    assert!(check(&report, "llm.text").summary.contains("ghost"));
    api.shutdown().await;
}

#[tokio::test]
async fn a_vision_role_without_image_capability_is_an_error() {
    let (_llm, url) = llm(FakeLlmScript::default().with_models_response(models(false))).await;
    let api = configured(&url, &[("GENAIMAGE_LLM_VISION_MODEL", "looker")]).await;
    let report = report(&api).await;
    assert_eq!(check(&report, "llm.text").status, DoctorStatus::Ok);
    assert_failing(
        &report,
        "llm.vision",
        DoctorStatus::Error,
        "[llm.capabilities.\"looker\"]",
    );
    assert!(check(&report, "llm.vision")
        .fix
        .as_deref()
        .unwrap()
        .contains("llm.vision_model"));
    api.shutdown().await;
}

#[tokio::test]
async fn capabilities_are_reported_only_with_evidence() {
    let listing = json!({"object": "list", "data": [{"id": "assistant"}, {"id": "looker"}]});
    let script = FakeLlmScript::default().with_models_response(listing);
    let env = [("GENAIMAGE_LLM_VISION_MODEL", "looker")];

    let (_llm, url) = llm(script.clone()).await;
    let api = configured(&url, &env).await;
    let unknown = report(&api).await;
    assert!(
        check(&unknown, "llm.text")
            .summary
            .contains("tools: unknown, vision: unknown"),
        "{}",
        check(&unknown, "llm.text").summary
    );
    let vision = check(&unknown, "llm.vision");
    assert_eq!(vision.status, DoctorStatus::Warning, "{}", vision.summary);
    assert!(vision.summary.contains("unknown"), "{}", vision.summary);
    api.shutdown().await;

    let shown = json!({"assistant": ["completion", "tools"], "looker": ["completion", "vision"]});
    let (_llm, url) = llm(script.clone().with_ollama_show(shown)).await;
    let api = configured(&url, &env).await;
    let known = report(&api).await;
    assert!(check(&known, "llm.text")
        .summary
        .contains("tools: yes, vision: no"));
    assert!(check(&known, "llm.vision")
        .summary
        .contains("tools: no, vision: yes"));
    api.shutdown().await;

    let text_only =
        json!({"assistant": ["completion", "tools"], "looker": ["completion", "tools"]});
    let (_llm, url) = llm(script.with_ollama_show(text_only)).await;
    let api = configured(&url, &env).await;
    let report = report(&api).await;
    assert_failing(
        &report,
        "llm.vision",
        DoctorStatus::Error,
        "[llm.capabilities.\"looker\"]",
    );
    api.shutdown().await;
}

#[tokio::test]
async fn an_llm_that_fails_its_model_listing_skips_the_role_checks() {
    let (_llm, url) =
        llm(FakeLlmScript::default().with_models_error(500, "backend exploded")).await;
    let api = configured(&url, &[]).await;
    let report = report(&api).await;
    assert_failing(
        &report,
        "llm.reachable",
        DoctorStatus::Error,
        "llm.base_url",
    );
    for id in ["llm.text", "llm.vision"] {
        assert_failing(&report, id, DoctorStatus::Skipped, "llm.reachable");
    }
    api.shutdown().await;
}

#[tokio::test]
async fn a_cpu_only_comfyui_gets_a_gpu_warning() {
    let api = ApiHarness::start().await;
    *api.fake.devices.lock().unwrap() = json!([{"name": "cpu", "type": "cpu"}]);
    let report = report(&api).await;
    assert_failing(&report, "gpu", DoctorStatus::Warning, "PyTorch");
    assert!(check(&report, "gpu").summary.contains("CPU only"));
    api.shutdown().await;
}

#[tokio::test]
async fn low_disk_space_names_the_runs_directory() {
    let api = ApiHarness::start().await;
    let options = DoctorOptions {
        disk_warning_bytes: u64::MAX,
        disk_error_bytes: u64::MAX,
        ..generous()
    };
    let report = doctor::run(
        &api.core,
        &LlmRoles::new(&api.core.config().llm, None),
        &[],
        &options,
    )
    .await;
    let disk = report
        .checks
        .iter()
        .find(|check| check.id == "disk")
        .unwrap();
    assert_eq!(disk.status, doctor::DoctorStatus::Error);
    assert!(disk
        .fix
        .as_deref()
        .unwrap()
        .contains(&api.core.config().runs.display().to_string()));
    api.shutdown().await;
}

#[tokio::test]
async fn pending_settings_are_a_config_warning_naming_the_keys() {
    let api = ApiHarness::start().await;
    let restart = ["comfyui.base_url".to_owned()];
    let report = doctor::run(
        &api.core,
        &LlmRoles::new(&api.core.config().llm, None),
        &restart,
        &generous(),
    )
    .await;
    let config = report
        .checks
        .iter()
        .find(|check| check.id == "config")
        .unwrap();
    assert_eq!(config.status, doctor::DoctorStatus::Warning);
    assert!(config.fix.as_deref().unwrap().contains("comfyui.base_url"));
    api.shutdown().await;
}

#[tokio::test]
async fn the_llm_key_never_appears_in_the_report_even_if_the_provider_echoes_it() {
    let echo = format!("invalid api key {SECRET}");
    let (_llm, url) = llm(FakeLlmScript::default().with_models_error(401, echo)).await;
    let api = configured(&url, &[("GENAIMAGE_LLM_API_KEY", SECRET)]).await;
    let report = report(&api).await;
    assert_eq!(check(&report, "llm.reachable").status, DoctorStatus::Error);
    let rendered = serde_json::to_string(&report).unwrap();
    assert!(!rendered.contains(SECRET), "{rendered}");
    let direct = doctor::run(&api.core, &direct_roles(&api), &[], &generous()).await;
    assert!(
        !format!("{direct:?}").contains(SECRET)
            && !serde_json::to_string(&direct).unwrap().contains(SECRET)
    );
    api.shutdown().await;
}

async fn bounded<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(20), future)
        .await
        .expect("the doctor must finish within its deadlines")
}

fn quick() -> DoctorOptions {
    DoctorOptions {
        comfyui_deadline: Duration::from_millis(300),
        object_info_deadline: Duration::from_millis(300),
        llm_deadline: Duration::from_millis(300),
        ..generous()
    }
}

async fn run_direct(api: &ApiHarness, options: &DoctorOptions) -> DoctorReport {
    let report = bounded(doctor::run(&api.core, &direct_roles(api), &[], options)).await;
    DoctorReport {
        checks: report
            .checks
            .into_iter()
            .map(|check| DoctorCheck {
                id: check.id,
                status: match check.status {
                    doctor::DoctorStatus::Ok => DoctorStatus::Ok,
                    doctor::DoctorStatus::Warning => DoctorStatus::Warning,
                    doctor::DoctorStatus::Error => DoctorStatus::Error,
                    doctor::DoctorStatus::Skipped => DoctorStatus::Skipped,
                },
                summary: check.summary,
                items: check.items,
                fix: check.fix,
            })
            .collect(),
    }
}

#[tokio::test]
async fn a_hanging_comfyui_health_probe_is_an_error_not_a_hang() {
    let api = ApiHarness::start().await;
    api.fake.health_hangs.store(true, Ordering::SeqCst);
    let report = run_direct(&api, &quick()).await;
    assert_failing(
        &report,
        "comfyui.reachable",
        DoctorStatus::Error,
        "comfyui.base_url",
    );
    assert!(check(&report, "comfyui.reachable")
        .summary
        .contains("did not answer within"));
    api.shutdown().await;
}

#[tokio::test]
async fn a_hanging_object_info_is_an_error_and_skips_workflow_nodes() {
    let api = ApiHarness::start().await;
    install_workflow(&api);
    api.fake.object_info_hangs.store(true, Ordering::SeqCst);
    let report = run_direct(&api, &quick()).await;
    assert_failing(
        &report,
        "comfyui.object_info",
        DoctorStatus::Error,
        "run `genaimage doctor` again",
    );
    assert_eq!(
        check(&report, "workflows.nodes").status,
        DoctorStatus::Skipped
    );
    api.shutdown().await;
}

#[tokio::test]
async fn a_hanging_llm_is_an_unreachable_error_with_skipped_roles() {
    let script = FakeLlmScript::default()
        .with_models_response(models(true))
        .with_models_response_delay(Duration::from_secs(30));
    let (_llm, url) = llm(script).await;
    let api = configured(&url, &[]).await;
    let report = run_direct(&api, &quick()).await;
    assert_failing(
        &report,
        "llm.reachable",
        DoctorStatus::Error,
        "llm.base_url",
    );
    assert!(check(&report, "llm.reachable")
        .summary
        .contains("did not answer within"));
    assert_eq!(check(&report, "llm.text").status, DoctorStatus::Skipped);
    api.shutdown().await;
}

#[test]
fn workflow_discovery_past_its_deadline_is_an_error_with_a_fix() {
    tokio::runtime::Builder::new_multi_thread()
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let api = ApiHarness::start().await;
            install_workflow(&api);
            // Occupy the only blocking thread so discovery cannot start in time.
            let busy = tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_secs(1)));
            let options = DoctorOptions {
                workflow_deadline: Duration::from_millis(300),
                ..quick()
            };
            let report = run_direct(&api, &options).await;
            busy.await.unwrap();
            assert_failing(
                &report,
                "workflows.nodes",
                DoctorStatus::Error,
                "paths.workflows",
            );
            assert!(check(&report, "workflows.nodes")
                .summary
                .contains("did not finish"));
            api.shutdown().await;
        });
}

#[tokio::test]
async fn a_service_that_is_not_comfyui_is_not_reported_as_reachable() {
    let api = ApiHarness::start().await;
    *api.fake.health_override.lock().unwrap() = Some(json!({"status": "welcome"}));
    let report = report(&api).await;
    assert_failing(
        &report,
        "comfyui.reachable",
        DoctorStatus::Warning,
        "comfyui.base_url",
    );
    assert!(check(&report, "comfyui.reachable")
        .summary
        .contains("not ComfyUI"));
    for id in [
        "comfyui.version",
        "comfyui.object_info",
        "workflows.nodes",
        "gpu",
    ] {
        assert_eq!(check(&report, id).status, DoctorStatus::Skipped, "{id}");
    }
    assert_eq!(check(&report, "ports").status, DoctorStatus::Warning);
    api.shutdown().await;
}

#[tokio::test]
async fn an_empty_object_info_is_an_error() {
    let api = ApiHarness::start().await;
    install_workflow(&api);
    *api.fake.object_info_override.lock().unwrap() = Some(json!({}));
    let report = report(&api).await;
    assert_failing(
        &report,
        "comfyui.object_info",
        DoctorStatus::Error,
        "restart it",
    );
    assert_eq!(
        check(&report, "workflows.nodes").status,
        DoctorStatus::Skipped
    );
    api.shutdown().await;
}

#[tokio::test]
async fn versions_the_strict_gate_rejects_are_a_warning() {
    for version in ["0.3.57.1", "0.3.60rc1", "0.3.56"] {
        let api = ApiHarness::start().await;
        *api.fake.comfyui_version.lock().unwrap() = Some(version.into());
        let report = report(&api).await;
        assert_failing(&report, "comfyui.version", DoctorStatus::Warning, "0.3.57");
        api.shutdown().await;
    }
}

#[tokio::test]
async fn two_services_on_one_address_are_a_ports_error() {
    let api = ApiHarness::start().await;
    let mut llm_config = api.core.config().llm.clone();
    llm_config.base_url = api.core.config().comfyui.base_url.clone();
    let roles = LlmRoles::new(&llm_config, None);
    let report = bounded(doctor::run(&api.core, &roles, &[], &quick())).await;
    let ports = report
        .checks
        .iter()
        .find(|check| check.id == "ports")
        .unwrap();
    assert_eq!(ports.status, doctor::DoctorStatus::Error);
    assert!(ports.items[0].contains("ComfyUI") && ports.items[0].contains("LLM"));
    assert!(ports.fix.as_deref().unwrap().contains("comfyui.base_url"));
    api.shutdown().await;
}

#[tokio::test]
async fn unloadable_workflows_are_counted_never_silently_dropped() {
    let api = ApiHarness::start().await;
    install_workflow(&api);
    let dir = api.core.config().workflows.clone();
    std::fs::write(dir.join("array.api.json"), "[]").unwrap();
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("contract.genaimage.json")).unwrap())
            .unwrap();
    manifest["id"] = json!("array");
    manifest["workflow"] = json!("array.api.json");
    std::fs::write(
        dir.join("array.genaimage.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    std::fs::write(dir.join("garbage.genaimage.json"), "{not json").unwrap();
    let report = report(&api).await;
    let nodes = check(&report, "workflows.nodes");
    assert_eq!(nodes.status, DoctorStatus::Warning, "{}", nodes.summary);
    assert!(
        nodes.summary.contains("could not be checked"),
        "{}",
        nodes.summary
    );
    assert!(!nodes.summary.starts_with("All"));
    assert!(nodes.fix.is_some());
    assert!(
        nodes.items.iter().any(|item| item.contains("garbage"))
            && nodes.items.iter().any(|item| item.contains("array")),
        "{:?}",
        nodes.items
    );
    api.shutdown().await;
}

#[tokio::test]
async fn event_sink_failures_surface_in_the_endpoint_report() {
    let api = ApiHarness::start().await;
    assert_eq!(
        check(&report(&api).await, "event_sinks").status,
        DoctorStatus::Ok
    );
    let status = genaimage_core::sinks::SinkStatus::new("hook", "webhook");
    api.core
        .events()
        .sink_statuses()
        .register(std::sync::Arc::clone(&status));
    assert_eq!(
        check(&report(&api).await, "event_sinks").status,
        DoctorStatus::Ok
    );
    status.record_dead_letter();
    let warning = report(&api).await;
    let warning = check(&warning, "event_sinks");
    assert_eq!(warning.status, DoctorStatus::Warning);
    assert!(warning.items[0].contains("dead-lettered 1"));
    for _ in 0..genaimage_core::sinks::FAILING_THRESHOLD {
        status.record_failure("HTTP 503 Service Unavailable");
    }
    let report = report(&api).await;
    let failing = check(&report, "event_sinks");
    assert_eq!(failing.status, DoctorStatus::Error);
    assert!(failing.items[0].contains("HTTP 503"));
    assert!(failing.fix.is_some());
    api.shutdown().await;
}

const SETTINGS_TEST: &str = "/api/v1/settings/test?service=llm";

async fn settled_health(api: &ApiHarness) -> genaimage_api::HealthResponse {
    for _ in 0..40 {
        let health: genaimage_api::HealthResponse = api.get_json("/api/v1/health").await;
        let waiting = health.llm_vision.as_ref().is_some_and(|role| {
            role.reason
                .as_deref()
                .is_some_and(|reason| reason.starts_with("Waiting"))
        });
        if !waiting {
            return health;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the LLM probe never settled");
}

async fn reported(
    shown: serde_json::Value,
    vision_model: &str,
) -> (
    genaimage_api::SettingsTestResponse,
    genaimage_api::HealthResponse,
    DoctorReport,
) {
    let listing = json!({"object": "list", "data": [{"id": "assistant"}, {"id": vision_model}]});
    let script = FakeLlmScript::default()
        .with_models_response(listing)
        .with_ollama_show(shown);
    let (_llm, url) = llm(script).await;
    let api = configured(&url, &[("GENAIMAGE_LLM_VISION_MODEL", vision_model)]).await;
    let models: genaimage_api::SettingsTestResponse = api
        .post_json(SETTINGS_TEST, &json!({"llm.base_url": url}))
        .await;
    let health = settled_health(&api).await;
    let doctor = report(&api).await;
    api.shutdown().await;
    (models, health, doctor)
}

#[tokio::test]
async fn a_model_reported_without_vision_is_no_in_models_health_and_doctor() {
    let shown = json!({"assistant": ["completion", "tools"], "text-only": ["completion", "tools"]});
    let (models, health, doctor) = reported(shown, "text-only").await;
    let model = models
        .llm_models
        .iter()
        .find(|m| m.id == "text-only")
        .unwrap();
    assert_eq!(
        (model.supports_tools, model.supports_vision),
        (Some(true), Some(false))
    );
    let vision = health.llm_vision.unwrap();
    assert_eq!(vision.status, genaimage_api::HealthStatus::Unavailable);
    assert!(vision
        .reason
        .unwrap()
        .contains("lacks the required vision capability"));
    let check = check(&doctor, "llm.vision");
    assert_eq!(check.status, DoctorStatus::Error, "{}", check.summary);
    assert!(
        check.summary.contains("image input support"),
        "{}",
        check.summary
    );
}

#[tokio::test]
async fn a_model_with_no_reported_capabilities_is_unknown_in_models_health_and_doctor() {
    let shown = json!({"assistant": ["completion", "tools"]});
    let (models, health, doctor) = reported(shown, "mystery").await;
    let model = models
        .llm_models
        .iter()
        .find(|m| m.id == "mystery")
        .unwrap();
    assert_eq!((model.supports_tools, model.supports_vision), (None, None));
    let vision = health.llm_vision.unwrap();
    assert_eq!(vision.status, genaimage_api::HealthStatus::Unknown);
    assert_eq!(health.llm, genaimage_api::HealthStatus::Ok);
    assert_eq!(
        health.llm_text.unwrap().status,
        genaimage_api::HealthStatus::Ok
    );
    assert!(vision.reason.unwrap().contains("unknown"));
    let check = check(&doctor, "llm.vision");
    assert_eq!(check.status, DoctorStatus::Warning, "{}", check.summary);
    assert!(check.summary.contains("unknown"), "{}", check.summary);
}

#[tokio::test]
async fn only_the_configured_models_are_asked_for_their_details() {
    let listing = json!({"object": "list", "data": [
        {"id": "assistant"}, {"id": "looker"}, {"id": "other-1"}, {"id": "other-2"}
    ]});
    let shown = json!({"assistant": ["completion", "tools"], "looker": ["completion", "vision"],
        "other-1": ["completion", "vision"], "other-2": ["completion"]});
    let script = FakeLlmScript::default()
        .with_models_response(listing)
        .with_ollama_show(shown);
    let (llm, url) = llm(script).await;
    let api = configured(&url, &[("GENAIMAGE_LLM_VISION_MODEL", "looker")]).await;
    let probe: genaimage_api::SettingsTestResponse = api
        .post_json(SETTINGS_TEST, &json!({"llm.base_url": url}))
        .await;
    let _ = settled_health(&api).await;
    let mut asked = llm.show_requests();
    asked.sort();
    asked.dedup();
    assert_eq!(asked, ["assistant", "looker"]);
    let other = probe.llm_models.iter().find(|m| m.id == "other-1").unwrap();
    assert_eq!((other.supports_tools, other.supports_vision), (None, None));
    api.shutdown().await;
}
