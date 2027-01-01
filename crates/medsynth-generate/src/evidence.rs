//! Complete source evidence for teacher generation.
//!
//! A teacher draft may cite only source passages that have been qualified
//! against the anchor source registry: complete (never clipped), version
//! pinned, digest checked, license checked, and provenance checked. The
//! evidence bundle is an external, private input — restricted source text is
//! never committed to the repository.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::hash::{sha256_str, text_file_sha256};
use crate::registry::SourceRegistry;

/// Version of the evidence bundle format.
pub const EVIDENCE_VERSION: u32 = 1;

/// Permitted use recorded for a source passage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rights {
    /// License or rights basis, e.g. `CC BY-SA 4.0` or `public-domain`.
    pub basis: String,
    /// Whether the source permits use as teacher input.
    pub permits_teacher_input: bool,
    /// Whether derivatives may be released.
    pub permits_derivative: bool,
}

/// How a passage was obtained and which registry entry it was verified against.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub method: String,
    pub url: String,
    pub retrieved_at: String,
    /// SHA-256 of the exact `docs/sources.json` entry bytes the passage was
    /// verified against. A registry entry change makes the passage stale.
    pub registry_entry_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPassage {
    passage_id: String,
    source_id: String,
    locator: String,
    subdomains: Vec<String>,
    text: String,
    sha256: String,
    edition: String,
    complete: bool,
    rights: Rights,
    provenance: Provenance,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EvidenceFile {
    evidence_version: u32,
    passages: Vec<RawPassage>,
}

/// A source passage that passed every evidence qualification check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QualifiedPassage {
    pub passage_id: String,
    pub source_id: String,
    pub source_title: String,
    pub source_edition: String,
    pub source_year: Option<String>,
    pub locator: String,
    pub subdomains: Vec<String>,
    pub text: String,
    pub sha256: String,
    pub edition: String,
    pub rights: Rights,
    pub provenance: Provenance,
}

impl QualifiedPassage {
    /// Stable passage identity: source + locator + exact content digest.
    pub fn identity(&self) -> (&str, &str, &str) {
        (&self.source_id, &self.locator, &self.sha256)
    }

    /// The `(source_id, locator)` pair a record cites for this passage.
    pub fn anchor_pair(&self) -> (String, String) {
        (self.source_id.clone(), self.locator.clone())
    }
}

/// A qualified evidence bundle. Passages are ordered deterministically and
/// deduplicated by source passage identity and content digest.
#[derive(Debug, Clone)]
pub struct EvidenceBundle {
    /// SHA-256 of the evidence file text (LF-normalized).
    pub sha256: String,
    passages: Vec<QualifiedPassage>,
    by_id: BTreeMap<String, usize>,
}

