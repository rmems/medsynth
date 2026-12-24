//! Loading a draft batch: the manifest sidecar plus the record files.
//!
//! A batch directory is what `medsynth-generate` writes — a `manifest.json`
//! plus one `<format>.jsonl` shard per format — or, for tests and staged
//! sets like the gold seeds, a plain directory of records (`<format>.jsonl`
//! shards or `<format>/*.json` files) with no manifest at all.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use medsynth_schema::hyperagent::{Receipt, ReturnedManifest, ReturnedRow, read_exchange_file};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::Format;

use super::hash::{normalize_newlines, sha256_hex, sha256_str};

/// One parsed record in the batch.
#[derive(Debug)]
pub struct DraftRecord {
    /// Record file path relative to the batch directory, for reports.
    pub path: PathBuf,
    /// 1-based line inside a `.jsonl` shard, or `None` for `.json` files.
    pub line: Option<usize>,
    /// The record format, from its directory or shard name.
    pub format: Format,
    /// The parsed record.
    pub value: Value,
    /// The exact record text — one compact JSON line for `.jsonl` records,
    /// the whole file for `.json` records. Content hashes cover this.
    pub raw: String,
}

impl DraftRecord {
    /// The record's `id` field, or a placeholder when unreadable.
    pub fn record_id(&self) -> String {
        self.value
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("<no-id>")
            .to_owned()
    }

    /// SHA-256 of the raw record text — the digest `rights_envelopes[].content_sha256`
    /// and `records[].sha256` pin in a #8 manifest.
    pub fn content_sha256(&self) -> String {
        sha256_str(&normalize_newlines(&self.raw))
    }
}

/// A loaded batch: the records plus the manifest's verification-relevant
/// views (record entries, rights envelopes, anchor receipts).
#[derive(Debug)]
pub struct Batch {
    /// The batch id: `manifest.batch_id` when present, else derived from the
    /// sorted record ids so re-runs of the same drafts stay identifiable.
    pub batch_id: String,
    pub records: Vec<DraftRecord>,
    manifest: Option<Value>,
    pub(super) hyperagent_pack: Option<HyperagentPackPins>,
}

#[derive(Debug, serde::Deserialize)]
pub(super) struct HyperagentPackPins {
    pub(super) pin_entry_sha256: String,
    pub(super) sources_sha256: String,
}

#[derive(serde::Deserialize)]
struct HyperagentPack {
    channel: String,
    model: String,
    tasks: Vec<HyperagentTask>,
    record_versions: HyperagentRecordVersions,
    max_output_tokens_per_record: u32,
    provenance: HyperagentPackProvenance,
    #[serde(flatten)]
    pins: HyperagentPackPins,
}

#[derive(serde::Deserialize)]
struct HyperagentPackProvenance {
    prompt_version: String,
    generator: String,
    model: String,
    template_version: Option<String>,
}

#[derive(serde::Deserialize)]
struct HyperagentTask {
    id: String,
    format: String,
    domain: String,
    subdomain: String,
    tier: String,
    anchors: Vec<HyperagentAnchor>,
}

#[derive(serde::Deserialize)]
struct HyperagentRecordVersions {
    taxonomy_version: String,
    contract_version: String,
}

#[derive(serde::Deserialize)]
struct HyperagentAnchor {
    source_id: String,
    locator: String,
}

impl Batch {
    /// Load a batch directory. Malformed or unclassifiable record files are
    /// hard errors — an admission gate must never skip a file silently.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let mut files = Vec::new();
        walk(dir, dir, &mut files).map_err(|e| format!("cannot scan {}: {e}", dir.display()))?;
        files.sort();

        let manifest_path = dir.join("manifest.json");
        let manifest = match fs::read_to_string(&manifest_path) {
            Ok(text) => Some(
                serde_json::from_str::<Value>(&text)
                    .map_err(|e| format!("{}: {e}", manifest_path.display()))?,
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("cannot read {}: {e}", manifest_path.display())),
        };
        check_manifest_sections(manifest.as_ref(), &manifest_path)?;

