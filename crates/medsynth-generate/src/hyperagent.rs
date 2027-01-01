//! Offline exchange of one six-task, single-model Hyperagent smoke batch.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, ensure};
use medsynth_schema::hyperagent::{Receipt, ReturnedManifest, ReturnedRow, read_exchange_file};
use medsynth_schema::teacher_pin::{
    HYPERAGENT_MODELS, TeacherPinEntry, ensure_unique_pin_ids, parse_teacher_pin_entries,
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::batch::{BatchPlan, PlanPaths, check_output_dir, load_plan};
use crate::config::Lane;
use crate::evidence::{EvidenceBundle, QualifiedPassage};
use crate::format::Format;
use crate::hash::sha256_hex;
use crate::manifest::{AnchorReceipt, anchor_receipts};
use crate::matrix::{domain_slug, tier_slug};
use crate::validate::{ExpectedProvenance, ValidationContext, parse_typed};

const CHANNEL: &str = "hyperagent";
const INSTRUCTIONS: &str = "Select the exact pack model. Disable Auto and fallback. Stop if the model changes. Return one compact JSONL row per task with exactly channel, model, and record. Use the task's format schema and prescribed identity, taxonomy, and record_versions. Use both version values even for an unverified draft. Leave verification_status unverified. Treat answer keys as proposals for independent review. Cite only the source_id and locator pairs of the evidence passages listed for the task; every clinical claim block needs an anchor that its passage actually supports, and claims without supporting evidence must be omitted. Do not paste or closely paraphrase passage text into the record. Use fictional patients and observations. Do not copy or paraphrase exam, question-bank, textbook, or published case material. Do not provide correctness, rights, cost, usage, provider, or revision attestations. Compute artifact_sha256 using a file tool on the exact returned JSONL bytes. Return a separate JSON manifest with exactly channel, model, task_pack_sha256, artifact_sha256, and count.";

#[derive(Serialize)]
struct Task {
    id: String,
    format: Format,
    domain: String,
    subdomain: String,
    tier: String,
    /// Ids into the pack's shared evidence table.
    evidence_ids: Vec<String>,
}

impl Task {
    fn check_taxonomy(&self, record: &Value) -> Result<()> {
        let taxonomy = [
            ("domain", &self.domain),
            ("subdomain", &self.subdomain),
            ("tier", &self.tier),
        ];
        ensure!(
            taxonomy
                .iter()
                .all(|(field, expected)| record[field] == expected.as_str()),
            "{}: taxonomy differs from task",
            self.id
        );
        Ok(())
    }
}

struct Exchange {
    plan: BatchPlan,
    pin: TeacherPinEntry,
    tasks: Vec<Task>,
    /// Qualified passages used by at least one task, keyed by passage id.
    evidence: BTreeMap<String, QualifiedPassage>,
    evidence_sha256: String,
    pack: Vec<u8>,
}

fn smoke_selection<'a>(
    plan: &'a BatchPlan,
    pin: &TeacherPinEntry,
) -> Result<&'a crate::config::TeacherSelection> {
    let config = &plan.config;
    ensure!(
        config
            .cells
            .iter()
            .all(|cell| cell.max_output_tokens.is_none()),
        "Hyperagent smoke packs require a single teacher.max_output_tokens budget"
    );
    let selection = config
        .teacher
        .as_ref()
        .context("missing smoke prompt configuration")?;
    ensure!(
        selection.pin_id == pin.pin_id,
        "configured teacher pin must match the selected Hyperagent smoke pin"
    );
    Ok(selection)
}

