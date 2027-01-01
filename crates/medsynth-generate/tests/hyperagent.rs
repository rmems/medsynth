mod common;

use std::fs;
use std::path::Path;

use medsynth_generate::hash::sha256_hex;
use medsynth_generate::hyperagent::{export, import};
use medsynth_schema::teacher_pin::HYPERAGENT_MODELS;
use serde_json::{Value, json};

use common::{TempDir, smoke_paths, workspace_root};

const MODEL: &str = "Mistral Large 4";

#[test]
fn shared_approval_covers_exact_roster() {
    let root = workspace_root();
    let temp = TempDir::new("roster");
    let paths = smoke_paths(
        temp.path(),
        &root.join("drafts/hyperagent-smoke/config.json"),
    );
    for model in [
        "Auto",
        "Deepseek V4.1 Flash",
        "fallback",
        "deepseek/deepseek-v4.1-flash-1017",
        "Kimi K3 + Kimi K2.6",
    ] {
        let error = export(&paths, model, &temp.path().join("pack")).unwrap_err();
        assert!(error.to_string().contains("unknown Hyperagent model"));
    }
    for (index, model) in HYPERAGENT_MODELS.iter().enumerate() {
        let path = temp.path().join(format!("pack-{index}"));
        export(&paths, model, &path).unwrap();
        assert_eq!(common::read_json(&path)["model"], *model);
    }
}

fn files(dir: &Path, pack_digest: &str, rows: &str, manifest: &Value) {
    let manifest = serde_json::to_vec_pretty(manifest).unwrap();
    fs::write(dir.join("returned.jsonl"), rows).unwrap();
    fs::write(dir.join("returned-manifest.json"), &manifest).unwrap();
    fs::write(dir.join("operator-receipt.json"), json!({
        "channel": "hyperagent", "model": MODEL, "task_pack_sha256": pack_digest,
        "artifact_sha256": sha256_hex(rows.as_bytes()), "manifest_sha256": sha256_hex(&manifest),
        "captured_at": "2026-12-17T00:00:00Z", "run_id": "offline-fixture",
    }).to_string()).unwrap();
}

#[test]
fn originals_round_trip_and_invalid_returns_leave_no_batch() {
    let root = workspace_root();
    let temp = TempDir::new("exchange");
    let dir = temp.path();
    let paths = smoke_paths(dir, &root.join("drafts/hyperagent-smoke/config.json"));
    let pack_path = dir.join("task-pack.json");
    let digest = export(&paths, MODEL, &pack_path).unwrap();
    let pack = common::read_json(&pack_path);
    let rows = returned_rows(&root, &pack);
    let original_rows = rows.join("\r\n") + "\r\n";
    let mut manifest = json!({
        "channel": "hyperagent", "model": MODEL, "task_pack_sha256": digest,
        "artifact_sha256": sha256_hex(original_rows.as_bytes()), "count": 6,
    });
    files(dir, &digest, &original_rows, &manifest);
    let good = dir.join("good");
    import(&paths, MODEL, dir, &good).unwrap();
    assert_originals_preserved(dir, &good, &original_rows);

    let bad = dir.join("bad");
    let reject = |reason: &str| {
        let error = import(&paths, MODEL, dir, &bad).unwrap_err();
        assert!(format!("{error:#}").contains(reason), "{error:#}");
        assert!(!bad.exists());
    };
    fs::write(dir.join("returned.jsonl"), "tampered").unwrap();
    reject("artifact hash mismatch");
    files(dir, &digest, &original_rows, &manifest);
    fs::write(dir.join("returned-manifest.json"), "{}").unwrap();
    reject("manifest hash mismatch");

    manifest["count"] = json!(5);
    files(dir, &digest, &original_rows, &manifest);
    reject("count mismatch");
    manifest["count"] = json!(6);
    manifest["task_pack_sha256"] = json!("wrong pack");
    files(dir, &digest, &original_rows, &manifest);
    reject("task-pack hash mismatch");
    manifest["task_pack_sha256"] = json!(digest);
    for replacement in [
        "{".to_owned(),
        rows[0].replace(MODEL, "Kimi K3"),
        rows[0].replace(MODEL, "Auto"),
        rows[0].replace(MODEL, "deepseek/deepseek-v4.1-flash-1017"),
        rows[0].replacen("\"channel\":\"hyperagent\",", "", 1),
        format!("{{\"correctness\":true,{}", &rows[0][1..]),
        format!("{{\"rights\":true,{}", &rows[0][1..]),
        format!("{{\"cost\":0,{}", &rows[0][1..]),
        format!("{{\"usage\":0,{}", &rows[0][1..]),
        format!("{{\"provider\":\"x\",{}", &rows[0][1..]),
        format!("{{\"revision\":\"x\",{}", &rows[0][1..]),
    ] {
        let artifact = format!("{replacement}\n{}\n", rows[1..].join("\n"));
        manifest["artifact_sha256"] = json!(sha256_hex(artifact.as_bytes()));
        files(dir, &digest, &artifact, &manifest);
        let reason = if replacement.contains(MODEL) || replacement == "{" {
            "invalid JSONL"
        } else {
            "channel or model mismatch"
        };
        reject(reason);
    }
    fs::write(&pack_path, b"{}").unwrap();
    reject("task-pack hash mismatch");
}

