//! Direct Hyperagent drafts still pass through the independent correctness gate.

mod common;

use std::collections::BTreeMap;
use std::{fs, path::Path, process::Command};

use common::{
    Harness, Overrides, gold_shard, outcome, sha256_hex, sources_path, teacher_pin_entry,
};
use medsynth_schema::teacher_pin::teacher_pin_entry_sha256;
use medsynth_validate::admit::Outcome;
use serde_json::{Value, json, value::RawValue};

const MODEL: &str = "DeepSeek V4.1 Flash";
const PIN: &str = "hyperagent-roster-smoke";

#[derive(serde::Deserialize)]
struct Registry {
    sources: Vec<Box<RawValue>>,
}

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
    let mut harness = smoke_fixture("hyperagent-release-hold");
    let batch = harness.dir.join("batch");
    harness.index();
    let mut config = harness.config(true);
    config.sample_rate = 1.0;
    let mut same_family = config.clone();
    let solver = same_family.solver.as_mut().unwrap();
    solver.model_id = "flash-1017".into();
    solver.pin_id = Some("deepseek-v4.1-flash-openrouter".into());
    let same_family_opts = harness.opts(same_family, &sources_path());
    let report = medsynth_validate::admit::run(&same_family_opts).unwrap();
    let non_independent = outcome(&report, "hyperagent-mcq-0");
    assert_eq!(
        (non_independent.outcome, non_independent.stage),
        (Outcome::Rejected, Some(2))
    );

    config.solver.as_mut().unwrap().pin_id = Some(PIN.into());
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

fn smoke_fixture(name: &str) -> Harness {
    smoke_fixture_with_counts(name, [2; 3])
}

