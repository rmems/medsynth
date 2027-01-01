mod common;

use std::fs;
use std::path::PathBuf;

use common::{TempDir, smoke_paths, workspace_root};
use medsynth_generate::evidence::{EVIDENCE_VERSION, EvidenceBundle};
use medsynth_generate::hash::sha256_str;
use medsynth_generate::hyperagent::export;
use medsynth_generate::{SourceRegistry, load_plan};
use serde_json::{Value, json};

const SOURCE: &str = "boundless-anatomy-physiology-2018";
const MODEL: &str = "Mistral Large 4";

fn registry() -> SourceRegistry {
    SourceRegistry::load(&workspace_root().join("docs/sources.json")).unwrap()
}

fn entry_sha(source: &str) -> String {
    registry().get(source).unwrap().sha256.clone()
}

fn passage(id: &str, locator: &str, subdomains: &[&str], text: &str) -> Value {
    json!({
        "passage_id": id,
        "source_id": SOURCE,
        "locator": locator,
        "subdomains": subdomains,
        "text": text,
        "sha256": sha256_str(text),
        "edition": "2026 test edition",
        "complete": true,
        "rights": {
            "basis": "test-fixture-only",
            "permits_teacher_input": true,
            "permits_derivative": true,
        },
        "provenance": {
            "method": "offline-test-fixture",
            "url": "https://example.invalid/test-fixture",
            "retrieved_at": "2026-12-30",
            "registry_entry_sha256": entry_sha(SOURCE),
        },
    })
}

fn bundle(passages: Vec<Value>) -> Value {
    json!({"evidence_version": EVIDENCE_VERSION, "passages": passages})
}

fn write_bundle(dir: &TempDir, value: &Value) -> PathBuf {
    let path = dir.path().join("evidence.json");
    fs::write(&path, serde_json::to_string_pretty(value).unwrap()).unwrap();
    path
}

fn qualify_error(value: &Value) -> String {
    let text = serde_json::to_string(value).unwrap();
    EvidenceBundle::from_json_str(&text, &registry()).unwrap_err()
}

fn long_text() -> String {
    format!(
        "Complete fixture passage: {}.",
        "Evidence sentence. ".repeat(20)
    )
}

#[test]
fn valid_bundle_qualifies_and_deduplicates_by_identity_and_digest() {
    let text = long_text();
    let bundle = bundle(vec![
        passage("ev-b", "sec21.4A:lungs", &["animal_structure"], &text),
        passage("ev-a", "sec21.4A:lungs", &["animal_structure"], &text),
        passage(
            "ev-c",
            "sec22.7F:bile",
            &["gastrointestinal"],
            "Bile passage.",
        ),
    ]);
    let qualified =
        EvidenceBundle::from_json_str(&serde_json::to_string(&bundle).unwrap(), &registry())
            .unwrap();
    assert_eq!(qualified.passages().len(), 2);
    let ids: Vec<_> = qualified
        .passages()
        .iter()
        .map(|passage| passage.passage_id.as_str())
        .collect();
    assert_eq!(ids, ["ev-a", "ev-c"]);
    assert_eq!(qualified.passages()[0].text, text);
    assert_eq!(qualified.source_count_for_subdomain("animal_structure"), 1);
    assert_eq!(qualified.for_subdomain("gastrointestinal").len(), 1);
}

#[test]
fn rejects_empty_locator() {
    let value = bundle(vec![passage("ev-1", "   ", &["animal_structure"], "Text.")]);
    assert!(qualify_error(&value).contains("blank locator"));
}

#[test]
fn rejects_missing_text() {
    let value = bundle(vec![passage(
        "ev-1",
        "sec21.4A:lungs",
        &["animal_structure"],
        "  ",
    )]);
    assert!(qualify_error(&value).contains("no passage text"));
}

#[test]
fn rejects_truncated_passage() {
    let mut entry = passage("ev-1", "sec21.4A:lungs", &["animal_structure"], "Clipped…");
    entry["complete"] = json!(false);
    let value = bundle(vec![entry]);
    assert!(qualify_error(&value).contains("not marked complete"));
}

#[test]
fn rejects_mismatched_digest() {
    let mut entry = passage(
        "ev-1",
        "sec21.4A:lungs",
        &["animal_structure"],
        "Original text.",
    );
    entry["text"] = json!("Replaced text.");
    let value = bundle(vec![entry]);
    assert!(qualify_error(&value).contains("digest mismatch"));
}

#[test]
fn rejects_stale_registry_pin() {
    let mut entry = passage("ev-1", "sec21.4A:lungs", &["animal_structure"], "Text.");
    entry["provenance"]["registry_entry_sha256"] = json!("deadbeef");
    let value = bundle(vec![entry]);
    assert!(qualify_error(&value).contains("pins registry entry"));
}

