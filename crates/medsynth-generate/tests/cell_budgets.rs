//! Offline request identity and completion limits, using fictional tiles only.
mod common;

use std::fs;
use std::path::Path;

use common::{TempDir, plan_paths, read_json, write_config};
use medsynth_generate::batch::{
    BatchOutput, ExecuteOptions, LaneFilter, PlanPaths, execute, load_plan,
};
use medsynth_generate::hash::sha256_hex;
use medsynth_generate::teacher::{
    BuiltPrompt, PreparedTeacher, RecordedTeacherClient, TeacherClient, TeacherError, build_prompt,
    completion_tokens,
};
use serde_json::{Value, json};

fn config() -> Value {
    json!({
        "seed": 2638,
        "teacher": {"pin_id": "nemotron-3-ultra", "max_output_tokens": 1200},
        "cells": [{
            "domain": "cpf", "subdomain": "transmission", "format": "tutoring_example",
            "tier": "foundation", "count": 1, "lane": "teacher"
        }]
    })
}

fn toy_paths(dir: &TempDir, config: &Value) -> PlanPaths {
    let mut paths = plan_paths(&write_config(dir, config));
    paths.gold = dir.path().join("empty-gold");
    paths.sources = dir.path().join("sources.json");
    let sources = json!({"registry_version":"toy", "sources":[{
        "source_id":"tile-guide", "status":"current", "coverage":["transmission"],
        "title": "Fictional Tile Guide", "edition": "1st", "year": 2026,
        "locator_convention":{
            "format":"ch<N>:<section-slug> or p.<page>", "examples":["section-1"]
        }
    }]});
    fs::write(&paths.sources, sources.to_string()).unwrap();
    let evidence = dir.path().join("evidence.json");
    common::write_test_evidence(
        &evidence,
        &paths.sources,
        &[("ev-transmission", "tile-guide", "p.12", &["transmission"])],
    );
    paths.evidence = Some(evidence);
    paths
}

fn run(dir: &TempDir, config: &Value) -> BatchOutput {
    let mut paths = toy_paths(dir, config);
    paths.teachers =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/teacher/budget-pin.md");
    let plan = load_plan(&paths, None).unwrap();
    let factory = |_: &PreparedTeacher| -> Result<Box<dyn TeacherClient>, TeacherError> {
        Ok(Box::new(RecordedTeacherClient::new(dir.path().to_owned())?))
    };
    execute(
        &plan,
        &ExecuteOptions {
            lane_filter: LaneFilter::All,
            teacher_client_factory: &factory,
        },
    )
    .unwrap()
}

fn requests(dir: &Path) -> Vec<String> {
    let mut keys = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        if let Some(key) = name.strip_suffix(".request.json") {
            assert_eq!(key, sha256_hex(&fs::read(&path).unwrap()));
            keys.push(key.to_owned());
        }
    }
    keys.sort();
    keys
}

#[test]
fn public_prompt_keeps_its_original_fields_with_an_override() {
    let mut batch = config();
    batch["cells"][0]["max_output_tokens"] = json!(3072);
    let parsed: medsynth_generate::RunConfig = serde_json::from_value(batch).unwrap();
    let teacher = parsed.teacher.unwrap();
    let BuiltPrompt {
        system,
        user,
        prompt_version,
        token_count,
    } = build_prompt(&parsed.cells[0], &[], &[], &teacher).unwrap();
    assert!(user.contains("Output token budget: 3072."));
    assert_eq!(prompt_version, teacher.prompt_version);
    assert_eq!(
        token_count,
        completion_tokens(&system) + completion_tokens(&user)
    );
}

#[test]
fn inherited_request_matches_original_bytes() {
    let dir = TempDir::new("inherited");
    let output = run(&dir, &config());
    // Captured on 502bdf7 before adding per-cell budgets.
    assert_eq!(
        requests(dir.path()),
        ["601813688f185f49fb1a50f6c121ce63f95f6c21272927ba81bca317c4bb88c2"]
    );
    assert_eq!(
        output.manifest.config_sha256,
        "7ca680f388fc63cb862f639d7fce78fd81a6ce483ab335dfa8f934766f0c8b91"
    );
    let manifest = serde_json::to_value(output.manifest).unwrap();
    assert_eq!(manifest["cells"][0]["max_output_tokens"], 1200);
    assert_eq!(manifest["cells"][0]["max_output_tokens_source"], "teacher");
    assert!(
        manifest["config"]["cells"][0]
            .get("max_output_tokens")
            .is_none()
    );
}

