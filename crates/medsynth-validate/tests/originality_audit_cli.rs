//! End-to-end originality-audit CLI controls for RM-2632.

use std::fs;
use std::path::{Path, PathBuf};

use medsynth_validate::originality_audit::DEFAULT_OVERLAP_THRESHOLD;
use serde_json::json;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn temp_root() -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "medsynth-originality-cli-toys-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir(&path).expect("create report directory");
    path
}

#[test]
fn cli_flags_authored_exact_and_near_controls_for_each_format() {
    let fixtures = workspace_root().join("fixtures/originality-controls");
    let scratch = temp_root();
    let run = |report_path: &Path, threshold: Option<f64>| {
        let mut command =
            std::process::Command::new(env!("CARGO_BIN_EXE_medsynth-originality-audit"));
        command
            .arg("--root")
            .arg(&fixtures)
            .args(["--records", "records", "--references", "references.jsonl"])
            .arg("--report")
            .arg(report_path);
        if let Some(threshold) = threshold {
            command
                .arg("--overlap-threshold")
                .arg(threshold.to_string());
        }
        let output = command.output().expect("run originality audit CLI");
        assert_eq!(output.status.code(), Some(1));
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("release-blocking originality flag(s)"),
            "{:?}",
            output
        );
        fs::read(report_path).expect("read CLI report")
    };
    let first = run(&scratch.join("first.json"), None);
    assert_eq!(
        first,
        run(&scratch.join("second.json"), None),
        "identical inputs must produce identical reports"
    );

    let report: serde_json::Value = serde_json::from_slice(&first).expect("parse CLI report");
    assert_eq!(report["inputs"]["records"], 9);
    let flags = report["flags"].as_array().unwrap();
    assert_eq!(flags.len(), 6);
    let strict: serde_json::Value =
        serde_json::from_slice(&run(&scratch.join("exact-only.json"), Some(1.0)))
            .expect("parse exact-only CLI report");
    let strict_flags = strict["flags"].as_array().unwrap();
    assert_eq!(strict_flags.len(), 3);
    for reference in ["toy-kite", "toy-clock", "toy-puzzle"] {
        let control = ToyControl { reference };
        control.assert_overlap(flags, false);
        control.assert_overlap(strict_flags, true);
    }
}

struct ToyControl {
    reference: &'static str,
}

impl ToyControl {
    fn assert_overlap(&self, flags: &[serde_json::Value], exact_only: bool) {
        let reference = self.reference;
        let suffixes: &[_] = if exact_only {
            &["exact"]
        } else {
            &["exact", "near"]
        };
        for &suffix in suffixes {
            let id = format!("{reference}-{suffix}");
            let flag = flags
                .iter()
                .find(|flag| flag["reference_id"] == reference && flag["record_ids"] == json!([id]))
                .unwrap_or_else(|| panic!("missing {id} overlap"));
            assert_eq!(flag["kind"], "external-overlap");
            assert_eq!(flag["release_blocking"], true);
            let containment = flag["containment"].as_f64().unwrap();
            if suffix == "exact" {
                assert_eq!(containment, 1.0);
            } else {
                assert!((DEFAULT_OVERLAP_THRESHOLD..1.0).contains(&containment));
            }
        }
    }
}