impl EvidenceBundle {
    /// Load and qualify an evidence bundle against the source registry.
    pub fn load(path: &Path, registry: &SourceRegistry) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        let sha256 = text_file_sha256(path)
            .map_err(|error| format!("cannot hash {}: {error}", path.display()))?;
        Self::from_json_str_with_sha(&text, sha256, registry)
    }

    /// Qualify an evidence bundle from JSON text. The bundle digest is
    /// computed from the LF-normalized text.
    pub fn from_json_str(text: &str, registry: &SourceRegistry) -> Result<Self, String> {
        let normalized = crate::hash::normalize_newlines(text);
        let sha256 = sha256_str(&normalized);
        Self::from_json_str_with_sha(text, sha256, registry)
    }

    fn from_json_str_with_sha(
        text: &str,
        sha256: String,
        registry: &SourceRegistry,
    ) -> Result<Self, String> {
        let file: EvidenceFile = serde_json::from_str(text)
            .map_err(|error| format!("invalid evidence bundle: {error}"))?;
        if file.evidence_version != EVIDENCE_VERSION {
            return Err(format!(
                "unsupported evidence_version {} (expected {EVIDENCE_VERSION})",
                file.evidence_version
            ));
        }
        if file.passages.is_empty() {
            return Err("evidence bundle has no passages".to_owned());
        }

        let mut passage_ids = std::collections::BTreeSet::new();
        let mut seen_pairs: BTreeMap<(String, String), String> = BTreeMap::new();
        let mut passages = Vec::new();
        for raw in file.passages {
            let qualified = qualify(raw, registry)?;
            if !passage_ids.insert(qualified.passage_id.clone()) {
                return Err(format!("duplicate passage_id `{}`", qualified.passage_id));
            }
            let pair = qualified.anchor_pair();
            if let Some(existing_sha) = seen_pairs.get(&pair) {
                if existing_sha != &qualified.sha256 {
                    return Err(format!(
                        "passage `{}` conflicts with another entry for `{}` / `{}`: digest `{}` != `{}`",
                        qualified.passage_id, pair.0, pair.1, existing_sha, qualified.sha256
                    ));
                }
            } else {
                seen_pairs.insert(pair, qualified.sha256.clone());
            }
            passages.push(qualified);
        }

        // Deduplicate by source passage identity and stable digest, then sort
        // deterministically so pack bytes never depend on input order.
        passages.sort_by(|a, b| {
            (&a.source_id, &a.locator, &a.sha256, &a.passage_id).cmp(&(
                &b.source_id,
                &b.locator,
                &b.sha256,
                &b.passage_id,
            ))
        });
        passages.dedup_by(|a, b| a.identity() == b.identity());

        let by_id = passages
            .iter()
            .enumerate()
            .map(|(index, passage)| (passage.passage_id.clone(), index))
            .collect();
        Ok(Self {
            sha256,
            passages,
            by_id,
        })
    }

    /// Every qualified passage, in deterministic order.
    pub fn passages(&self) -> &[QualifiedPassage] {
        &self.passages
    }

    /// Qualified passages that explicitly cover `subdomain`, in deterministic
    /// order.
    pub fn for_subdomain(&self, subdomain: &str) -> Vec<&QualifiedPassage> {
        self.passages
            .iter()
            .filter(|passage| passage.subdomains.iter().any(|s| s == subdomain))
            .collect()
    }

    /// Distinct registry sources covering `subdomain`.
    pub fn source_count_for_subdomain(&self, subdomain: &str) -> usize {
        self.for_subdomain(subdomain)
            .into_iter()
            .map(|passage| passage.source_id.as_str())
            .collect::<std::collections::BTreeSet<_>>()
            .len()
    }

    /// Look up a qualified passage by its `passage_id`.
    pub fn passage(&self, passage_id: &str) -> Option<&QualifiedPassage> {
        self.by_id
            .get(passage_id)
            .map(|index| &self.passages[*index])
    }
}