fn tile_content() -> String {
    json!({
        "learner_prompt": {"text":"Which tile was sent first?"},
        "tutor_response": {
            "style":"explanatory", "text":"The amber tile was first in the sequence.",
            "anchors":[{"source_id":"tile-guide", "locator":"section-1"}]
        }
    })
    .to_string()
}

fn record(dir: &TempDir, key: &str, content: &str) {
    let response = json!({"choices":[{"message":{"content":content}}]});
    fs::write(
        dir.path().join(format!("{key}.response.json")),
        response.to_string(),
    )
    .unwrap();
}

#[test]
fn mixed_cells_replay_at_the_limit_and_drop_only_over_budget_content() {
    let dir = TempDir::new("mixed");
    let content = tile_content();
    let tokens = completion_tokens(&content);
    let mut batch = config();
    batch["teacher"]["max_output_tokens"] = json!(tokens - 1);
    let mut second = batch["cells"][0].clone();
    second["tier"] = json!("application");
    second["max_output_tokens"] = json!(tokens);
    batch["cells"].as_array_mut().unwrap().push(second);
    run(&dir, &batch);
    let keys = requests(dir.path());
    assert_eq!(keys.len(), 2);
    for key in keys {
        let request = read_json(&dir.path().join(format!("{key}.request.json")));
        let prompt = request["messages"][1]["content"].as_str().unwrap();
        let limit = if prompt.contains("- tier: foundation") {
            tokens - 1
        } else {
            tokens
        };
        assert_eq!(request["max_tokens"], limit);
        assert!(prompt.contains(&format!("Output token budget: {limit}.")));
        record(&dir, &key, &content);
    }
    let output = run(&dir, &batch);
    assert!(output.lane_error.is_none());
    assert_eq!(
        output.manifest.cells[1].produced, 1,
        "{:?}",
        output.manifest.dropped
    );
    assert_eq!(output.manifest.dropped.len(), 1);
    let drop = &output.manifest.dropped[0];
    assert_eq!(drop.tier, "foundation");
    assert_eq!(drop.stage, "teacher_budget");
    let cells = serde_json::to_value(&output.manifest.cells).unwrap();
    assert_eq!(cells[0]["max_output_tokens"], tokens - 1);
    assert_eq!(cells[0]["max_output_tokens_source"], "teacher");
    assert_eq!(cells[1]["max_output_tokens"], tokens);
    assert_eq!(cells[1]["max_output_tokens_source"], "cell");
    let replay = run(&dir, &batch);
    assert_eq!(
        output.manifest.to_json_string().unwrap(),
        replay.manifest.to_json_string().unwrap()
    );
    assert_eq!(output.records[0].raw, replay.records[0].raw);
}

#[test]
fn changed_limit_requires_fresh_fulfillment_even_for_a_smaller_override() {
    let dir = TempDir::new("fresh");
    let mut batch = config();
    let original = run(&dir, &batch);
    let key = requests(dir.path()).pop().unwrap();
    record(&dir, &key, &tile_content());
    batch["cells"][0]["max_output_tokens"] = json!(1200);
    let same = run(&dir, &batch);
    // Explicit provenance changes the batch identity even when request bytes agree.
    assert_ne!(original.manifest.batch_id, same.manifest.batch_id);
    assert_eq!(same.records.len(), 1);
    assert_eq!(requests(dir.path()), std::slice::from_ref(&key));
    assert_eq!(
        serde_json::to_value(&same.manifest.cells).unwrap()[0]["max_output_tokens_source"],
        "cell"
    );

    batch["cells"][0]["max_output_tokens"] = json!(1);
    let changed = run(&dir, &batch);
    assert_ne!(original.manifest.batch_id, changed.manifest.batch_id);
    assert_eq!(changed.manifest.dropped[0].stage, "teacher_transport");
    let keys = requests(dir.path());
    assert_eq!(keys.len(), 2);
    let fresh = keys.iter().find(|other| **other != key).unwrap();
    record(&dir, fresh, &tile_content());
    assert_eq!(
        run(&dir, &batch).manifest.dropped[0].stage,
        "teacher_budget"
    );
}

