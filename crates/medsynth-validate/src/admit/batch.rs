//! Loading a draft batch: the manifest sidecar plus the record files.
//!
//! A batch directory is what `medsynth-generate` writes — a `manifest.json`
//! plus one `<format>.jsonl` shard per format — or, for tests and staged
//! sets like the gold seeds, a plain directory of records (`<format>.jsonl`
//! shards or `<format>/*.json` files) with no manifest at all.

use std::collections::BTreeMap;
use std::{fs, io};

use medsynth_schema::hyperagent::{
    MAX_EXCHANGE_BYTES, Receipt, ReturnedManifest, ReturnedRow, read_exchange_bytes,
};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::Format;

mod pack;

use pack::{HyperagentPack, check_pack_tasks};

use super::hash::{normalize_newlines, sha256_hex, sha256_str};

const HYPERAGENT_ORIGINALS: [(&str, &str); 4] = [
    ("task_pack_sha256", "task-pack.original"),
    ("artifact_sha256", "returned-jsonl.original"),
    ("returned_manifest_sha256", "returned-manifest.original"),
    ("operator_receipt_sha256", "operator-receipt.original"),
];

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

impl Batch {
    /// Load a batch directory. Malformed or unclassifiable record files are
    /// hard errors — an admission gate must never skip a file silently.
    pub fn load(dir: &Path) -> Result<Self, String> {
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
        let mut files = Vec::new();
        walk(dir, dir, &mut |rel| {
            files.push(rel.to_path_buf());
            Ok(())
        })
        .map_err(|e| format!("cannot scan {}: {e}", dir.display()))?;
        files.sort();

        let mut records = Vec::new();
        for file in files {
            records.extend(load_record_file(&dir.join(&file), &file)?);
        }
        Self::from_records(dir, manifest, records)
    }

    /// Lineage takes the three bounded shards written by the smoke importer.
    pub(super) fn load_hyperagent_lineage(dir: &Path, manifest: Value) -> Result<Self, String> {
        check_manifest_sections(Some(&manifest), &dir.join("manifest.json"))?;
        let formats = Format::all();
        let names = formats.map(|format| format!("{}.jsonl", format.slug()));
        check_lineage_directory(dir, &names)
            .map_err(|e| format!("cannot scan {}: {e}", dir.display()))?;

        let mut records = Vec::new();
        let mut shard_bytes = 0;
        for (format, name) in formats.into_iter().zip(names) {
            let bytes = read_evidence_file(&dir.join(&name)).map_err(|e| format!("{name}: {e}"))?;
            shard_bytes += bytes.len() as u64;
            if shard_bytes > MAX_EXCHANGE_BYTES {
                return Err("Hyperagent shards exceed the exchange byte limit".to_owned());
            }
            let text = String::from_utf8(bytes).map_err(|e| format!("{name}: {e}"))?;
            if text.lines().take(3).count() != 2 {
                return Err(format!("{name}: expected two Hyperagent drafts"));
            }
            records.extend(parse_record_file(Path::new(&name), format, text)?);
        }
        Self::from_records(dir, Some(manifest), records)
    }

    fn from_records(
        dir: &Path,
        manifest: Option<Value>,
        records: Vec<DraftRecord>,
    ) -> Result<Self, String> {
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

    pub(super) fn manifest(&self) -> Option<&Value> {
        self.manifest.as_ref()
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
    parse_record_file(rel, format, text)
}

fn parse_record_file(rel: &Path, format: Format, text: String) -> Result<Vec<DraftRecord>, String> {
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

fn check_lineage_directory(dir: &Path, shards: &[String]) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let expected = name == "manifest.json"
            || shards.iter().any(|shard| name == shard.as_str())
            || HYPERAGENT_ORIGINALS
                .iter()
                .any(|(_, original)| name == *original);
        if !expected {
            return Err(io::Error::other(format!(
                "unexpected Hyperagent batch entry: {}",
                name.to_string_lossy()
            )));
        }
        require_regular_evidence(&entry.metadata()?, &entry.path())?;
    }
    Ok(())
}

fn walk(
    root: &Path,
    dir: &Path,
    visit: &mut impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            walk(root, &path, visit)?;
            continue;
        }

        let rel = path.strip_prefix(root).unwrap_or(&path);
        let is_record = matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("json") | Some("jsonl")
        ) && !is_sidecar(rel);
        if !is_record {
            continue;
        }
        if !file_type.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("record is not a regular file: {}", rel.display()),
            ));
        }
        visit(rel)?;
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

/// Check the directory entry before opening it, then validate the opened file.
pub(super) fn read_evidence_file(path: &Path) -> io::Result<Vec<u8>> {
    require_regular_evidence(&fs::symlink_metadata(path)?, path)?;
    read_exchange_bytes(open_evidence_file(path)?, path)
}

fn open_evidence_file(path: &Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A FIFO replacement must not block the open before we inspect the fd.
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    require_regular_evidence(&file.metadata()?, path)?;
    Ok(file)
}

fn require_regular_evidence(metadata: &fs::Metadata, path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "evidence is a reparse point",
            ));
        }
    }
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("not a regular file: {}", path.display()),
        ));
    }
    Ok(())
}

fn load_originals(dir: &Path, manifest: &Value) -> Result<BTreeMap<&'static str, Vec<u8>>, String> {
    HYPERAGENT_ORIGINALS
        .into_iter()
        .map(|(field, filename)| {
            let original =
                read_evidence_file(&dir.join(filename)).map_err(|e| format!("{filename}: {e}"))?;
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
        if raw.contains('\r') {
            return Err(
                "original Hyperagent record contains an embedded carriage return".to_owned(),
            );
        }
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

#[cfg(all(test, unix))]
mod tests {
    use std::process::{self, Command};

    use super::*;

    #[test]
    fn lineage_refuses_a_fifo_named_like_an_import_shard() {
        let dir = std::env::temp_dir().join(format!("medsynth-lineage-fifo-{}", process::id()));
        fs::create_dir(&dir).unwrap();
        let names =
            ["mcq.jsonl", "case_vignette.jsonl", "tutoring_example.jsonl"].map(str::to_owned);
        let fifo = Command::new("mkfifo")
            .arg(dir.join(&names[0]))
            .output()
            .unwrap();
        assert!(fifo.status.success(), "{fifo:?}");
        for name in &names[1..] {
            fs::write(dir.join(name), b"").unwrap();
        }

        // Check discovery alone so even a regression can never open the FIFO.
        let result = check_lineage_directory(&dir, &names);
        fs::remove_dir_all(dir).unwrap();
        let error = result.unwrap_err();
        assert!(error.to_string().contains("not a regular file:"), "{error}");
    }

    #[test]
    fn evidence_open_does_not_follow_a_replacement_symlink() {
        let dir = std::env::temp_dir().join(format!("medsynth-lineage-link-{}", process::id()));
        fs::create_dir(&dir).unwrap();
        let shard = dir.join("mcq.jsonl");
        let target = dir.join("other.jsonl");
        fs::write(&shard, b"").unwrap();
        require_regular_evidence(&fs::symlink_metadata(&shard).unwrap(), &shard).unwrap();
        fs::rename(&shard, &target).unwrap();
        std::os::unix::fs::symlink(&target, &shard).unwrap();
        let result = open_evidence_file(&shard);
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(result.unwrap_err().raw_os_error(), Some(libc::ELOOP));
    }
}
