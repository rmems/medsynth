mod common;

use std::collections::BTreeSet;
use std::path::Path;

use common::{TempDir, plan_paths, read_json, workspace_root};
use medsynth_generate::Lane;
use medsynth_generate::batch::{ExecuteOptions, LaneFilter, execute, load_plan};
use medsynth_generate::format::Format;
use medsynth_generate::hash::sha256_str;
use medsynth_generate::teacher::{
    PreparedTeacher, RecordedTeacherClient, TeacherClient, TeacherError, TeacherPinRegistry,
};
use serde_json::{Value, json};

fn fixture_path(name: &str) -> std::path::PathBuf {
    workspace_root()
        .join("crates/medsynth-generate/tests/fixtures/teacher")
        .join(name)
}

fn fixture_for_prompt(user: &str) -> &'static str {
    if user.contains("- format: case_vignette") {
        "vignette_response.json"
    } else if user.contains("- format: tutoring_example") {
        "tutoring_response.json"
    } else {
        "mcq_response.json"
    }
}

fn write_session_sidecars(dir: &Path, key: &str, response: &str) {
    let response_hash = sha256_str(response);
    let session = serde_json::to_string_pretty(&json!({
        "run_id": format!("test-run-{key}"),
        "session_id": format!("test-session-{key}"),
        "task_id": "teacher-pilot-test",
        "raw_trace_id": format!("test-trace-{key}"),
        "completed": true,
        "partial": false,
        "messages": [
            {"role": "user", "content": "teacher request"},
            {"role": "assistant", "content": "teacher response"}
        ]
    }))
    .unwrap();
    std::fs::write(dir.join(format!("{key}.session.json")), &session).unwrap();
    std::fs::write(
        dir.join(format!("{key}.session.txt")),
        format!("{response_hash} {}", sha256_str(&session)),
    )
    .unwrap();
}

/// Convert every emitted request into a fixture fulfillment with the same raw
/// response/session file contract the external Hermes harness must satisfy.
fn fulfill_requests(dir: &Path, endpoints: Option<&[Value]>, sidecar: Option<&str>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some(key) = name.strip_suffix(".request.json") else {
            continue;
        };
        let request = read_json(&path);
        let user = request["messages"][1]["content"].as_str().unwrap();
        assert_eq!(request["provider"]["only"], json!(["deepseek"]));
        assert_eq!(request["provider"]["allow_fallbacks"], json!(false));
        let mut response = read_json(&fixture_path(fixture_for_prompt(user)));
        // Generic vendor fields must not mask the selected OpenRouter endpoint
        // or stand in for missing OpenRouter provenance.
        response["routing"] = json!({"vendor_used": "DeepSeek"});
        if let Some(endpoints) = endpoints {
            response["openrouter_metadata"] = json!({"endpoints": {"available": endpoints}});
        }
        let response_text = serde_json::to_string_pretty(&response).unwrap();
        std::fs::write(dir.join(format!("{key}.response.json")), &response_text).unwrap();
        if let Some(vendor) = sidecar {
            std::fs::write(
                dir.join(format!("{key}.vendor.txt")),
                format!("{} {vendor}", sha256_str(&response_text)),
            )
            .unwrap();
        }
        write_session_sidecars(dir, key, &response_text);
    }
}

fn count_requests(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".request.json")
        })
        .count()
}

#[test]
fn recorded_teacher_replay_produces_schema_valid_drafts_across_all_formats() {
    let config_path = workspace_root().join("drafts/deepseek-pilot/config.json");
    let plan = load_plan(&plan_paths(&config_path), None).unwrap();
    let fulfillment = TempDir::new("teacher-pilot-fulfillment");
    let fulfillment_path = fulfillment.path().to_path_buf();
    let factory = move |_: &PreparedTeacher| -> Result<Box<dyn TeacherClient>, TeacherError> {
        Ok(Box::new(RecordedTeacherClient::new(
            fulfillment_path.clone(),
        )?))
    };
    let options = ExecuteOptions {
        lane_filter: LaneFilter::All,
        teacher_client_factory: &factory,
    };

    let first = execute(&plan, &options).unwrap();
    assert!(first.lane_error.is_some());
    assert_eq!(count_requests(fulfillment.path()), 6);

    fulfill_requests(
        fulfillment.path(),
        Some(&[
            json!({"provider": "Wafer", "selected": false}),
            json!({"provider": "DeepSeek", "selected": true}),
        ]),
        None,
    );
    let output = execute(&plan, &options).unwrap();
    assert_eq!(
        (
            output.lane_error.is_some(),
            output.records.len(),
            output.manifest.rights_envelopes.len(),
            output.manifest.dropped_by_self_validation,
            output.manifest.dropped_by_generation,
        ),
        (false, 6, 6, 0, 0)
    );
    assert!(
        output
            .manifest
            .rights_envelopes
            .iter()
            .all(|envelope| envelope.serving_vendor == "DeepSeek")
    );
    let formats: BTreeSet<_> = output
        .records
        .iter()
        .map(|record| record.record.format().slug())
        .collect();
    let all_unverified = output.records.iter().all(|record| {
        record.record.verification_status() == medsynth_schema::VerificationStatus::Unverified
    });
    assert_eq!(
        (formats, all_unverified),
        (
            BTreeSet::from(["case_vignette", "mcq", "tutoring_example"]),
            true
        )
    );
}

