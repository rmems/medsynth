//! Validate replay records against the preserved Hyperagent task pack.

use std::collections::BTreeSet;

use super::{DraftRecord, HyperagentPackPins};
use crate::admit::claims;

#[derive(serde::Deserialize)]
pub(super) struct HyperagentPack {
    channel: String,
    model: String,
    tasks: Vec<HyperagentTask>,
    record_versions: HyperagentRecordVersions,
    max_output_tokens_per_record: u32,
    provenance: HyperagentPackProvenance,
    #[serde(flatten)]
    pub(super) pins: HyperagentPackPins,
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

pub(super) fn check_pack_tasks(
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
    let blocks = claims::claim_blocks(record);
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
