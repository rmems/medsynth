//! Direct Hyperagent drafts still pass through the independent correctness gate.

mod common;

use std::collections::BTreeMap;
use std::fs;

use common::{
    Harness, Overrides, gold_shard, outcome, sha256_hex, sources_path, teacher_pin_entry,
};
use medsynth_schema::teacher_pin::teacher_pin_entry_sha256;
use medsynth_validate::admit::Outcome;
use serde_json::{Value, json, value::RawValue};

const MODEL: &str = "DeepSeek V4.1 Flash";
const PIN: &str = "hyperagent-deepseek-v4.1-flash";

fn receipts(value: &Value, id: &str, sources: &BTreeMap<String, String>, out: &mut Vec<Value>) {
    match value {
        Value::Object(map) => {
            if let (Some(source), Some(locator)) =
                (value["source_id"].as_str(), value["locator"].as_str())
            {
                out.push(
                    json!({"record_id": id, "source_id": source, "locator": locator,
                    "registry_entry_sha256": sources[source]}),
                );
            }
            for child in map.values() {
                receipts(child, id, sources, out);
            }
        }
        Value::Array(values) => {
            for child in values {
                receipts(child, id, sources, out);
            }
        }
        _ => {}
    }
}

#[test]
fn verified_smoke_is_held_and_missing_rights_reject_at_intake() {
    let mut harness = smoke_fixture();
    let batch = harness.dir.join("batch");
    harness.index();
    let mut config = harness.config(true);
    config.sample_rate = 1.0;
    let mut same_family = config.clone();
    same_family.solver.as_mut().unwrap().model_id = "deepseek/deepseek-v4.1-flash-1017".into();
    let same_family_opts = harness.opts(same_family, &sources_path());
    let report = medsynth_validate::admit::run(&same_family_opts).unwrap();
    let non_independent = outcome(&report, "hyperagent-mcq-0");
    assert_eq!(
        (non_independent.outcome, non_independent.stage),
        (Outcome::Rejected, Some(2))
    );

    let opts = harness.opts(config, &sources_path());
    let mut overrides = Overrides::default();
    overrides.claim_verdict.insert(
        (
            "hyperagent-tutoring-example-0".into(),
            "/tutor_response".into(),
        ),
        "unsupported".into(),
    );
    let report = harness.settle(&opts, &overrides);
    let unsupported = outcome(&report, "hyperagent-tutoring-example-0");
    assert_eq!(
        (unsupported.outcome, unsupported.stage),
        (Outcome::Rejected, Some(3))
    );
    assert!(report.admitted_shards.is_empty());
    let missing = outcome(&report, "hyperagent-mcq-1");
    assert_eq!(
        (missing.outcome, missing.stage),
        (Outcome::Rejected, Some(0))
    );
    assert!(missing.reasons[0].contains("no rights envelope"));
    let reviewed = outcome(&report, "hyperagent-mcq-0");
    assert_eq!(
        (reviewed.outcome, reviewed.stage),
        (Outcome::Held, Some(5)),
        "{reviewed:?}"
    );
    assert_eq!(reviewed.status, "anchor-checked");
    assert!(reviewed.reasons[0].contains("checkpoint revision"));
    assert!(
        report
            .review
            .results
            .iter()
            .any(|result| result.record_id == reviewed.record_id && result.outcome == "pass")
    );

    fs::write(batch.join("returned-jsonl.original"), "tampered").unwrap();
    let error = medsynth_validate::admit::run(&opts).unwrap_err();
    assert!(error.contains("original digest differs"));
}

fn smoke_fixture() -> Harness {
    let harness = Harness::new("hyperagent-release-hold");
    let batch = harness.dir.join("batch");
    #[derive(serde::Deserialize)]
    struct Registry {
        sources: Vec<Box<RawValue>>,
    }
    let registry: Registry = serde_json::from_slice(&fs::read(sources_path()).unwrap()).unwrap();
    let hashes = registry
        .sources
        .iter()
        .map(|raw| {
            let value: Value = serde_json::from_str(raw.get()).unwrap();
            (
                value["source_id"].as_str().unwrap().to_owned(),
                sha256_hex(raw.get().as_bytes()),
            )
        })
        .collect();
    let mut records = Vec::new();
    let mut envelopes = Vec::new();
    let mut anchor_receipts = Vec::new();
    let pin_entry = teacher_pin_entry(PIN);
    let pin_hash = teacher_pin_entry_sha256(&pin_entry);
    for format in ["mcq", "case_vignette", "tutoring_example"] {
        let gold = gold_shard(format);
        for (index, line) in gold.lines().take(2).enumerate() {
            let id = format!("hyperagent-{}-{index}", format.replace('_', "-"));
            let mut record: Value = serde_json::from_str(line).unwrap();
            record["id"] = json!(id);
            record["provenance"] = json!({
                "generator": "teacher-hyperagent-v1", "model": MODEL,
                "prompt_version": "hyperagent-smoke-v1", "template_version": null,
            });
            let raw = record.to_string();
            harness.add_batch_file(&format!("{format}/{id}.json"), &raw);
            let sha = sha256_hex(raw.as_bytes());
            records.push(json!({"id": id, "lane": "teacher", "channel": "hyperagent", "model": MODEL, "sha256": sha}));
            if id != "hyperagent-mcq-1" {
                envelopes.push(json!({
                    "record_id": id, "route": "hyperagent", "channel": "hyperagent",
                    "model_id": MODEL, "teacher_variant": MODEL, "pin_id": PIN,
                    "pin_entry": pin_entry, "pin_entry_sha256": pin_hash, "content_sha256": sha,
                }));
            }
            receipts(&record, &id, &hashes, &mut anchor_receipts);
        }
    }
    let mut manifest = json!({
        "batch_id": "hyperagent-offline-fixture", "channel": "hyperagent", "model": MODEL,
        "records": records, "rights_envelopes": envelopes, "anchor_receipts": anchor_receipts,
    });
    for (field, name) in [
        ("task_pack_sha256", "task-pack.original"),
        ("artifact_sha256", "returned-jsonl.original"),
        ("returned_manifest_sha256", "returned-manifest.original"),
        ("operator_receipt_sha256", "operator-receipt.original"),
    ] {
        fs::write(batch.join(name), name).unwrap();
        manifest[field] = json!(sha256_hex(name.as_bytes()));
    }
    fs::write(batch.join("manifest.json"), manifest.to_string()).unwrap();
    harness
}