        let mut records = Vec::new();
        for file in files {
            let rel = file.strip_prefix(dir).unwrap_or(&file).to_path_buf();
            records.extend(load_record_file(&file, &rel)?);
        }

        let hyperagent_pack = check_hyperagent_originals(dir, manifest.as_ref(), &records)?;

        let batch_id = manifest
            .as_ref()
            .and_then(|m| m["batch_id"].as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                let mut ids: Vec<&str> = records
                    .iter()
                    .filter_map(|r| r.value["id"].as_str())
                    .collect();
                ids.sort_unstable();
                format!("batch-{}", &sha256_str(&ids.join("\n"))[..16])
            });
        // The id names output files (`data/<format>/<batch_id>.jsonl`),
        // so it must be a single safe path component.
        let safe_id = !batch_id.is_empty()
            && !matches!(batch_id.as_str(), "." | "..")
            && batch_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
        if !safe_id {
            return Err(format!("batch_id `{batch_id}` is not usable as a filename"));
        }
        Ok(Self {
            batch_id,
            records,
            manifest,
            hyperagent_pack,
        })
    }

    pub(super) fn hyperagent_model(&self) -> Option<&str> {
        let manifest = self.manifest.as_ref()?;
        (manifest["channel"] == "hyperagent").then_some(())?;
        manifest["model"].as_str()
    }

    pub(super) fn hyperagent_run_id(&self) -> Option<&str> {
        self.hyperagent_model()?;
        self.manifest.as_ref()?["run_id"]
            .as_str()
            .filter(|id| !id.trim().is_empty())
    }

    pub fn has_manifest(&self) -> bool {
        self.manifest.is_some()
    }

    /// The `records[]` manifest entry for a record id, when the batch has
    /// a manifest that lists it.
    pub fn record_entry(&self, record_id: &str) -> Option<&Value> {
        self.manifest.as_ref()?["records"]
            .as_array()?
            .iter()
            .find(|e| e["id"].as_str() == Some(record_id))
    }

    /// The `rights_envelopes[]` entry for a record id, when present.
    pub fn rights_envelope(&self, record_id: &str) -> Option<&Value> {
        self.manifest.as_ref()?["rights_envelopes"]
            .as_array()?
            .iter()
            .find(|e| e["record_id"].as_str() == Some(record_id))
    }

    /// Whether the manifest carries an `anchor_receipts` section at all —
    /// receipt checks apply only when it does.
    pub fn has_anchor_receipts(&self) -> bool {
        self.manifest
            .as_ref()
            .is_some_and(|m| m["anchor_receipts"].as_array().is_some())
    }

    /// The `anchor_receipts[]` entries matching one record + anchor.
    pub fn anchor_receipt<'a>(
        &'a self,
        record_id: &str,
        source_id: &str,
        locator: &str,
    ) -> Option<&'a Value> {
        self.manifest.as_ref()?["anchor_receipts"]
            .as_array()?
            .iter()
            .find(|e| {
                e["record_id"].as_str() == Some(record_id)
                    && e["source_id"].as_str() == Some(source_id)
                    && e["locator"].as_str() == Some(locator)
            })
    }
}

/// Parse one record file: every line of a `.jsonl` shard, or the whole
/// file for a `.json` record.
fn load_record_file(file: &Path, rel: &Path) -> Result<Vec<DraftRecord>, String> {
    let Some(format) = format_of(rel) else {
        return Err(format!(
            "{}: record file lives outside a format directory \
             (mcq/ case_vignette/ tutoring_example/) and is not a \
             <format>.jsonl shard",
            rel.display()
        ));
    };
    let text =
        fs::read_to_string(file).map_err(|e| format!("cannot read {}: {e}", rel.display()))?;
    if !rel.extension().is_some_and(|e| e == "jsonl") {
        let value = serde_json::from_str(&text)
            .map_err(|e| format!("{}: invalid JSON: {e}", rel.display()))?;
        return Ok(vec![DraftRecord {
            path: rel.to_path_buf(),
            line: None,
            format,
            value,
            raw: text,
        }]);
    }
    text.lines()
        .enumerate()
        .map(|(idx, raw)| {
            if raw.trim().is_empty() {
                return Err(format!(
                    "{}:{}: blank line in JSONL shard",
                    rel.display(),
                    idx + 1
                ));
            }
            let value = serde_json::from_str(raw)
                .map_err(|e| format!("{}:{}: invalid JSON: {e}", rel.display(), idx + 1))?;
            Ok(DraftRecord {
                path: rel.to_path_buf(),
                line: Some(idx + 1),
                format,
                value,
                raw: raw.to_owned(),
            })
        })
        .collect()
}