fn exchange(paths: &PlanPaths, model: &str) -> Result<Exchange> {
    ensure!(
        HYPERAGENT_MODELS.contains(&model),
        "unknown Hyperagent model label: {model:?}"
    );
    let entries = parse_teacher_pin_entries(fs::read_to_string(&paths.teachers)?);
    ensure_unique_pin_ids(&entries)?;
    let mut matches = entries
        .into_iter()
        .filter(|pin| pin.permits_hyperagent_smoke(model));
    let pin = matches
        .next()
        .ok_or_else(|| anyhow!("{model}: missing MedSynth Hyperagent channel smoke approval"))?;
    ensure!(
        matches.next().is_none(),
        "{model}: ambiguous Hyperagent smoke pin"
    );

    let plan = load_plan(paths, None)?;
    let selection = smoke_selection(&plan, &pin)?;
    let evidence = plan.evidence.as_ref().ok_or_else(|| {
        anyhow!("teacher task-pack export requires a qualified source evidence bundle (--evidence)")
    })?;
    let evidence_sha256 = evidence.sha256.clone();
    let (tasks, used_evidence) = smoke_tasks(&plan, &pin, model, evidence)?;
    let schemas: BTreeMap<_, Value> = Format::all()
        .into_iter()
        .map(|format| {
            let file = paths.schemas.join(format!("{}.v1.json", format.slug()));
            Ok((format, serde_json::from_slice(&fs::read(file)?)?))
        })
        .collect::<Result<_>>()?;
    let evidence_list: Vec<_> = used_evidence.values().collect();
    let pack = json!({
        "version": 2, "channel": CHANNEL, "model": model,
        "instructions": INSTRUCTIONS,
        "record_versions": {
            "taxonomy_version": crate::TAXONOMY_VERSION,
            "contract_version": crate::CONTRACT_VERSION,
        },
        "provenance": {
            "generator": "teacher-hyperagent-v1", "model": model,
            "prompt_version": selection.prompt_version, "template_version": null
        },
        "sources_sha256": plan.registry.file_sha256, "taxonomy_sha256": plan.matrix.sha256,
        "evidence_sha256": evidence_sha256,
        "pin_entry_sha256": pin.entry_sha256, "config_sha256": plan.config_sha256,
        "max_output_tokens_per_record": selection.max_output_tokens,
        "evidence": evidence_list,
        "tasks": tasks, "schemas": schemas,
    });
    let mut pack = serde_json::to_vec_pretty(&pack)?;
    pack.push(b'\n');
    ensure!(
        pack.len() as u64 <= medsynth_schema::hyperagent::MAX_EXCHANGE_BYTES,
        "Hyperagent task pack exceeds the exchange byte limit"
    );
    let text = std::str::from_utf8(&pack)?;
    ensure!(
        crate::teacher::count_tokens(text) <= selection.max_prompt_tokens,
        "Hyperagent task pack exceeds max_prompt_tokens"
    );
    Ok(Exchange {
        plan,
        pin,
        tasks,
        evidence: used_evidence,
        evidence_sha256,
        pack,
    })
}

fn smoke_tasks(
    plan: &BatchPlan,
    pin: &TeacherPinEntry,
    model: &str,
    evidence: &EvidenceBundle,
) -> Result<(Vec<Task>, BTreeMap<String, QualifiedPassage>)> {
    let mut counts = BTreeMap::new();
    let mut tasks = Vec::new();
    let mut used_evidence: BTreeMap<String, QualifiedPassage> = BTreeMap::new();
    for cell in &plan.config.cells {
        ensure!(
            cell.lane == Lane::Teacher && (1..=2).contains(&cell.count),
            "smoke requires teacher cells of one or two tasks"
        );
        ensure!(
            super::batch::smoke_budget_allows(plan, cell),
            "smoke exceeds the cell attempt budget"
        );
        let count = counts.entry(cell.format).or_insert(0);
        ensure!(
            *count + cell.count <= 2,
            "smoke requires exactly two tasks per format"
        );
        let passages = evidence.for_subdomain(cell.subdomain_slug());
        ensure!(
            !passages.is_empty(),
            "smoke cell {} / {} has no qualified source evidence",
            cell.format.slug(),
            cell.subdomain_slug()
        );
        let evidence_ids: Vec<String> = passages
            .iter()
            .map(|passage| passage.passage_id.clone())
            .collect();
        for passage in passages {
            used_evidence
                .entry(passage.passage_id.clone())
                .or_insert_with(|| passage.clone());
        }
        for _ in 0..cell.count {
            *count += 1;
            let identity = format!(
                "{model}\n{}\n{}\n{}\n{}\n{}\n{}",
                pin.entry_sha256,
                plan.config_sha256,
                plan.registry.file_sha256,
                evidence.sha256,
                cell.format,
                evidence_ids.join(",")
            );
            tasks.push(Task {
                id: format!(
                    "hyperagent-{}-{}",
                    &sha256_hex(identity.as_bytes())[..20],
                    count
                ),
                format: cell.format,
                domain: domain_slug(cell.domain).into(),
                subdomain: cell.subdomain_slug().into(),
                tier: tier_slug(cell.tier).into(),
                evidence_ids: evidence_ids.clone(),
            });
        }
    }
    ensure!(
        tasks.len() == 6,
        "smoke requires exactly two tasks per format"
    );
    Ok((tasks, used_evidence))
}

fn resolved_output(paths: &PlanPaths, out: &Path) -> Result<PathBuf> {
    let name = out
        .file_name()
        .context("Hyperagent output must name a new file or directory")?;
    let parent = out
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = parent
        .canonicalize()
        .context("Hyperagent output requires an existing parent")?;
    let resolved = parent.join(name);
    check_output_dir(paths, &resolved)?;
    Ok(resolved)
}