enum ProviderRejection {
    MissingMetadata,
    PinMismatch,
    MultipleSelections,
    MissingSelectedProvider,
}

impl ProviderRejection {
    fn expected_diagnostic(self) -> (&'static str, &'static str) {
        match self {
            Self::MissingMetadata => ("rights_envelope", "lacks routing vendor metadata"),
            Self::PinMismatch => ("rights_envelope", "does not match pinned provider"),
            Self::MultipleSelections => ("teacher_response", "multiple selected endpoints"),
            Self::MissingSelectedProvider => (
                "teacher_response",
                "selected OpenRouter endpoint lacks a provider",
            ),
        }
    }
}

fn assert_provider_drop(
    endpoints: Option<&[Value]>,
    sidecar: Option<&str>,
    rejection: ProviderRejection,
) {
    let config_path = workspace_root().join("drafts/deepseek-pilot/config.json");
    let plan = load_plan(&plan_paths(&config_path), None).unwrap();
    let fulfillment = TempDir::new("teacher-pilot-rejected-provider");
    let factory = |_: &PreparedTeacher| -> Result<Box<dyn TeacherClient>, TeacherError> {
        Ok(Box::new(RecordedTeacherClient::new(
            fulfillment.path().to_path_buf(),
        )?))
    };
    let options = ExecuteOptions {
        lane_filter: LaneFilter::All,
        teacher_client_factory: &factory,
    };
    assert!(execute(&plan, &options).unwrap().lane_error.is_some());
    fulfill_requests(fulfillment.path(), endpoints, sidecar);
    let output = execute(&plan, &options).unwrap();
    assert_eq!(
        (
            output.lane_error.is_some(),
            output.records.len(),
            output.manifest.rights_envelopes.len(),
            output.manifest.dropped.len()
        ),
        (false, 0, 0, 6),
        "{endpoints:?}"
    );
    let (stage, reason) = rejection.expected_diagnostic();
    for drop in &output.manifest.dropped {
        assert_eq!(drop.stage, stage, "{endpoints:?}");
        assert!(
            drop.reasons.iter().any(|message| message.contains(reason)),
            "{endpoints:?}: {:?}",
            drop.reasons
        );
    }
}

#[test]
fn recorded_teacher_drops_wrong_or_missing_openrouter_provider() {
    assert_provider_drop(None, None, ProviderRejection::MissingMetadata);
    assert_provider_drop(
        Some(&[json!({"provider": "Wafer", "selected": true})]),
        Some("deepseek"),
        ProviderRejection::PinMismatch,
    );
}

#[test]
fn recorded_teacher_rejects_multiple_selected_openrouter_endpoints_in_both_orders() {
    for providers in [["DeepSeek", "Wafer"], ["Wafer", "DeepSeek"]] {
        let endpoints = providers.map(|provider| json!({"provider": provider, "selected": true}));
        assert_provider_drop(
            Some(&endpoints),
            Some("deepseek"),
            ProviderRejection::MultipleSelections,
        );
    }
}

#[test]
fn recorded_teacher_rejects_selected_openrouter_endpoint_without_provider() {
    for endpoint in [
        json!({"selected": true}),
        json!({"provider": "  ", "selected": true}),
    ] {
        assert_provider_drop(
            Some(&[endpoint]),
            Some("deepseek"),
            ProviderRejection::MissingSelectedProvider,
        );
    }
}

const DISPLAY_NAME: &str = "Fictional Serving Provider";