/// Whether a batch-relative path classifies a record file: the first
/// component that is a format slug, or the file stem for a top-level
/// `<format>.jsonl` shard.
fn format_of(rel: &Path) -> Option<Format> {
    for component in rel.components() {
        if let Some(format) = Format::all()
            .into_iter()
            .find(|f| Some(f.slug()) == component.as_os_str().to_str())
        {
            return Some(format);
        }
    }
    rel.file_stem()
        .and_then(|s| s.to_str())
        .and_then(|stem| Format::all().into_iter().find(|f| f.slug() == stem))
}

/// Manifest-level integrity checks beyond JSON syntax. A present-but-
/// malformed `anchor_receipts` section must never read as an absent one
/// — `has_anchor_receipts` gates the drift check on it being an array.
fn check_manifest_sections(manifest: Option<&Value>, path: &Path) -> Result<(), String> {
    let malformed = manifest.is_some_and(|m| {
        !m["anchor_receipts"].is_null() && m["anchor_receipts"].as_array().is_none()
    });
    if malformed {
        return Err(format!(
            "{}: `anchor_receipts` must be an array",
            path.display()
        ));
    }
    Ok(())
}

/// Files that are never records even though they end in `.json`.
pub(super) fn is_sidecar(rel: &Path) -> bool {
    let Some(name) = rel.file_name().and_then(|n| n.to_str()) else {
        return true;
    };
    // Admission logs are `.json`; the prefix rule must never swallow a
    // `.jsonl` shard — `admission-log-<x>` is a legal batch id, and its
    // shard has to stay visible to the published-corpus scan.
    if name.starts_with("admission-log") && rel.extension().and_then(|e| e.to_str()) == Some("json")
    {
        return true;
    }
    // `manifest.json`/`config.json` are records only inside a format
    // directory — anywhere else (batch root, a settings/ subdir) they are
    // sidecars, since they could never parse as a record there anyway.
    let in_format_dir = rel
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .is_some_and(|dir| crate::Format::all().iter().any(|f| f.slug() == dir));
    (!in_format_dir && ["manifest.json", "config.json"].contains(&name))
        || ["-manifest.json", ".request.json", ".response.json"]
            .iter()
            .any(|s| name.ends_with(s))
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            walk(root, &path, out)?;
        } else {
            let rel = path.strip_prefix(root).unwrap_or(&path);
            let is_record = matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("json") | Some("jsonl")
            ) && !is_sidecar(rel);
            if is_record {
                out.push(path);
            }
        }
    }
    Ok(())
}

fn check_hyperagent_originals(
    dir: &Path,
    manifest: Option<&Value>,
    records: &[DraftRecord],
) -> Result<Option<HyperagentPackPins>, String> {
    let Some(manifest) = manifest.filter(|m| m["channel"] == "hyperagent") else {
        return Ok(None);
    };
    let model = manifest["model"].as_str().unwrap_or_default();
    let mixed = records.iter().any(|record| {
        let provenance = &record.value["provenance"];
        provenance["model"] != model || provenance["generator"] != "teacher-hyperagent-v1"
    });
    let known_model = medsynth_schema::teacher_pin::HYPERAGENT_MODELS.contains(&model);
    if !known_model || mixed {
        return Err("invalid or mixed Hyperagent smoke batch".to_owned());
    }
    for format in Format::all() {
        if records
            .iter()
            .filter(|record| record.format == format)
            .count()
            != 2
        {
            return Err(format!(
                "Hyperagent smoke replay requires exactly two {} records",
                format.slug()
            ));
        }
    }
    let originals = load_originals(dir, manifest)?;
    check_return_metadata(manifest, model, &originals)?;
    match_return_rows(records, model, &originals["artifact_sha256"])?;
    let pack: HyperagentPack = serde_json::from_slice(&originals["task_pack_sha256"])
        .map_err(|e| format!("invalid original Hyperagent task pack: {e}"))?;
    check_pack_tasks(&pack, model, records)?;
    Ok(Some(pack.pins))
}