#[test]
fn rejects_missing_rights() {
    for mutate in [
        |entry: &mut Value| entry["rights"]["permits_teacher_input"] = json!(false),
        |entry: &mut Value| entry["rights"]["permits_derivative"] = json!(false),
        |entry: &mut Value| entry["rights"]["basis"] = json!(" "),
    ] {
        let mut entry = passage("ev-1", "sec21.4A:lungs", &["animal_structure"], "Text.");
        mutate(&mut entry);
        let error = qualify_error(&bundle(vec![entry]));
        assert!(
            error.contains("rights") || error.contains("permitted use"),
            "{error}"
        );
    }
}

#[test]
fn rejects_non_current_and_unknown_sources() {
    let mut superseded = passage(
        "ev-1",
        "ch8:enzyme-kinetics",
        &["animal_structure"],
        "Text.",
    );
    superseded["source_id"] = json!("campbell-biology-12e");
    superseded["provenance"]["registry_entry_sha256"] = json!(entry_sha("campbell-biology-12e"));
    let error = qualify_error(&bundle(vec![superseded]));
    assert!(error.contains("not current"), "{error}");

    let mut unknown = passage("ev-1", "sec21.4A:lungs", &["animal_structure"], "Text.");
    unknown["source_id"] = json!("not-a-registered-source");
    unknown["provenance"]["registry_entry_sha256"] = json!("irrelevant");
    let error = qualify_error(&bundle(vec![unknown]));
    assert!(error.contains("not in the source registry"), "{error}");
}

#[test]
fn rejects_locator_violating_convention_and_uncovered_subdomain() {
    let bad_locator = bundle(vec![passage(
        "ev-1",
        "lungs",
        &["animal_structure"],
        "Text.",
    )]);
    assert!(qualify_error(&bad_locator).contains("violates the registry convention"));

    let bad_subdomain = bundle(vec![passage(
        "ev-1",
        "sec21.4A:lungs",
        &["macromolecules"],
        "Text.",
    )]);
    assert!(qualify_error(&bad_subdomain).contains("does not cover"));
}

#[test]
fn rejects_bad_provenance_and_duplicates() {
    let mut bad_url = passage("ev-1", "sec21.4A:lungs", &["animal_structure"], "Text.");
    bad_url["provenance"]["url"] = json!("file:///etc/passwd");
    assert!(qualify_error(&bundle(vec![bad_url])).contains("not an http(s) URL"));

    let mut bad_date = passage("ev-1", "sec21.4A:lungs", &["animal_structure"], "Text.");
    bad_date["provenance"]["retrieved_at"] = json!("yesterday");
    assert!(qualify_error(&bundle(vec![bad_date])).contains("ISO date"));

    let duplicate_id = bundle(vec![
        passage("ev-1", "sec21.4A:lungs", &["animal_structure"], "Text."),
        passage("ev-1", "sec22.7F:bile", &["gastrointestinal"], "Other."),
    ]);
    assert!(qualify_error(&duplicate_id).contains("duplicate passage_id"));

    let conflicting = bundle(vec![
        passage("ev-1", "sec21.4A:lungs", &["animal_structure"], "Text one."),
        passage("ev-2", "sec21.4A:lungs", &["animal_structure"], "Text two."),
    ]);
    assert!(qualify_error(&conflicting).contains("conflicts with another entry"));
}

#[test]
fn rejects_unknown_version_and_fields() {
    let mut wrong_version = bundle(vec![passage(
        "ev-1",
        "sec21.4A:lungs",
        &["animal_structure"],
        "Text.",
    )]);
    wrong_version["evidence_version"] = json!(EVIDENCE_VERSION + 1);
    assert!(qualify_error(&wrong_version).contains("unsupported evidence_version"));

    let mut extra_field = passage("ev-1", "sec21.4A:lungs", &["animal_structure"], "Text.");
    extra_field["unexpected"] = json!(true);
    assert!(qualify_error(&bundle(vec![extra_field])).contains("invalid evidence bundle"));
}

#[test]
fn plan_load_rejects_unqualified_evidence_before_export() {
    let root = workspace_root();
    let temp = TempDir::new("bad-evidence-plan");
    let mut paths = smoke_paths(
        temp.path(),
        &root.join("drafts/hyperagent-smoke/config.json"),
    );
    let mut entry = passage("ev-1", "sec21.4A:lungs", &["animal_structure"], "Text.");
    entry["sha256"] = json!("0".repeat(64));
    let evidence = write_bundle(
        &temp,
        &bundle(vec![
            entry,
            passage("ev-2", "sec22.7F:bile", &["gastrointestinal"], "Bile."),
        ]),
    );
    paths.evidence = Some(evidence);
    let error = match load_plan(&paths, None) {
        Ok(_) => panic!("unqualified evidence must fail before export"),
        Err(error) => error.to_string(),
    };
    assert!(error.contains("digest mismatch"), "{error}");
}