fn multiword_provider_paths(registry: &TempDir) -> medsynth_generate::batch::PlanPaths {
    let mut paths = plan_paths(&workspace_root().join("drafts/deepseek-pilot/config.json"));
    let teacher_docs = std::fs::read_to_string(&paths.teachers).unwrap();
    paths.teachers = registry.path().join("teachers.md");
    std::fs::write(
        &paths.teachers,
        teacher_docs.replace(
            "serving_provider_name:** `DeepSeek`",
            &format!("serving_provider_name:** `{DISPLAY_NAME}`"),
        ),
    )
    .unwrap();
    paths
}

#[test]
fn recorded_teacher_uses_bound_sidecar_without_a_selected_endpoint() {
    let registry = TempDir::new("teacher-pilot-multiword-pin");
    let paths = multiword_provider_paths(&registry);
    let plan = load_plan(&paths, None).unwrap();
    let fulfillment = TempDir::new("teacher-pilot-bound-sidecar");
    let factory = |_: &PreparedTeacher| -> Result<Box<dyn TeacherClient>, TeacherError> {
        Ok(Box::new(RecordedTeacherClient::new(
            fulfillment.path().to_path_buf(),
        )?))
    };
    let options = ExecuteOptions {
        lane_filter: LaneFilter::All,
        teacher_client_factory: &factory,
    };
    assert!(execute(&plan, &options).unwrap().lane_error.is_some());
    for vendor in [DISPLAY_NAME, "deepseek"] {
        fulfill_requests(
            fulfillment.path(),
            Some(&[json!({"provider": "Wafer", "selected": false})]),
            Some(vendor),
        );
        let output = execute(&plan, &options).unwrap();
        assert_eq!(
            (
                output.lane_error.is_some(),
                output.records.len(),
                output.manifest.rights_envelopes.len()
            ),
            (false, 6, 6)
        );
        assert!(
            output
                .manifest
                .rights_envelopes
                .iter()
                .all(|envelope| envelope.serving_vendor == vendor)
        );
    }

    fulfill_requests(
        fulfillment.path(),
        Some(&[json!({"provider": "Wafer", "selected": true})]),
        Some(DISPLAY_NAME),
    );
    let output = execute(&plan, &options).unwrap();
    assert_eq!(
        (
            output.records.len(),
            output.manifest.rights_envelopes.len(),
            output.manifest.dropped.len()
        ),
        (0, 0, 6)
    );
    assert!(output.manifest.dropped.iter().all(|drop| {
        drop.stage == "rights_envelope"
            && drop
                .reasons
                .iter()
                .any(|reason| reason.contains("does not match pinned provider"))
    }));
}

#[test]
fn openrouter_provider_fields_are_required_and_hashed() {
    let path = workspace_root().join("docs/teachers.md");
    let registry = TeacherPinRegistry::load(&path).unwrap();
    let pin = registry
        .ensure_teacher("deepseek-v4.1-flash-openrouter")
        .unwrap();
    assert_eq!(pin.serving_provider_slug, "deepseek");
    assert_eq!(pin.serving_provider_name, "DeepSeek");
    assert_eq!(pin.entry_sha256, sha256_str(&pin.entry_text));

    let text = std::fs::read_to_string(path).unwrap();
    let fixture = TempDir::new("teacher-pins-without-provider");
    let fixture_path = fixture.path().join("teachers.md");
    for field in ["serving_provider_slug", "serving_provider_name"] {
        let incomplete = text
            .lines()
            .filter(|line| !line.contains(&format!("**{field}:**")))
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(&fixture_path, incomplete).unwrap();
        let registry = TeacherPinRegistry::load(&fixture_path).unwrap();
        assert_ne!(
            registry.get(&pin.pin_id).unwrap().entry_sha256,
            pin.entry_sha256
        );
        assert!(matches!(
            registry.ensure_teacher(&pin.pin_id),
            Err(TeacherError::IncompletePin { missing, .. }) if missing == [field]
        ));
    }
}

#[test]
fn deepseek_pilot_config_is_valid_and_covers_all_formats() {
    let root = workspace_root();
    let plan = load_plan(
        &plan_paths(&root.join("drafts/deepseek-pilot/config.json")),
        None,
    )
    .unwrap();
    let formats: BTreeSet<_> = plan.config.cells.iter().map(|cell| cell.format).collect();
    assert_eq!(
        formats,
        BTreeSet::from([Format::Mcq, Format::CaseVignette, Format::TutoringExample,])
    );
    assert!(
        plan.config
            .cells
            .iter()
            .all(|cell| cell.lane == Lane::Teacher && cell.count == 2)
    );
    assert_eq!(
        plan.config.teacher.as_ref().unwrap().pin_id,
        "deepseek-v4.1-flash-openrouter"
    );
}