fn returned_rows(root: &Path, pack: &Value) -> Vec<String> {
    let mut rows = Vec::new();
    let evidence = pack["evidence"].as_array().unwrap();
    for task in pack["tasks"].as_array().unwrap() {
        let format = task["format"].as_str().unwrap();
        let gold = fs::read_to_string(root.join(format!("data/gold/{format}.jsonl"))).unwrap();
        let mut record = gold
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .find(|row| {
                ["domain", "subdomain", "tier"]
                    .iter()
                    .all(|key| row[key] == task[key])
            })
            .unwrap();
        let passage_id = task["evidence_ids"][0].as_str().unwrap();
        let passage = evidence
            .iter()
            .find(|passage| passage["passage_id"] == passage_id)
            .unwrap();
        let pair = (
            passage["source_id"].as_str().unwrap().to_owned(),
            passage["locator"].as_str().unwrap().to_owned(),
        );
        rewrite_anchors(&mut record, &pair);
        record["id"] = task["id"].clone();
        record["taxonomy_version"] = pack["record_versions"]["taxonomy_version"].clone();
        record["contract_version"] = pack["record_versions"]["contract_version"].clone();
        record["provenance"] = pack["provenance"].clone();
        record["verification_status"] = json!("unverified");
        rows.push(json!({ "channel": "hyperagent", "model": MODEL, "record": record }).to_string());
    }
    rows
}

fn rewrite_anchors(value: &mut Value, pair: &(String, String)) {
    match value {
        Value::Object(map) => {
            if map.contains_key("source_id") && map.contains_key("locator") {
                map.insert("source_id".into(), json!(pair.0));
                map.insert("locator".into(), json!(pair.1));
            }
            for child in map.values_mut() {
                rewrite_anchors(child, pair);
            }
        }
        Value::Array(items) => {
            for item in items {
                rewrite_anchors(item, pair);
            }
        }
        _ => {}
    }
}

fn assert_originals_preserved(dir: &Path, good: &Path, original_rows: &str) {
    assert_eq!(
        fs::read(good.join("returned-jsonl.original")).unwrap(),
        original_rows.as_bytes()
    );
    assert_eq!(
        fs::read(good.join("returned-manifest.original")).unwrap(),
        fs::read(dir.join("returned-manifest.json")).unwrap()
    );
    let local = common::read_json(&good.join("manifest.json"));
    assert_eq!(local["records"].as_array().unwrap().len(), 6);
    assert_eq!(local["rights_envelopes"].as_array().unwrap().len(), 6);
    assert!(!local["anchor_receipts"].as_array().unwrap().is_empty());
}

