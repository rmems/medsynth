//! Shared test helpers.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use medsynth_generate::batch::{
    BatchOutput, ExecuteOptions, LaneFilter, PlanPaths, execute, load_plan,
};
use medsynth_generate::teacher::{PreparedTeacher, TeacherClient, TeacherError};
use serde_json::Value;

pub fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .to_path_buf()
}

pub fn plan_paths(config: &Path) -> PlanPaths {
    let root = workspace_root();
    PlanPaths {
        config: config.to_path_buf(),
        evidence: None,
        taxonomy: root.join("docs/taxonomy.md"),
        sources: root.join("docs/sources.json"),
        teachers: root.join("docs/teachers.md"),
        schemas: root.join("schemas"),
        gold: root.join("data/gold"),
        data: root.join("data"),
    }
}

/// Write a test-only evidence bundle for `(passage_id, source_id, locator,
/// subdomains)` rows. Passage texts are synthetic test fixtures, never real
/// source text.
pub fn write_test_evidence(
    path: &Path,
    registry_path: &Path,
    rows: &[(&str, &str, &str, &[&str])],
) -> PathBuf {
    use medsynth_generate::SourceRegistry;
    use medsynth_generate::hash::sha256_str;
    let registry = SourceRegistry::load(registry_path).unwrap();
    let passages: Vec<Value> = rows
        .iter()
        .map(|(passage_id, source_id, locator, subdomains)| {
            let entry = registry.get(source_id).unwrap();
            let text = format!(
                "Test fixture passage only for {passage_id} (synthetic text, not source text): {source_id} {locator}."
            );
            serde_json::json!({
                "passage_id": passage_id,
                "source_id": source_id,
                "locator": locator,
                "subdomains": subdomains,
                "text": text,
                "sha256": sha256_str(&text),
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
                    "registry_entry_sha256": entry.sha256,
                },
            })
        })
        .collect();
    let bundle = serde_json::json!({"evidence_version": 1, "passages": passages});
    std::fs::write(path, serde_json::to_string_pretty(&bundle).unwrap()).unwrap();
    path.to_path_buf()
}

/// The default smoke config's cells, wired to a test evidence bundle covering
/// its subdomains from a current registry source.
pub fn smoke_paths(dir: &Path, config: &Path) -> PlanPaths {
    let mut paths = plan_paths(config);
    let evidence = dir.join("evidence.json");
    write_test_evidence(
        &evidence,
        &paths.sources,
        &[
            (
                "ev-animal-structure",
                "boundless-anatomy-physiology-2018",
                "sec21.4A:lungs",
                &["animal_structure"],
            ),
            (
                "ev-gastrointestinal",
                "boundless-anatomy-physiology-2018",
                "sec22.7F:bile",
                &["gastrointestinal"],
            ),
        ],
    );
    paths.evidence = Some(evidence);
    paths
}

pub fn sample_config() -> PathBuf {
    workspace_root().join("drafts/sample-batch/config.json")
}

pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "medsynth-gen-{prefix}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

pub fn write_config(dir: &TempDir, value: &Value) -> PathBuf {
    let path = dir.path().join("config.json");
    std::fs::write(&path, serde_json::to_string_pretty(value).unwrap()).unwrap();
    path
}

pub fn run_all(plan: &medsynth_generate::BatchPlan) -> BatchOutput {
    let factory = |_: &PreparedTeacher| -> Result<Box<dyn TeacherClient>, TeacherError> {
        Err(TeacherError::Parse(
            "tests must inject a fake teacher client".into(),
        ))
    };
    let options = ExecuteOptions {
        lane_filter: LaneFilter::All,
        teacher_client_factory: &factory,
    };
    execute(plan, &options).unwrap()
}

pub fn load_sample_plan() -> medsynth_generate::BatchPlan {
    load_plan(&plan_paths(&sample_config()), None).unwrap()
}

pub fn read_json(path: &Path) -> Value {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

pub fn read_jsonl(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