fn lineage_fixture(name: &str) -> Harness {
    let harness = smoke_fixture(name);
    let batch = harness.dir.join("batch");
    let manifest_path = batch.join("manifest.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    let mut restored = manifest["rights_envelopes"][0].clone();
    let missing = &manifest["records"][1];
    restored["record_id"] = missing["id"].clone();
    restored["content_sha256"] = missing["sha256"].clone();
    manifest["rights_envelopes"]
        .as_array_mut()
        .unwrap()
        .push(restored);
    let digest = manifest["artifact_sha256"].as_str().unwrap();
    manifest["batch_id"] = json!(format!("hyperagent-{}", &digest[..20]));
    manifest["manifest_version"] = json!(1);
    for format in ["mcq", "case_vignette", "tutoring_example"] {
        let mut shard = String::new();
        for record in manifest["records"].as_array().unwrap() {
            if record["format"] == format {
                let id = record["id"].as_str().unwrap();
                let file = batch.join(format).join(format!("{id}.json"));
                shard.push_str(&fs::read_to_string(&file).unwrap());
                shard.push('\n');
                fs::remove_file(file).unwrap();
            }
        }
        fs::remove_dir(batch.join(format)).unwrap();
        fs::write(batch.join(format!("{format}.jsonl")), shard).unwrap();
    }
    fs::write(&manifest_path, manifest.to_string()).unwrap();
    fs::copy(
        batch.join("operator-receipt.original"),
        harness.dir.join("independent-receipt.json"),
    )
    .unwrap();
    harness
}

fn lineage_cli(root: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_medsynth-hyperagent-lineage"))
        .arg("--batch")
        .arg(root.join("batch"))
        .arg("--operator-receipt")
        .arg(root.join("independent-receipt.json"))
        .arg("--teachers")
        .arg(common::workspace_root().join("docs/teachers.md"))
        .output()
        .unwrap()
}

#[test]
fn lineage_cli_is_deterministic_and_outputs_metadata_only() {
    let harness = lineage_fixture("hyperagent-lineage");
    let first = lineage_cli(&harness.dir);
    assert!(first.status.success(), "{:?}", first);
    let second = lineage_cli(&harness.dir);
    assert!(second.status.success());
    assert_eq!(first.stdout, second.stdout);
    let bytes = fs::read(harness.dir.join("batch/manifest.json")).unwrap();
    let manifest: Value = serde_json::from_slice(&bytes).unwrap();
    let report: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(
        report,
        json!({
            "version": 1, "status": "held_metadata_only",
            "reason": "no_bound_engineering_session", "channel": "hyperagent", "model": MODEL,
            "batch_id": manifest["batch_id"], "run_id": manifest["run_id"],
            "captured_at": manifest["captured_at"],
            "operator_receipt_sha256": manifest["operator_receipt_sha256"],
            "batch_manifest_sha256": sha256_hex(&bytes),
            "task_pack_sha256": manifest["task_pack_sha256"],
            "artifact_sha256": manifest["artifact_sha256"],
            "returned_manifest_sha256": manifest["returned_manifest_sha256"],
            "rights_pin_entry_sha256": manifest["rights_envelopes"][0]["pin_entry_sha256"],
            "rights_envelope_count": 6,
        })
    );
}

fn assert_lineage_refused(root: &Path, reason: &str) {
    let output = lineage_cli(root);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let diagnostic = String::from_utf8(output.stderr).unwrap();
    assert!(diagnostic.contains(reason), "{diagnostic}");
}

#[test]
fn lineage_requires_a_bounded_regular_teacher_registry() {
    use medsynth_validate::admit::lineage::validate_hyperagent_lineage;

    let harness = lineage_fixture("hyperagent-lineage-registry");
    let error = |teachers: &Path| {
        let err = validate_hyperagent_lineage(
            &harness.dir.join("batch"),
            &harness.dir.join("independent-receipt.json"),
            teachers,
        )
        .unwrap_err();
        format!("{err:#}")
    };
    assert!(error(&harness.dir).contains("not a regular file"));
    let path = harness.dir.join("oversized.md");
    fs::File::create(&path)
        .unwrap()
        .set_len(medsynth_schema::hyperagent::MAX_EXCHANGE_BYTES + 1)
        .unwrap();
    assert!(error(&path).contains("exchange byte limit"));
}

#[test]
fn lineage_requires_regular_evidence_files() {
    let harness = lineage_fixture("hyperagent-lineage-file-kind");
    for name in [
        "batch/manifest.json",
        "independent-receipt.json",
        "batch/operator-receipt.original",
        "batch/returned-jsonl.original",
        "batch/returned-manifest.original",
        "batch/task-pack.original",
    ] {
        let path = harness.dir.join(name);
        let saved = harness.dir.join("saved");
        fs::rename(&path, &saved).unwrap();
        fs::create_dir(&path).unwrap();
        assert_lineage_refused(&harness.dir, "not a regular file");
        fs::remove_dir(&path).unwrap();
        fs::rename(saved, path).unwrap();
    }
}

#[test]
fn lineage_refuses_changed_original_and_unmatched_operator_receipt() {
    let harness = lineage_fixture("hyperagent-lineage-originals");
    let batch = harness.dir.join("batch");
    for (name, reason) in [
        ("task-pack.original", "original digest differs"),
        ("returned-jsonl.original", "original digest differs"),
        ("returned-manifest.original", "original digest differs"),
        ("operator-receipt.original", "original digest differs"),
        (
            "../independent-receipt.json",
            "independent operator receipt digest differs",
        ),
    ] {
        let file = batch.join(name);
        let original = fs::read(&file).unwrap();
        let mut changed = original.clone();
        changed.push(b'\n');
        fs::write(&file, &changed).unwrap();
        assert_lineage_refused(&harness.dir, reason);
        fs::write(&file, original).unwrap();
    }
}

#[test]
fn lineage_bounds_imported_shards_before_replay() {
    let harness = lineage_fixture("hyperagent-lineage-shard-bounds");
    let shard = harness.dir.join("batch/mcq.jsonl");
    let drafts = fs::read_to_string(&shard).unwrap();
    fs::write(&shard, format!("{drafts}{drafts}")).unwrap();
    assert_lineage_refused(&harness.dir, "expected two Hyperagent drafts");

    let limit = medsynth_schema::hyperagent::MAX_EXCHANGE_BYTES as usize;
    let mut oversized = drafts;
    oversized.extend(std::iter::repeat_n(' ', limit));
    fs::write(&shard, oversized).unwrap();
    assert_lineage_refused(&harness.dir, "exchange byte limit");
}

#[test]
fn lineage_refuses_unexpected_batch_entries() {
    let harness = lineage_fixture("hyperagent-lineage-stale-record");
    let batch = harness.dir.join("batch");
    for name in ["config.json", "returned-jsonl.backup"] {
        let path = batch.join(name);
        fs::write(&path, "{}").unwrap();
        assert_lineage_refused(&harness.dir, "unexpected Hyperagent batch entry");
        fs::remove_file(path).unwrap();
    }
    let dir = batch.join("mcq");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("extra.json"), "{}").unwrap();
    assert_lineage_refused(&harness.dir, "unexpected Hyperagent batch entry");
}