fn qualify(raw: RawPassage, registry: &SourceRegistry) -> Result<QualifiedPassage, String> {
    let id = raw.passage_id.trim().to_owned();
    if id.is_empty() {
        return Err("evidence passage has a blank passage_id".to_owned());
    }
    let fail = |message: String| format!("passage `{id}`: {message}");

    if raw.source_id.trim().is_empty() {
        return Err(fail("has a blank source_id".to_owned()));
    }
    if raw.locator.trim().is_empty() {
        return Err(fail("has a blank locator".to_owned()));
    }
    if raw.text.trim().is_empty() {
        return Err(fail("has no passage text".to_owned()));
    }
    if !raw.complete {
        return Err(fail(
            "is not marked complete (truncated passages are refused)".to_owned(),
        ));
    }
    if raw.edition.trim().is_empty() {
        return Err(fail("has no edition or date".to_owned()));
    }
    if raw.subdomains.is_empty() || raw.subdomains.iter().any(|s| s.trim().is_empty()) {
        return Err(fail(
            "must name at least one non-blank subdomain".to_owned(),
        ));
    }

    let computed = sha256_str(&raw.text);
    if raw.sha256.trim().is_empty() {
        return Err(fail("has no content digest".to_owned()));
    }
    if raw.sha256 != computed {
        return Err(fail(format!(
            "has a digest mismatch: declared `{}`, computed `{computed}`",
            raw.sha256
        )));
    }

    if raw.rights.basis.trim().is_empty() {
        return Err(fail("has no rights basis".to_owned()));
    }
    if !raw.rights.permits_teacher_input || !raw.rights.permits_derivative {
        return Err(fail(
            "lacks permitted use: rights must permit teacher input and derivative use".to_owned(),
        ));
    }

    if raw.provenance.method.trim().is_empty() {
        return Err(fail("has no provenance method".to_owned()));
    }
    if raw.provenance.retrieved_at.trim().is_empty() {
        return Err(fail("has no provenance retrieval date".to_owned()));
    }
    if !is_iso_date(&raw.provenance.retrieved_at) {
        return Err(fail(format!(
            "provenance retrieved_at `{}` is not an ISO date (YYYY-MM-DD)",
            raw.provenance.retrieved_at
        )));
    }
    let url = raw.provenance.url.trim();
    if !(url.starts_with("https://") || url.starts_with("http://")) || url.len() <= "https://".len()
    {
        return Err(fail(format!(
            "provenance url `{url}` is not an http(s) URL"
        )));
    }
    if raw.provenance.registry_entry_sha256.trim().is_empty() {
        return Err(fail(
            "does not pin the registry entry digest it was verified against".to_owned(),
        ));
    }

    let Some(entry) = registry.get(&raw.source_id) else {
        return Err(fail(format!(
            "cites `{}`, which is not in the source registry",
            raw.source_id
        )));
    };
    if !entry.is_current() {
        return Err(fail(format!(
            "cites `{}`, which is `{}`, not current",
            raw.source_id, entry.status
        )));
    }
    if raw.provenance.registry_entry_sha256 != entry.sha256 {
        return Err(fail(format!(
            "pins registry entry `{}` but the current `{}` entry digest is `{}`",
            raw.provenance.registry_entry_sha256, raw.source_id, entry.sha256
        )));
    }
    check_locator(&entry.locator_convention.format, &raw.locator).map_err(|reason| {
        fail(format!(
            "locator `{}` {reason} for `{}`",
            raw.locator, raw.source_id
        ))
    })?;
    for subdomain in &raw.subdomains {
        if !entry.covers(subdomain) {
            return Err(fail(format!(
                "names subdomain `{subdomain}`, which `{}` does not cover",
                raw.source_id
            )));
        }
    }

    let mut subdomains = raw.subdomains;
    subdomains.sort();
    subdomains.dedup();
    Ok(QualifiedPassage {
        passage_id: id,
        source_id: raw.source_id,
        source_title: entry.title.clone(),
        source_edition: entry.edition.clone(),
        source_year: entry.year.clone(),
        locator: raw.locator,
        subdomains,
        text: raw.text,
        sha256: computed,
        edition: raw.edition,
        rights: raw.rights,
        provenance: raw.provenance,
    })
}

fn check_locator(convention: &str, locator: &str) -> Result<(), String> {
    let pattern = medsynth_schema::locator::pattern(convention)
        .ok_or_else(|| format!("uses unrecognized convention `{convention}`"))?;
    let validator = jsonschema::validator_for(&serde_json::json!({
        "type": "string",
        "pattern": pattern,
    }))
    .map_err(|error| format!("cannot compile locator pattern: {error}"))?;
    if validator.is_valid(&serde_json::json!(locator)) {
        Ok(())
    } else {
        Err("violates the registry convention".to_owned())
    }
}

fn is_iso_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() < 10 {
        return false;
    }
    let date = &value[..10];
    if !date.bytes().enumerate().all(|(index, byte)| match index {
        4 | 7 => byte == b'-',
        _ => byte.is_ascii_digit(),
    }) {
        return false;
    }
    let year: u32 = date[0..4].parse().unwrap_or(0);
    let month: u32 = date[5..7].parse().unwrap_or(0);
    let day: u32 = date[8..10].parse().unwrap_or(0);
    if year == 0 || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return false;
    }
    // Dates may carry an RFC 3339 time suffix; nothing after the date may be
    // arbitrary text.
    match &value[10..] {
        "" => true,
        rest => rest.starts_with('T'),
    }
}
