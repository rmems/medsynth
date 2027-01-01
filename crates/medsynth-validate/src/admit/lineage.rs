//! Read-only verification of recorded direct-Hyperagent evidence.

use std::path::Path;

use anyhow::{Context, Result, ensure};
use medsynth_schema::hyperagent::Receipt;
use serde::Serialize;
use serde_json::Value;

use super::batch::{Batch, read_evidence_file};
use super::envelope::{check_hyperagent_pin, hyperagent_identity_error};
use super::hash::sha256_hex;
use super::teachers::TeacherPinRegistry;

/// A receipt for the MedSynth archive. This type carries only lineage metadata.
#[derive(Debug, Serialize)]
pub struct HyperagentLineage {
    version: u32,
    status: &'static str,
    reason: &'static str,
    channel: String,
    model: String,
    batch_id: String,
    run_id: String,
    captured_at: String,
    batch_manifest_sha256: String,
    operator_receipt_sha256: String,
    task_pack_sha256: String,
    artifact_sha256: String,
    returned_manifest_sha256: String,
    rights_pin_entry_sha256: String,
    rights_envelope_count: usize,
}

/// Verify a quarantined import against the operator's separately captured
/// receipt and the trusted teacher registry for this run.
pub fn validate_hyperagent_lineage(
    dir: &Path,
    operator_receipt: &Path,
    teachers: &Path,
) -> Result<HyperagentLineage> {
    let manifest_bytes = read_evidence_file(&dir.join("manifest.json"))
        .context("cannot read imported batch manifest")?;
    let manifest: Value =
        serde_json::from_slice(&manifest_bytes).context("invalid imported batch manifest")?;
    ensure!(
        manifest["channel"] == "hyperagent" && manifest["manifest_version"] == 1,
        "expected a version 1 direct-Hyperagent batch manifest"
    );
    check_direct_metadata(&manifest)?;

    let receipt_bytes =
        read_evidence_file(operator_receipt).context("cannot read independent operator receipt")?;
    let receipt_hash = sha256_hex(&receipt_bytes);
    ensure!(
        manifest["operator_receipt_sha256"] == receipt_hash.as_str(),
        "independent operator receipt digest differs from the imported batch"
    );
    let receipt: Receipt =
        serde_json::from_slice(&receipt_bytes).context("invalid independent operator receipt")?;
    let run_id = receipt
        .run_id
        .filter(|id| !id.is_empty() && id.trim() == id && !id.chars().any(char::is_control))
        .context("operator receipt requires a non-empty captured drafting run ID without padding or controls")?;

    // The normal batch loader checks the preserved receipt and return against
    // these same manifest bytes, and replays the pack and exact returned rows.
    let batch = Batch::load_hyperagent_lineage(dir, manifest).map_err(anyhow::Error::msg)?;
    let artifact_prefix = receipt
        .artifact_sha256
        .get(..20)
        .context("invalid operator receipt artifact digest")?;
    ensure!(
        batch.batch_id == format!("hyperagent-{artifact_prefix}"),
        "Hyperagent batch ID does not match the original artifact digest"
    );
    let manifest = batch
        .manifest()
        .context("missing Hyperagent batch manifest")?;
    let pack = batch
        .hyperagent_pack
        .as_ref()
        .context("missing Hyperagent pack")?;
    let registry_bytes =
        read_evidence_file(teachers).context("cannot read teacher pin registry")?;
    let registry_text =
        std::str::from_utf8(&registry_bytes).context("invalid teacher registry encoding")?;
    let registry =
        TeacherPinRegistry::parse(teachers, registry_text).map_err(anyhow::Error::msg)?;
    check_rights(&batch, manifest, &registry, &receipt.model)?;

    Ok(HyperagentLineage {
        version: 1,
        status: "held_metadata_only",
        reason: "no_bound_engineering_session",
        channel: receipt.channel,
        model: receipt.model,
        batch_id: batch.batch_id,
        run_id,
        captured_at: receipt.captured_at,
        batch_manifest_sha256: sha256_hex(&manifest_bytes),
        operator_receipt_sha256: receipt_hash,
        task_pack_sha256: receipt.task_pack_sha256,
        artifact_sha256: receipt.artifact_sha256,
        returned_manifest_sha256: receipt.manifest_sha256,
        rights_pin_entry_sha256: pack.pin_entry_sha256.clone(),
        rights_envelope_count: batch.records.len(),
    })
}

fn check_rights(
    batch: &Batch,
    manifest: &Value,
    registry: &TeacherPinRegistry,
    model: &str,
) -> Result<()> {
    // Equal counts plus a matching entry and envelope for every distinct replay
    // record exclude duplicates, missing entries, and orphaned envelopes.
    for field in ["records", "rights_envelopes"] {
        ensure!(
            manifest[field].as_array().map(Vec::len) == Some(batch.records.len()),
            "Hyperagent manifest needs one {field} entry per replayed record"
        );
    }
    for record in &batch.records {
        let id = record.record_id();
        let entry = batch
            .record_entry(&id)
            .context("missing Hyperagent manifest record")?;
        let envelope = batch
            .rights_envelope(&id)
            .context("missing Hyperagent rights envelope")?;
        let provenance = &record.value["provenance"];
        for metadata in [entry, envelope, &record.value, provenance] {
            check_direct_metadata(metadata)?;
        }
        if let Some(reason) = hyperagent_identity_error(model, entry, envelope, provenance) {
            anyhow::bail!("{reason}");
        }
        ensure!(
            entry["lane"] == "teacher"
                && entry["format"] == record.format.slug()
                && entry["sha256"] == record.content_sha256().as_str(),
            "Hyperagent manifest record does not match the replayed draft"
        );
        check_hyperagent_pin(batch, registry, record, envelope).map_err(anyhow::Error::msg)?;
    }
    Ok(())
}

fn check_direct_metadata(entry: &Value) -> Result<()> {
    ensure!(
        [
            "serving_vendor",
            "served_model",
            "session_id",
            "session_file",
            "session_sha256",
            "raw_trace_id",
            "response_sha256",
        ]
        .iter()
        .all(|field| entry[*field].is_null()),
        "direct-Hyperagent lineage cannot verify serving-provider or session claims"
    );
    Ok(())
}