#[test]
fn inherited_legacy_limits_are_not_cell_overrides() {
    let dir = TempDir::new("legacy");
    let mut batch = config();
    batch["teacher"]["max_output_tokens"] = json!(5000);
    let output = run(&dir, &batch);
    let key = requests(dir.path()).pop().unwrap();
    let request = read_json(&dir.path().join(format!("{key}.request.json")));
    assert_eq!(request["max_tokens"], 5000);
    let cells = serde_json::to_value(&output.manifest.cells).unwrap();
    assert_eq!(cells[0]["max_output_tokens"], 5000);
    assert_eq!(cells[0]["max_output_tokens_source"], "teacher");
}

#[test]
fn cell_override_bounds_and_invalid_types() {
    let matrix =
        medsynth_generate::CoverageMatrix::load(&common::workspace_root().join("docs/taxonomy.md"))
            .unwrap();
    let mut batch = config();
    for limit in [1, 3072, 4096, 0, 4097] {
        batch["cells"][0]["max_output_tokens"] = json!(limit);
        let parsed: medsynth_generate::RunConfig = serde_json::from_value(batch.clone()).unwrap();
        assert_eq!(
            parsed.validate_against(&matrix).is_ok(),
            (1..=4096).contains(&limit)
        );
    }
    for invalid in [
        json!(null),
        json!(-1),
        json!(0.5),
        json!("3072"),
        json!(4294967296_u64),
    ] {
        batch["cells"][0]["max_output_tokens"] = invalid;
        assert!(serde_json::from_value::<medsynth_generate::RunConfig>(batch.clone()).is_err());
    }
}

#[test]
fn shared_smoke_pack_rejects_an_override_instead_of_ignoring_it() {
    let dir = TempDir::new("shared-limit");
    let mut batch =
        read_json(&common::workspace_root().join("drafts/hyperagent-smoke/config.json"));
    // Keep the six-task layout, using only the fictional tile source.
    for cell in batch["cells"].as_array_mut().unwrap() {
        cell["domain"] = json!("cpf");
        cell["subdomain"] = json!("transmission");
    }
    let valid = dir.path().join("valid.json");
    medsynth_generate::hyperagent::export(&toy_paths(&dir, &batch), "DeepSeek V4.1 Flash", &valid)
        .unwrap();
    assert_eq!(read_json(&valid)["tasks"].as_array().unwrap().len(), 6);
    batch["cells"][0]["max_output_tokens"] = json!(3072);
    let out = dir.path().join("pack.json");
    let error = medsynth_generate::hyperagent::export(
        &toy_paths(&dir, &batch),
        "DeepSeek V4.1 Flash",
        &out,
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("single teacher.max_output_tokens")
    );
    assert!(!out.exists());
}

#[test]
fn reports_limits_even_when_the_teacher_lane_is_refused() {
    let dir = TempDir::new("refused");
    let mut batch = config();
    batch["teacher"]["pin_id"] = json!("unknown-teacher");
    batch["cells"][0]["max_output_tokens"] = json!(4096);
    batch["cells"].as_array_mut().unwrap().push(json!({
        "domain": "cpf", "subdomain": "transmission", "format": "mcq",
        "tier": "foundation", "count": 1, "lane": "procedural", "template": "unused"
    }));
    let plan = load_plan(&toy_paths(&dir, &batch), None).unwrap();
    let output = execute(
        &plan,
        &ExecuteOptions {
            lane_filter: LaneFilter::Teacher,
            teacher_client_factory: &|_| panic!("an unpinned teacher must never dispatch"),
        },
    )
    .unwrap();
    let manifest = serde_json::to_value(output.manifest).unwrap();
    assert_eq!(manifest["manifest_version"], 1);
    let cells = &manifest["cells"];
    assert_eq!(cells[0]["status"], "lane_refused");
    assert_eq!(cells[0]["max_output_tokens"], 4096);
    assert_eq!(cells[0]["max_output_tokens_source"], "cell");
    assert_eq!(cells[1]["status"], "filtered_out");
    assert!(cells[1].get("max_output_tokens").is_none());
    assert!(cells[1].get("max_output_tokens_source").is_none());
}