#[test]
fn export_checks_pin_and_pack_budget() {
    let root = workspace_root();
    let default = root.join("drafts/hyperagent-smoke/config.json");
    let temp = TempDir::new("pack-limits");
    let mut config = common::read_json(&default);
    let out = temp.path().join("pack.json");
    for (field, value, expected) in [
        (
            "pin_id",
            json!("deepseek-v4.1-flash-openrouter"),
            "configured teacher pin",
        ),
        ("max_prompt_tokens", json!(1), "exceeds max_prompt_tokens"),
    ] {
        let old = std::mem::replace(&mut config["teacher"][field], value);
        let config_path = common::write_config(&temp, &config);
        let paths = smoke_paths(temp.path(), &config_path);
        let error = export(&paths, MODEL, &out).unwrap_err();
        assert!(error.to_string().contains(expected), "{error:#}");
        assert!(!out.exists());
        config["teacher"][field] = old;
    }
}

#[test]
fn import_bounds_artifact_and_checks_operator_timestamp() {
    use medsynth_schema::hyperagent::MAX_EXCHANGE_BYTES;

    let root = workspace_root();
    let temp = TempDir::new("artifact-limits");
    let dir = temp.path();
    let paths = smoke_paths(dir, &root.join("drafts/hyperagent-smoke/config.json"));
    let out = dir.join("batch");
    let digest = export(&paths, MODEL, &dir.join("task-pack.json")).unwrap();
    files(dir, &digest, "", &json!({}));
    let receipt_path = dir.join("operator-receipt.json");
    let mut receipt = common::read_json(&receipt_path);
    receipt["captured_at"] = json!("unknown");
    fs::write(&receipt_path, receipt.to_string()).unwrap();
    let error = import(&paths, MODEL, dir, &out).unwrap_err();
    assert!(error.to_string().contains("RFC 3339"));
    files(dir, &digest, "", &json!({}));
    fs::File::options()
        .write(true)
        .open(dir.join("returned.jsonl"))
        .unwrap()
        .set_len(MAX_EXCHANGE_BYTES + 1)
        .unwrap();
    let error = import(&paths, MODEL, dir, &out).unwrap_err();
    assert!(error.to_string().contains("exchange byte limit"));
    assert!(!out.exists());
}

#[cfg(unix)]
#[test]
fn output_parent_symlink_cannot_redirect_into_protected_data() {
    let root = workspace_root();
    let temp = TempDir::new("linked-output");
    let mut paths = smoke_paths(
        temp.path(),
        &root.join("drafts/hyperagent-smoke/config.json"),
    );
    let drafts = temp.path().join("drafts");
    paths.data = temp.path().join("data");
    let protected = paths.data.join("gold");
    fs::create_dir_all(protected.join("near-miss")).unwrap();
    fs::create_dir(&drafts).unwrap();
    std::os::unix::fs::symlink(protected.join("near-miss"), drafts.join("link")).unwrap();
    let redirected = drafts.join("link/../smoke");
    let export_error = export(&paths, MODEL, &redirected).unwrap_err();
    let import_error = import(&paths, MODEL, &drafts, &redirected).unwrap_err();
    assert!(export_error.to_string().contains("refusing to write"));
    assert!(import_error.to_string().contains("refusing to write"));
    assert!(!protected.join("smoke").exists());
}

#[test]
fn exporter_refuses_a_pack_the_reader_cannot_load() {
    use medsynth_schema::hyperagent::MAX_EXCHANGE_BYTES;

    let root = workspace_root();
    let config = root.join("drafts/hyperagent-smoke/config.json");
    let temp = TempDir::new("pack-byte-limit");
    let mut paths = smoke_paths(temp.path(), &config);
    let schemas = temp.path().join("schemas");
    fs::create_dir(&schemas).unwrap();
    for entry in fs::read_dir(&paths.schemas).unwrap() {
        let entry = entry.unwrap();
        if entry.path().extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let mut schema = common::read_json(&entry.path());
        schema["description"] = json!("x".repeat(MAX_EXCHANGE_BYTES as usize));
        fs::write(schemas.join(entry.file_name()), schema.to_string()).unwrap();
    }
    paths.schemas = schemas;
    let out = temp.path().join("pack");
    let error = export(&paths, MODEL, &out).unwrap_err();
    assert!(
        error.to_string().contains("exchange byte limit"),
        "{error:#}"
    );
    assert!(!out.exists());
}