#[test]
fn malformed_manifest_sections_fail_before_reading_records() {
    let harness = lineage_fixture("hyperagent-lineage-malformed-manifest");
    let batch = harness.dir.join("batch");
    let file = batch.join("manifest.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    manifest["anchor_receipts"] = json!({});
    fs::write(file, manifest.to_string()).unwrap();
    fs::write(batch.join("mcq.jsonl"), "invalid JSON\ninvalid JSON\n").unwrap();
    assert_lineage_refused(&harness.dir, "`anchor_receipts` must be an array");

    let opts = harness.opts(harness.config(true), &sources_path());
    let error = medsynth_validate::admit::run(&opts).unwrap_err();
    assert!(
        error.contains("`anchor_receipts` must be an array"),
        "{error}"
    );
}

#[test]
fn lineage_refuses_a_short_artifact_digest_in_the_operator_receipt() {
    let harness = lineage_fixture("hyperagent-lineage-short-digest");
    let batch = harness.dir.join("batch");
    let file = batch.join("manifest.json");
    let receipt_path = harness.dir.join("independent-receipt.json");
    let mut receipt: Value = serde_json::from_slice(&fs::read(&receipt_path).unwrap()).unwrap();
    receipt["artifact_sha256"] = json!("abc");
    let bytes = serde_json::to_vec(&receipt).unwrap();
    fs::write(receipt_path, &bytes).unwrap();
    fs::write(batch.join("operator-receipt.original"), &bytes).unwrap();

    let mut manifest: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    manifest["operator_receipt_sha256"] = json!(sha256_hex(&bytes));
    fs::write(file, manifest.to_string()).unwrap();
    assert_lineage_refused(&harness.dir, "receipt and returned manifest disagree");
}

#[test]
fn lineage_refuses_an_embedded_carriage_return_even_with_matching_originals() {
    let harness = lineage_fixture("hyperagent-lineage-carriage-return");
    replace_lineage_record(&harness.dir, |record| record.replacen('{', "{\r", 1));
    assert_lineage_refused(&harness.dir, "embedded carriage return");
}

#[test]
fn lineage_refuses_session_claims_in_the_replayed_draft() {
    for (pointer, field) in [("", "serving_vendor"), ("/provenance", "raw_trace_id")] {
        let harness = lineage_fixture("hyperagent-lineage-draft-claim");
        replace_lineage_record(&harness.dir, |record| {
            let mut draft: Value = serde_json::from_str(record).unwrap();
            draft.pointer_mut(pointer).unwrap()[field] = json!("unbound-claim");
            draft.to_string()
        });
        assert_lineage_refused(
            &harness.dir,
            "cannot verify serving-provider or session claims",
        );
    }
}

fn replace_lineage_record(root: &Path, edit: impl FnOnce(&str) -> String) {
    let batch = root.join("batch");
    let file = batch.join("manifest.json");
    let shard = batch.join("mcq.jsonl");
    let drafts = fs::read_to_string(&shard).unwrap();
    let record = drafts.lines().next().unwrap();
    let edited = edit(record);
    let artifact = fs::read_to_string(batch.join("returned-jsonl.original")).unwrap();
    let artifact = artifact.replacen(record, &edited, 1);

    let mut manifest: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let digest = sha256_hex(artifact.as_bytes());
    manifest["batch_id"] = json!(format!("hyperagent-{}", &digest[..20]));
    let record_digest = sha256_hex(edited.as_bytes());
    manifest["records"][0]["sha256"] = json!(record_digest);
    manifest["rights_envelopes"][0]["content_sha256"] = json!(record_digest);
    write_originals(&batch, manifest, artifact.as_bytes());
    fs::copy(
        batch.join("operator-receipt.original"),
        root.join("independent-receipt.json"),
    )
    .unwrap();
    fs::write(shard, drafts.replacen(record, &edited, 1)).unwrap();
}

#[test]
fn lineage_refuses_unbound_hermes_trace_ids() {
    let harness = lineage_fixture("hyperagent-lineage-trace-id");
    let file = harness.dir.join("batch/manifest.json");
    let manifest: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    for target in ["", "/records/0", "/rights_envelopes/0"] {
        let mut changed = manifest.clone();
        changed.pointer_mut(target).unwrap()["raw_trace_id"] = json!("unbound-trace");
        fs::write(&file, changed.to_string()).unwrap();
        assert_lineage_refused(
            &harness.dir,
            "cannot verify serving-provider or session claims",
        );
    }
}

#[test]
fn lineage_refuses_identity_drift_missing_rights_and_unbound_session_claims() {
    let harness = lineage_fixture("hyperagent-lineage-metadata");
    let file = harness.dir.join("batch/manifest.json");
    let manifest: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    for (pointer, replacement, reason) in [
        (
            "/batch_id",
            json!("another-batch"),
            "batch ID does not match",
        ),
        (
            "/run_id",
            json!("another-run"),
            "disagree with batch identity",
        ),
        (
            "/captured_at",
            json!("2026-12-18T00:00:00Z"),
            "disagree with batch identity",
        ),
        ("/model", json!("Auto"), "invalid or mixed Hyperagent"),
        (
            "/rights_envelopes/0/model_id",
            json!("Kimi K3"),
            "Hyperagent model mismatch",
        ),
        (
            "/rights_envelopes/0/pin_entry_sha256",
            json!("0".repeat(64)),
            "does not match pin_entry_sha256",
        ),
        ("/rights_envelopes", json!([]), "one rights_envelopes entry"),
        (
            "/rights_envelopes/0",
            manifest["rights_envelopes"][1].clone(),
            "missing Hyperagent rights envelope",
        ),
        (
            "/records/0/sha256",
            json!("0".repeat(64)),
            "does not match the replayed draft",
        ),
        (
            "/rights_envelopes/0/session_file",
            json!("hermes.session.json"),
            "cannot verify serving-provider or session claims",
        ),
        (
            "/channel",
            json!("openrouter"),
            "expected a version 1 direct-Hyperagent",
        ),
    ] {
        let mut changed = manifest.clone();
        if pointer.ends_with("/session_file") {
            changed["rights_envelopes"][0]["session_file"] = replacement;
        } else {
            *changed.pointer_mut(pointer).unwrap() = replacement;
        }
        fs::write(&file, changed.to_string()).unwrap();
        assert_lineage_refused(&harness.dir, reason);
    }
}

fn smoke_fixture_with_counts(name: &str, counts: [usize; 3]) -> Harness {
    let harness = Harness::new(name);
    let batch = harness.dir.join("batch");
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
    let mut originals = String::new();
    let mut envelopes = Vec::new();
    let mut anchor_receipts = Vec::new();
    let pin_entry = teacher_pin_entry(PIN);
    let pin_hash = teacher_pin_entry_sha256(&pin_entry);
    for (format, count) in ["mcq", "case_vignette", "tutoring_example"]
        .into_iter()
        .zip(counts)
    {
        let gold = gold_shard(format);
        for (index, line) in gold.lines().take(count).enumerate() {
            let id = format!("hyperagent-{}-{index}", format.replace('_', "-"));
            let mut record: Value = serde_json::from_str(line).unwrap();
            record["id"] = json!(id);
            record["provenance"] = json!({
                "generator": "teacher-hyperagent-v1", "model": MODEL,
                "prompt_version": "hyperagent-smoke-v1", "template_version": null,
            });
            let raw = record.to_string();
            originals.push_str(&format!(
                "{{\"channel\":\"hyperagent\",\"model\":\"{MODEL}\",\"record\":{raw}}}\n"
            ));
            harness.add_batch_file(&format!("{format}/{id}.json"), &raw);
            let sha = sha256_hex(raw.as_bytes());
            records.push(json!({"id": id, "format": format, "domain": record["domain"], "subdomain": record["subdomain"], "tier": record["tier"], "lane": "teacher", "channel": "hyperagent", "model": MODEL, "sha256": sha}));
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
    let manifest = json!({
        "batch_id": "hyperagent-offline-fixture", "channel": "hyperagent", "model": MODEL,
        "records": records, "rights_envelopes": envelopes, "anchor_receipts": anchor_receipts,
    });
    write_originals(&batch, manifest, originals.as_bytes());
    harness
}

fn write_originals(batch: &std::path::Path, manifest: Value, artifact: &[u8]) {
    let pin_hash = teacher_pin_entry_sha256(teacher_pin_entry(PIN));
    write_originals_with_pin(batch, manifest, artifact, &pin_hash);
}

fn write_originals_with_pin(
    batch: &std::path::Path,
    manifest: Value,
    artifact: &[u8],
    pin_hash: &str,
) {
    let pack = fixture_pack(&manifest, pin_hash);
    write_exchange(batch, manifest, artifact, &pack);
}

fn fixture_pack(manifest: &Value, pin_hash: &str) -> Value {
    let tasks: Vec<_> = manifest["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| {
            let anchors: Vec<_> = manifest["anchor_receipts"].as_array().unwrap().iter()
                .filter(|receipt| receipt["record_id"] == record["id"])
                .map(|receipt| json!({"source_id": receipt["source_id"], "locator": receipt["locator"]}))
                .collect();
            json!({"id": record["id"], "format": record["format"], "domain": record["domain"],
                "subdomain": record["subdomain"], "tier": record["tier"], "anchors": anchors})
        })
        .collect();
    json!({
        "channel": "hyperagent", "model": MODEL, "tasks": tasks,
        "record_versions": {"taxonomy_version": "0.1", "contract_version": "0.1"},
        "provenance": {"prompt_version": "hyperagent-smoke-v1", "model": MODEL,
            "generator": "teacher-hyperagent-v1", "template_version": null},
        "max_output_tokens_per_record": 1200,
        "pin_entry_sha256": pin_hash,
        "sources_sha256": sha256_hex(&fs::read(sources_path()).unwrap()),
    })
}

fn write_exchange(batch: &std::path::Path, mut manifest: Value, artifact: &[u8], pack: &Value) {
    let pack = pack.to_string();
    let pack_hash = sha256_hex(pack.as_bytes());
    let artifact_hash = sha256_hex(artifact);
    let time = "2026-12-17T00:00:00Z";
    let returned = json!({
        "channel": "hyperagent", "model": MODEL, "count": 6,
        "task_pack_sha256": pack_hash, "artifact_sha256": artifact_hash,
    })
    .to_string();
    let receipt = json!({
        "channel": "hyperagent", "model": MODEL, "run_id": "drafting-thread",
        "captured_at": time, "task_pack_sha256": pack_hash, "artifact_sha256": artifact_hash,
        "manifest_sha256": sha256_hex(returned.as_bytes()),
    })
    .to_string();
    manifest["run_id"] = json!("drafting-thread");
    manifest["captured_at"] = json!(time);
    for (field, name, data) in [
        ("task_pack_sha256", "task-pack.original", pack.as_bytes()),
        ("artifact_sha256", "returned-jsonl.original", artifact),
        (
            "returned_manifest_sha256",
            "returned-manifest.original",
            returned.as_bytes(),
        ),
        (
            "operator_receipt_sha256",
            "operator-receipt.original",
            receipt.as_bytes(),
        ),
    ] {
        fs::write(batch.join(name), data).unwrap();
        manifest[field] = json!(sha256_hex(data));
    }
    fs::write(batch.join("manifest.json"), manifest.to_string()).unwrap();
}

#[test]
fn captured_drafting_run_cannot_review_its_own_batch() {
    let harness = smoke_fixture("hyperagent-run-collision");
    let mut config = harness.config(true);
    let reviewer = config.reviewer.as_mut().unwrap();
    reviewer.run_id = "drafting-thread".into();
    reviewer.model_id = None;
    let error = medsynth_validate::admit::run(&harness.opts(config, &sources_path())).unwrap_err();
    assert!(error.contains("matches the captured Hyperagent drafting run"));
}

#[test]
fn admission_checks_missing_blank_and_padded_drafting_runs() {
    for (name, run_id, expected) in [
        (
            "missing",
            Value::Null,
            "requires a non-empty captured drafting run ID",
        ),
        (
            "blank",
            json!("  "),
            "requires a non-empty captured drafting run ID",
        ),
        (
            "padded",
            json!("drafting-thread "),
            "matches the captured Hyperagent drafting run",
        ),
    ] {
        let harness = smoke_fixture(&format!("hyperagent-run-{name}"));
        let batch = harness.dir.join("batch");
        let receipt_path = batch.join("operator-receipt.original");
        let manifest_path = batch.join("manifest.json");
        let mut receipt: Value = serde_json::from_slice(&fs::read(&receipt_path).unwrap()).unwrap();
        let mut manifest: Value =
            serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
        receipt["run_id"] = run_id.clone();
        let receipt_bytes = serde_json::to_vec(&receipt).unwrap();
        manifest["run_id"] = run_id;
        manifest["operator_receipt_sha256"] = json!(sha256_hex(&receipt_bytes));
        fs::write(receipt_path, receipt_bytes).unwrap();
        fs::write(manifest_path, manifest.to_string()).unwrap();

        let mut config = harness.config(true);
        config.reviewer.as_mut().unwrap().run_id = "drafting-thread".into();
        let opts = harness.opts(config, &sources_path());
        let error = medsynth_validate::admit::run(&opts).unwrap_err();
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn edited_shard_cannot_reuse_an_original_return() {
    let harness = smoke_fixture("hyperagent-edited-shard");
    let batch = harness.dir.join("batch");
    let id = "hyperagent-mcq-0";
    let shard = batch.join(format!("mcq/{id}.json"));
    let mut edited: Value = serde_json::from_slice(&fs::read(&shard).unwrap()).unwrap();
    edited["stem"]["text"] = json!("An edited question");
    let raw = edited.to_string();
    fs::write(shard, &raw).unwrap();
    let sha = sha256_hex(raw.as_bytes());
    let path = batch.join("manifest.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    manifest["records"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|entry| entry["id"] == id)
        .unwrap()["sha256"] = json!(sha);
    manifest["rights_envelopes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|entry| entry["record_id"] == id)
        .unwrap()["content_sha256"] = json!(sha);
    fs::write(path, manifest.to_string()).unwrap();
    let error = medsynth_validate::admit::run(&harness.opts(harness.config(true), &sources_path()))
        .unwrap_err();
    assert!(error.contains("shard differs from original returned row"));
}

#[test]
fn returned_manifest_bytes_must_match_the_operator_receipt() {
    let harness = smoke_fixture("hyperagent-receipt-manifest-mismatch");
    let batch = harness.dir.join("batch");
    let original = batch.join("returned-manifest.original");
    let mut bytes = fs::read(&original).unwrap();
    bytes.push(b'\n');
    fs::write(original, &bytes).unwrap();
    let path = batch.join("manifest.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    manifest["returned_manifest_sha256"] = json!(sha256_hex(&bytes));
    fs::write(path, manifest.to_string()).unwrap();
    let error = medsynth_validate::admit::run(&harness.opts(harness.config(true), &sources_path()))
        .unwrap_err();
    assert!(
        error.contains("receipt and returned manifest disagree"),
        "{error}"
    );
}

#[test]
fn rights_envelope_pin_must_match_the_exported_pack() {
    let harness = smoke_fixture("hyperagent-pin-mismatch");
    let batch = harness.dir.join("batch");
    let manifest: Value =
        serde_json::from_slice(&fs::read(batch.join("manifest.json")).unwrap()).unwrap();
    let artifact = fs::read(batch.join("returned-jsonl.original")).unwrap();
    write_originals_with_pin(&batch, manifest, &artifact, &"0".repeat(64));
    let report =
        medsynth_validate::admit::run(&harness.opts(harness.config(true), &sources_path()))
            .unwrap();
    let result = outcome(&report, "hyperagent-mcq-0");
    assert_eq!((result.outcome, result.stage), (Outcome::Rejected, Some(0)));
    assert!(result.reasons[0].contains("pin differs from the exported pack"));
}

#[test]
fn rewritten_anchor_receipts_cannot_replace_the_exported_registry_snapshot() {
    let mut harness = smoke_fixture("hyperagent-registry-drift");
    harness.index();
    let path = harness.dir.join("sources-edited.json");
    let manifest_path = harness.dir.join("batch/manifest.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    let receipts = manifest["anchor_receipts"].as_array_mut().unwrap();
    let source_id = receipts
        .iter()
        .find(|receipt| receipt["record_id"] == "hyperagent-mcq-0")
        .and_then(|receipt| receipt["source_id"].as_str())
        .unwrap()
        .to_owned();
    let registry = fs::read_to_string(sources_path()).unwrap();
    let (edited, digest) = edit_source_entry(&registry, &source_id);
    fs::write(&path, edited).unwrap();
    for receipt in receipts
        .iter_mut()
        .filter(|receipt| receipt["source_id"] == source_id)
    {
        receipt["registry_entry_sha256"] = json!(digest);
    }
    let on_disk: Registry = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let updated_entry = find_source_entry(&on_disk, &source_id);
    let expected_digest = sha256_hex(updated_entry.get().as_bytes());
    for receipt in receipts
        .iter()
        .filter(|receipt| receipt["record_id"] == "hyperagent-mcq-0")
    {
        let entry = find_source_entry(&on_disk, receipt["source_id"].as_str().unwrap());
        assert_eq!(
            receipt["registry_entry_sha256"],
            sha256_hex(entry.get().as_bytes())
        );
    }
    assert_eq!(digest, expected_digest);
    fs::write(manifest_path, manifest.to_string()).unwrap();

    let opts = harness.opts(harness.config(true), &path);
    let report = harness.settle(&opts, &Overrides::default());
    let held = outcome(&report, "hyperagent-mcq-0");
    assert_eq!((held.outcome, held.stage), (Outcome::Held, Some(3)));
    assert!(
        held.reasons[0].contains("source registry differs from the exported Hyperagent task pack")
    );
    assert!(report.review.results.is_empty());
}

fn find_source_entry<'a>(registry: &'a Registry, source_id: &str) -> &'a RawValue {
    registry
        .sources
        .iter()
        .find(|raw| {
            let value: Value = serde_json::from_str(raw.get()).unwrap();
            value["source_id"] == source_id
        })
        .unwrap()
}

fn edit_source_entry(original: &str, source_id: &str) -> (String, String) {
    let parsed: Registry = serde_json::from_str(original).unwrap();
    let entry = find_source_entry(&parsed, source_id).get();
    let mut updated: Value = serde_json::from_str(entry).unwrap();
    updated["title"] = json!("Changed source title");
    let updated = updated.to_string();
    (
        original.replacen(entry, &updated, 1),
        sha256_hex(updated.as_bytes()),
    )
}

#[test]
fn preserved_pack_must_match_the_returned_model() {
    assert_pack_mismatch(
        "model",
        |pack| pack["model"] = json!("Kimi K3"),
        "wrong channel or model",
    );
}

#[test]
fn preserved_pack_must_match_returned_task_ids_and_formats() {
    assert_pack_mismatch(
        "id",
        |pack| pack["tasks"][0]["id"] = json!("missing-task"),
        "task set differs",
    );
    assert_pack_mismatch(
        "format",
        |pack| pack["tasks"][0]["format"] = json!("case_vignette"),
        "task set differs",
    );
}

#[test]
fn preserved_pack_must_match_taxonomy_and_authorize_anchors() {
    assert_pack_mismatch(
        "domain",
        |pack| pack["tasks"][0]["domain"] = json!("different"),
        "taxonomy or versions differ",
    );
    assert_pack_mismatch(
        "version",
        |pack| pack["record_versions"]["taxonomy_version"] = json!("0.0"),
        "taxonomy or versions differ",
    );
    assert_pack_mismatch(
        "anchors",
        |pack| pack["tasks"][0]["anchors"] = json!([]),
        "anchor outside its task",
    );
}

#[test]
fn preserved_pack_must_match_the_returned_prompt_version() {
    assert_pack_mismatch(
        "prompt-version",
        |pack| pack["provenance"]["prompt_version"] = json!("fixture-other-prompt-v2"),
        "prompt version differs from task pack",
    );
}

#[test]
fn replay_enforces_the_preserved_record_token_budget() {
    assert_pack_mismatch(
        "record-token-limit",
        |pack| pack["max_output_tokens_per_record"] = json!(1),
        "exceeds the task pack token budget",
    );
}

#[test]
fn replay_checks_pack_provenance_identity() {
    assert_pack_mismatch(
        "pack-provenance-model",
        |pack| pack["provenance"]["model"] = json!("Kimi K3"),
        "provenance has the wrong generator or model",
    );
    assert_pack_mismatch(
        "pack-template-version",
        |pack| pack["provenance"]["template_version"] = json!("fixture-template"),
        "must not carry a template version",
    );
}

fn assert_pack_mismatch(name: &str, edit: impl FnOnce(&mut Value), expected: &str) {
    let harness = smoke_fixture(name);
    let batch = harness.dir.join("batch");
    let manifest = serde_json::from_slice(&fs::read(batch.join("manifest.json")).unwrap()).unwrap();
    let artifact = fs::read(batch.join("returned-jsonl.original")).unwrap();
    let mut pack =
        serde_json::from_slice(&fs::read(batch.join("task-pack.original")).unwrap()).unwrap();
    edit(&mut pack);
    write_exchange(&batch, manifest, &artifact, &pack);
    let error = medsynth_validate::admit::run(&harness.opts(harness.config(true), &sources_path()))
        .unwrap_err();
    assert!(error.contains(expected), "{error}");
}

#[test]
fn replay_rejects_six_drafts_with_an_uneven_format_distribution() {
    let harness = smoke_fixture_with_counts("hyperagent-unbalanced-formats", [3, 2, 1]);
    let opts = harness.opts(harness.config(true), &sources_path());
    let error = medsynth_validate::admit::run(&opts).unwrap_err();
    assert!(
        error.contains("requires exactly two mcq records"),
        "{error}"
    );
}