fn check_pack_tasks(
    pack: &HyperagentPack,
    model: &str,
    records: &[DraftRecord],
) -> Result<(), String> {
    if [pack.channel.as_str(), pack.model.as_str()] != ["hyperagent", model] {
        return Err("original Hyperagent task pack has the wrong channel or model".to_owned());
    }
    let provenance = &pack.provenance;
    if [provenance.generator.as_str(), provenance.model.as_str()]
        != ["teacher-hyperagent-v1", model]
    {
        return Err(
            "original Hyperagent task pack provenance has the wrong generator or model".to_owned(),
        );
    }
    if provenance.template_version.is_some() {
        return Err("original Hyperagent task pack must not carry a template version".to_owned());
    }
    let tasks: BTreeSet<_> = pack
        .tasks
        .iter()
        .map(|task| (task.id.clone(), task.format.as_str()))
        .collect();
    let returned: BTreeSet<_> = records
        .iter()
        .map(|record| (record.record_id(), record.format.slug()))
        .collect();
    if pack.tasks.len() != records.len() || tasks != returned {
        return Err(
            "original Hyperagent task set differs from returned record IDs or formats".to_owned(),
        );
    }
    for record in records {
        let id = record.record_id();
        let task = pack
            .tasks
            .iter()
            .find(|task| task.id == id)
            .ok_or_else(|| format!("missing Hyperagent task for {id}"))?;
        check_pack_record(task, pack, record)?;
        if medsynth_schema::hyperagent::count_tokens(&record.raw)
            > pack.max_output_tokens_per_record
        {
            return Err(format!(
                "Hyperagent draft {id} exceeds the task pack token budget"
            ));
        }
    }
    Ok(())
}

fn check_pack_record(
    task: &HyperagentTask,
    pack: &HyperagentPack,
    record: &DraftRecord,
) -> Result<(), String> {
    if record.value["provenance"]["prompt_version"] != pack.provenance.prompt_version.as_str() {
        return Err(format!(
            "Hyperagent draft {} prompt version differs from task pack",
            task.id
        ));
    }
    if !record.value["provenance"]["template_version"].is_null() {
        return Err(format!(
            "Hyperagent draft {} must not carry a template version",
            task.id
        ));
    }
    let versions = &pack.record_versions;
    let expected = [
        ("domain", &task.domain),
        ("subdomain", &task.subdomain),
        ("tier", &task.tier),
        ("taxonomy_version", &versions.taxonomy_version),
        ("contract_version", &versions.contract_version),
    ];
    if expected
        .iter()
        .any(|(field, value)| record.value[*field] != value.as_str())
    {
        return Err(format!(
            "Hyperagent draft {} taxonomy or versions differ from task pack",
            task.id
        ));
    }
    let allowed: BTreeSet<_> = task
        .anchors
        .iter()
        .map(|anchor| (anchor.source_id.as_str(), anchor.locator.as_str()))
        .collect();
    let blocks = super::claims::claim_blocks(record);
    if blocks
        .iter()
        .flat_map(|block| &block.anchors)
        .any(|(source, locator)| !allowed.contains(&(source.as_str(), locator.as_str())))
    {
        return Err(format!(
            "Hyperagent draft {} cites an anchor outside its task",
            task.id
        ));
    }
    Ok(())
}