/// Write a task pack once and return its exact-byte SHA-256.
pub fn export(paths: &PlanPaths, model: &str, out: &Path) -> Result<String> {
    let out = resolved_output(paths, out)?;
    let exchange = exchange(paths, model)?;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(out)?
        .write_all(&exchange.pack)?;
    Ok(sha256_hex(&exchange.pack))
}

/// Validate all inputs before creating a fresh, admission-ready draft directory.
pub fn import(paths: &PlanPaths, model: &str, input: &Path, out: &Path) -> Result<()> {
    let out = resolved_output(paths, out)?;
    let exchange = exchange(paths, model)?;
    let files = ReturnedFiles::load(input, model, &exchange.pack)?;
    let batch = parse_rows(&exchange, model, &files)?;
    files.write_batch(&out, batch)
}

struct ReturnedFiles {
    pack: Vec<u8>,
    receipt_bytes: Vec<u8>,
    receipt: Receipt,
    manifest: Vec<u8>,
    artifact: Vec<u8>,
    returned: ReturnedManifest,
}

impl ReturnedFiles {
    fn load(input: &Path, model: &str, expected_pack: &[u8]) -> Result<Self> {
        let pack = read_exchange_file(&input.join("task-pack.json"))?;
        ensure!(
            pack == expected_pack,
            "task-pack hash mismatch against current pinned inputs"
        );
        let receipt_bytes = read_exchange_file(&input.join("operator-receipt.json"))?;
        let receipt: Receipt = serde_json::from_slice(&receipt_bytes)?;
        ensure!(
            receipt.channel == CHANNEL && receipt.model == model,
            "operator receipt channel or model mismatch"
        );
        ensure!(
            receipt.valid_capture_time(),
            "operator receipt captured_at must be an RFC 3339 timestamp"
        );
        let manifest = read_exchange_file(&input.join("returned-manifest.json"))?;
        let artifact = read_exchange_file(&input.join("returned.jsonl"))?;
        let pack_hash = sha256_hex(&pack);
        let manifest_hash = sha256_hex(&manifest);
        let artifact_hash = sha256_hex(&artifact);
        ensure!(
            receipt.task_pack_sha256 == pack_hash,
            "operator receipt task-pack hash mismatch"
        );
        ensure!(
            receipt.manifest_sha256 == manifest_hash,
            "returned manifest hash mismatch"
        );
        ensure!(
            receipt.artifact_sha256 == artifact_hash,
            "returned artifact hash mismatch"
        );
        let returned: ReturnedManifest = serde_json::from_slice(&manifest)?;
        ensure!(
            returned.channel == CHANNEL && returned.model == model,
            "returned manifest channel or model mismatch"
        );
        ensure!(
            returned.task_pack_sha256 == pack_hash,
            "returned manifest task-pack hash mismatch"
        );
        ensure!(
            returned.artifact_sha256 == artifact_hash,
            "returned manifest artifact hash mismatch"
        );
        Ok(Self {
            pack,
            receipt_bytes,
            receipt,
            manifest,
            artifact,
            returned,
        })
    }

    fn write_batch(self, out: &Path, batch: ImportedBatch) -> Result<()> {
        let ReturnedFiles {
            pack,
            receipt_bytes,
            receipt,
            manifest,
            artifact,
            returned,
            ..
        } = self;
        let pack_hash = returned.task_pack_sha256;
        let artifact_hash = returned.artifact_sha256;
        let local_manifest = json!({
            "manifest_version": 1, "batch_id": format!("hyperagent-{}", &artifact_hash[..20]),
            "channel": CHANNEL, "model": receipt.model, "task_pack_sha256": pack_hash,
            "artifact_sha256": artifact_hash, "returned_manifest_sha256": receipt.manifest_sha256,
            "operator_receipt_sha256": sha256_hex(&receipt_bytes),
            "captured_at": receipt.captured_at, "run_id": receipt.run_id,
            "evidence_sha256": batch.evidence_sha256,
            "evidence": batch.evidence,
            "records": batch.records, "anchor_receipts": batch.receipts,
            "rights_envelopes": batch.envelopes,
        });
        fs::create_dir(out)
            .context("import requires a fresh output directory with an existing parent")?;
        let result = (|| -> Result<()> {
            for (file, bytes) in [
                ("task-pack.original", pack.as_slice()),
                ("operator-receipt.original", receipt_bytes.as_slice()),
                ("returned-manifest.original", manifest.as_slice()),
                ("returned-jsonl.original", artifact.as_slice()),
            ] {
                fs::write(out.join(file), bytes)?;
            }
            for (format, shard) in batch.shards {
                fs::write(out.join(format!("{}.jsonl", format.slug())), shard)?;
            }
            fs::write(
                out.join("manifest.json"),
                serde_json::to_vec_pretty(&local_manifest)?,
            )?;
            Ok(())
        })();
        if result.is_err() {
            // Only remove the fresh directory created by this import.
            let _ = fs::remove_dir_all(out);
        }
        result
    }
}