#[test]
fn export_requires_a_qualified_evidence_bundle() {
    let root = workspace_root();
    let temp = TempDir::new("no-evidence");
    let mut paths = smoke_paths(
        temp.path(),
        &root.join("drafts/hyperagent-smoke/config.json"),
    );
    paths.evidence = None;
    let out = temp.path().join("pack.json");
    let error = export(&paths, MODEL, &out).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("requires a qualified source evidence bundle"),
        "{error:#}"
    );
    assert!(!out.exists());
}

#[test]
fn export_fails_closed_when_a_cell_lacks_qualified_evidence() {
    let root = workspace_root();
    let temp = TempDir::new("missing-cell-evidence");
    let mut paths = smoke_paths(
        temp.path(),
        &root.join("drafts/hyperagent-smoke/config.json"),
    );
    let evidence = write_bundle(
        &temp,
        &bundle(vec![passage(
            "ev-animal",
            "sec21.4A:lungs",
            &["animal_structure"],
            "Only animal structure evidence.",
        )]),
    );
    paths.evidence = Some(evidence);
    let out = temp.path().join("pack.json");
    let error = export(&paths, MODEL, &out).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("has no qualified source evidence"),
        "{error:#}"
    );
    assert!(!out.exists());
}

#[test]
fn export_pack_shares_complete_evidence_across_tasks() {
    let root = workspace_root();
    let temp = TempDir::new("shared-evidence-pack");
    let mut paths = smoke_paths(
        temp.path(),
        &root.join("drafts/hyperagent-smoke/config.json"),
    );
    let text = long_text();
    assert!(text.chars().count() > 240);
    let evidence = write_bundle(
        &temp,
        &bundle(vec![
            passage("ev-b", "sec21.4A:lungs", &["animal_structure"], &text),
            passage("ev-a", "sec21.4A:lungs", &["animal_structure"], &text),
            passage(
                "ev-c",
                "sec22.7F:bile",
                &["gastrointestinal"],
                "Bile passage.",
            ),
        ]),
    );
    paths.evidence = Some(evidence);
    let out = temp.path().join("pack.json");
    export(&paths, MODEL, &out).unwrap();
    let pack = common::read_json(&out);
    assert_eq!(pack["version"], 2);
    assert!(
        pack["evidence_sha256"]
            .as_str()
            .is_some_and(|s| s.len() == 64)
    );

    let evidence = pack["evidence"].as_array().unwrap();
    assert_eq!(evidence.len(), 2, "duplicate identity must be deduplicated");
    let animal = evidence
        .iter()
        .find(|entry| entry["passage_id"] == "ev-a")
        .unwrap();
    assert_eq!(animal["text"], text, "passage text must not be clipped");
    assert_eq!(animal["sha256"], sha256_str(&text));
    assert_eq!(animal["source_title"], "Anatomy and Physiology (Boundless)");
    assert_eq!(animal["rights"]["permits_derivative"], true);
    assert!(!animal["provenance"]["url"].as_str().unwrap().is_empty());

    let tasks = pack["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 6);
    for task in tasks {
        let ids = task["evidence_ids"].as_array().unwrap();
        assert!(!ids.is_empty());
        assert!(
            task.get("anchors").is_none(),
            "anchors are not duplicated per task"
        );
        for id in ids {
            let entry = evidence
                .iter()
                .find(|entry| entry["passage_id"] == *id)
                .unwrap_or_else(|| panic!("task references missing evidence {id}"));
            assert!(!entry["locator"].as_str().unwrap().trim().is_empty());
        }
    }
}

#[test]
fn pack_evidence_entries_do_not_duplicate_passage_lists_per_task() {
    let root = workspace_root();
    let temp = TempDir::new("no-anchor-duplication");
    let paths = smoke_paths(
        temp.path(),
        &root.join("drafts/hyperagent-smoke/config.json"),
    );
    let out = temp.path().join("pack.json");
    export(&paths, MODEL, &out).unwrap();
    let raw = fs::read_to_string(&out).unwrap();
    let pack = common::read_json(&out);
    // Each passage text appears once: in the shared evidence table only.
    for entry in pack["evidence"].as_array().unwrap() {
        let text = entry["text"].as_str().unwrap();
        assert_eq!(raw.matches(text).count(), 1);
    }
}