fn load_originals(dir: &Path, manifest: &Value) -> Result<BTreeMap<&'static str, Vec<u8>>, String> {
    [
        ("task_pack_sha256", "task-pack.original"),
        ("artifact_sha256", "returned-jsonl.original"),
        ("returned_manifest_sha256", "returned-manifest.original"),
        ("operator_receipt_sha256", "operator-receipt.original"),
    ]
    .into_iter()
    .map(|(field, filename)| {
        let original =
            read_exchange_file(&dir.join(filename)).map_err(|e| format!("{filename}: {e}"))?;
        if manifest[field].as_str() != Some(sha256_hex(&original).as_str()) {
            return Err(format!("{filename}: original digest differs from manifest"));
        }
        Ok((field, original))
    })
    .collect()
}

fn check_return_metadata(
    manifest: &Value,
    model: &str,
    originals: &BTreeMap<&str, Vec<u8>>,
) -> Result<(), String> {
    let receipt: Receipt = serde_json::from_slice(&originals["operator_receipt_sha256"])
        .map_err(|e| format!("invalid original Hyperagent operator receipt: {e}"))?;
    let returned: ReturnedManifest = serde_json::from_slice(&originals["returned_manifest_sha256"])
        .map_err(|e| format!("invalid original Hyperagent returned manifest: {e}"))?;
    let identity = [receipt.channel.as_str(), returned.channel.as_str()] == ["hyperagent"; 2];
    let model_bound = [receipt.model.as_str(), returned.model.as_str()] == [model; 2];
    let capture_bound =
        receipt.valid_capture_time() && manifest["captured_at"] == receipt.captured_at;
    let run_bound = manifest["run_id"].as_str() == receipt.run_id.as_deref();
    if [identity, model_bound, capture_bound, run_bound].contains(&false) {
        return Err(
            "Hyperagent originals disagree with batch identity or capture metadata".to_owned(),
        );
    }
    let receipt_hashes = [
        ("task_pack_sha256", &receipt.task_pack_sha256),
        ("artifact_sha256", &receipt.artifact_sha256),
        ("returned_manifest_sha256", &receipt.manifest_sha256),
    ];
    let receipt_matches = receipt_hashes
        .iter()
        .all(|(field, hash)| manifest[field].as_str() == Some(hash.as_str()));
    let return_matches = [returned.task_pack_sha256, returned.artifact_sha256]
        == [receipt.task_pack_sha256, receipt.artifact_sha256];
    if [receipt_matches, return_matches, returned.count == 6].contains(&false) {
        return Err(
            "Hyperagent receipt and returned manifest disagree with original hashes or count"
                .to_owned(),
        );
    }
    Ok(())
}

fn match_return_rows(records: &[DraftRecord], model: &str, artifact: &[u8]) -> Result<(), String> {
    let mut shards: BTreeMap<_, _> = records
        .iter()
        .map(|record| (record.record_id(), record.raw.as_str()))
        .collect();
    if shards.len() != records.len() {
        return Err("duplicate Hyperagent shard record ID".to_owned());
    }
    let original =
        std::str::from_utf8(artifact).map_err(|e| format!("invalid Hyperagent JSONL: {e}"))?;
    for line in original.lines() {
        let row: ReturnedRow = serde_json::from_str(line)
            .map_err(|e| format!("invalid original Hyperagent row: {e}"))?;
        if [row.channel.as_str(), row.model.as_str()] != ["hyperagent", model] {
            return Err("original Hyperagent row has the wrong channel or model".to_owned());
        }
        let raw = row.record.get();
        let record: Value = serde_json::from_str(raw)
            .map_err(|e| format!("invalid original Hyperagent record: {e}"))?;
        let matched = record["id"].as_str().and_then(|id| shards.remove(id));
        if matched != Some(raw) {
            return Err("Hyperagent shard differs from original returned row".to_owned());
        }
    }
    if !shards.is_empty() {
        return Err("Hyperagent shard is missing from the original return".to_owned());
    }
    Ok(())
}