fn parse_rows(exchange: &Exchange, model: &str, files: &ReturnedFiles) -> Result<ImportedBatch> {
    let lines: Vec<_> = std::str::from_utf8(&files.artifact)?
        .lines()
        .take(exchange.tasks.len() + 1)
        .collect();
    ensure!(
        files.returned.count == lines.len() && lines.len() == exchange.tasks.len(),
        "returned draft count mismatch"
    );

    let mut batch = ImportedBatch::default();
    let mut remaining: BTreeMap<_, _> = exchange
        .tasks
        .iter()
        .map(|task| (task.id.as_str(), task))
        .collect();
    for (index, line) in lines.into_iter().enumerate() {
        let row: ReturnedRow = serde_json::from_str(line)
            .with_context(|| format!("invalid JSONL row {}", index + 1))?;
        ensure!(
            row.channel == CHANNEL && row.model == model,
            "row {} channel or model mismatch",
            index + 1
        );
        let raw = row.record.get();
        ensure!(
            !raw.contains('\r'),
            "row {} contains an embedded carriage return",
            index + 1
        );
        let value: Value = serde_json::from_str(raw)?;
        let task = value["id"]
            .as_str()
            .and_then(|id| remaining.remove(id))
            .context("unexpected or duplicate task id")?;
        task.check_taxonomy(&value)?;
        batch.add(exchange, task, &row)?;
    }
    batch.evidence_sha256 = exchange.evidence_sha256.clone();
    batch.evidence = exchange
        .evidence
        .values()
        .map(|passage| {
            json!({
                "passage_id": passage.passage_id,
                "source_id": passage.source_id,
                "locator": passage.locator,
                "sha256": passage.sha256,
            })
        })
        .collect();

    Ok(batch)
}

#[derive(Default)]
struct ImportedBatch {
    shards: BTreeMap<Format, String>,
    records: Vec<Value>,
    envelopes: Vec<Value>,
    receipts: Vec<AnchorReceipt>,
    evidence_sha256: String,
    evidence: Vec<Value>,
}

impl ImportedBatch {
    fn add(&mut self, exchange: &Exchange, task: &Task, row: &ReturnedRow<'_>) -> Result<()> {
        let raw = row.record.get();
        let model = row.model.as_str();
        let plan = &exchange.plan;
        let pin = &exchange.pin;
        let selection = plan
            .config
            .teacher
            .as_ref()
            .context("missing smoke prompt configuration")?;
        let allowlist: BTreeSet<_> = task
            .evidence_ids
            .iter()
            .map(|passage_id| {
                exchange
                    .evidence
                    .get(passage_id)
                    .map(QualifiedPassage::anchor_pair)
                    .with_context(|| {
                        format!(
                            "{}: task cites evidence passage `{passage_id}` not in the pack",
                            task.id
                        )
                    })
            })
            .collect::<Result<_>>()?;
        let context = ValidationContext {
            expected: ExpectedProvenance::Hyperagent {
                model,
                prompt_version: &selection.prompt_version,
            },
            registry: &plan.registry,
            anchor_allowlist: Some(&allowlist),
        };
        ensure!(
            crate::teacher::count_tokens(raw) <= selection.max_output_tokens,
            "{}: record exceeds smoke token budget",
            task.id
        );
        plan.validator
            .validate_raw(task.format, raw, &context)
            .map_err(|errors| anyhow!("{}: {}", task.id, errors.join("; ")))?;
        let record =
            parse_typed(task.format, raw).map_err(|errors| anyhow!("{}", errors.join("; ")))?;
        self.receipts.extend(
            anchor_receipts(&task.id, &record.anchors(), &plan.registry).map_err(|e| anyhow!(e))?,
        );
        let sha = sha256_hex(raw.as_bytes());
        self.records.push(json!({
            "id": task.id, "lane": "teacher", "channel": CHANNEL, "model": model,
            "format": task.format, "sha256": sha,
        }));
        self.envelopes.push(json!({
            "record_id": task.id, "channel": CHANNEL, "route": CHANNEL,
            "model_id": model, "teacher_variant": model, "pin_id": pin.pin_id,
            "pin_entry": pin.entry_text, "pin_entry_sha256": pin.entry_sha256,
            "content_sha256": sha,
        }));
        let shard = self.shards.entry(task.format).or_default();
        shard.push_str(raw);
        shard.push('\n');
        Ok(())
    }
}
