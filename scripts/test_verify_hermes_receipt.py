"""Offline contract tests against the actual Prometheus converter."""

import hashlib
import json
import os
import py_compile
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from verify_hermes_receipt import _replay_receipt


def digest(payload):
    return hashlib.sha256(payload).hexdigest()


class HermesReceiptTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.prometheus = Path(os.environ["MEDSYNTH_TEST_PROMETHEUS"]).resolve(strict=True)

    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.sessions = self.root / "sessions"
        self.sessions.mkdir()
        self.manifest = self.root / "manifest.json"
        self.report = self.root / "converter-report.json"
        self.trajectories = self.root / "converter-fixture.jsonl"
        self.session = self.sessions / "fictional.session.json"
        self.archive_args = ["--batch-manifest", self.manifest, "--session-root", self.sessions]

    def write_fixture(self, content="fictional-trace-content"):
        session = {
            "run_id": "fictional-run",
            "session_id": "fictional-session",
            "task_id": "fictional-task",
            "raw_trace_id": "fictional-trace",
            "completed": True,
            "partial": False,
            "messages": [{"role": "assistant", "content": content}],
        }
        self.session.write_bytes(json.dumps(session).encode())
        pin_entry = "### Pin: `fixture-pin`\n\n- **variant:** `Fixture Teacher`\n"
        pin = {
            "pin_id": "fixture-pin",
            "variant": "Fixture Teacher",
            "model_id": "deepseek/deepseek-v4.1-flash-1017",
            "route": "Hermes via OpenRouter",
            "pin_entry_sha256": digest(pin_entry.strip().encode()),
            "terms_document": "DeepSeek Open Platform Terms of Service",
            "terms_version": "fixture version",
            "terms_date": "2026-01-01",
            "terms_url": "https://example.com/synthetic-terms",
            "terms_clause": "§4.2(3): fixture clause",
            "snapshot_date": "2026-01-01",
        }
        envelope = {
            "record_id": "fictional-record",
            "teacher_variant": pin["variant"],
            "model_id": pin["model_id"],
            "route": pin["route"],
            "serving_vendor": "deepseek",
            "session_file": self.session.name,
            "session_sha256": digest(self.session.read_bytes()),
            "pin_id": pin["pin_id"],
            "pin_entry": pin_entry,
            "pin_entry_sha256": pin["pin_entry_sha256"],
            "content_sha256": digest(b"fictional educational draft"),
        }
        manifest = {
            "manifest_version": 1,
            "batch_id": "fictional-batch",
            "rights_envelopes": [envelope],
            "teacher_pin": pin,
        }
        self.manifest.write_bytes(json.dumps(manifest).encode())

    def record_report(self):
        # Only invented fixtures go through the public writing CLI in these tests.
        converter = self.prometheus / "scripts/convert_medsynth_hermes_sessions.py"
        subprocess.run(
            [sys.executable, "-B", converter, *self.archive_args,
             "--output", self.trajectories, "--report", self.report],
            check=True,
            capture_output=True,
        )
        return json.loads(self.report.read_bytes())

    def copy_prometheus_checkout(self):
        checkout = self.root / "private-prometheus-checkout"
        shutil.copytree(self.prometheus / "scripts", checkout / "scripts",
                        ignore=shutil.ignore_patterns("__pycache__"))
        shutil.copytree(self.prometheus / "schemas", checkout / "schemas")
        return checkout

    def verify(self, *, prometheus=None, extra_args=(), env=None):
        before = {path: path.read_bytes() for path in self.root.rglob("*") if path.is_file()}
        verifier = Path(__file__).resolve().with_name("verify_hermes_receipt.py")
        result = subprocess.run(
            [sys.executable, "-B", verifier, *self.archive_args, "--prometheus",
             prometheus or self.prometheus, "--recorded-report", self.report, *extra_args],
            cwd=self.root,
            env=env,
            capture_output=True,
            text=True,
        )
        after = {path: path.read_bytes() for path in self.root.rglob("*") if path.is_file()}
        self.assertEqual(before, after)
        return result

    def test_matches_real_converter_report_deterministically(self):
        self.write_fixture("fictional-trace\u2028content")
        self.assertEqual(self.record_report()["accepted_count"], 1)
        subprocess.run(
            [sys.executable, "-B", self.prometheus / "scripts/validate_jsonl.py",
             "--strict-policy", self.trajectories],
            check=True,
            capture_output=True,
        )
        result = self.verify()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        self.assertEqual(result.stdout, self.verify().stdout)
        self.assertEqual(json.loads(result.stdout), {
            "status": "verified_converter_acceptance",
            "batch_manifest_sha256": digest(self.manifest.read_bytes()),
            "converter_report_sha256": digest(self.report.read_bytes()),
            "converter_accepted_count": 1,
            "converter_refused_count": 0,
            "trajectory_jsonl_sha256": digest(self.trajectories.read_bytes()),
        })

    def test_incomplete_or_unsafe_serialization_withholds_digest(self):
        self.write_fixture()
        second_session = self.sessions / "second.session.json"
        second_session.write_bytes(self.session.read_bytes().replace(b"fictional-", b"second-"))
        manifest = json.loads(self.manifest.read_bytes())
        manifest["rights_envelopes"].append({
            **manifest["rights_envelopes"][0],
            "record_id": "second-record",
            "session_file": second_session.name,
            "session_sha256": digest(second_session.read_bytes()),
        })
        self.manifest.write_bytes(json.dumps(manifest).encode())
        self.assertEqual(self.record_report()["accepted_count"], 2)
        result = self.verify()
        self.assertEqual(result.returncode, 0, result.stderr)
        jsonl = self.trajectories.read_bytes()
        self.assertEqual(json.loads(result.stdout)["trajectory_jsonl_sha256"], digest(jsonl))
        first_line = jsonl.split(b"\n", 1)[0] + b"\n"
        cases = {
            "dropped row": first_line,
            "duplicate ID": first_line * 2,
            "blank row": first_line + b"\n",
            "missing final LF": jsonl[:-1],
            "injected secret": jsonl.replace(
                b"fictional-trace-content", b"ghp_abcdefghijklmnopqrstuvwxyz123456", 1
            ),
            "invalid event kind": jsonl.replace(b'"kind":"output"', b'"kind":"decision"', 1),
        }
        with mock.patch.object(sys, "path", [str(self.prometheus / "scripts"), *sys.path]):
            from lib import medsynth_hermes_convert

            for case, invalid_jsonl in cases.items():
                with self.subTest(case=case), mock.patch.object(
                    medsynth_hermes_convert, "_artifact_jsonl_bytes", return_value=invalid_jsonl
                ):
                    self.assertNotEqual(invalid_jsonl, jsonl)
                    receipt = _replay_receipt(self.manifest, self.sessions, self.report)
                    self.assertEqual(receipt, {
                        "status": "held",
                        "hold_reason": "strict_trajectory_policy",
                        "batch_manifest_sha256": digest(self.manifest.read_bytes()),
                        "converter_report_sha256": digest(self.report.read_bytes()),
                        "converter_accepted_count": 2,
                        "converter_refused_count": 0,
                    })

    def test_refuses_mutations_to_manifest_rights_session_and_report(self):
        self.write_fixture()
        self.assertEqual(self.record_report()["accepted_count"], 1)
        changed_rights = json.loads(self.manifest.read_bytes())
        changed_rights["rights_envelopes"][0]["serving_vendor"] = "other"
        for path, changed in (
            (self.manifest, self.manifest.read_bytes() + b"\n"),
            (self.manifest, json.dumps(changed_rights).encode()),
            (self.session, self.session.read_bytes() + b"\n"),
            (self.report, self.report.read_bytes() + b"\nprivate-marker"),
        ):
            with self.subTest(path=path.name):
                original = path.read_bytes()
                path.write_bytes(changed)
                try:
                    result = self.verify()
                    self.assertEqual(result.returncode, 2)
                    self.assertEqual(result.stdout, "")
                    self.assertEqual(
                        result.stderr.strip(),
                        "Recorded converter report differs from the offline replay.",
                    )
                finally:
                    path.write_bytes(original)

    def test_matching_secret_refusal_stays_held(self):
        self.write_fixture("Authorization: Bearer fictional-secret-do-not-echo")
        report = self.record_report()
        self.assertIn("secret_leakage", report["records"][0]["reason_codes"])
        result = self.verify()
        self.assertEqual(result.returncode, 3, result.stderr)
        self.assertEqual(result.stderr, "")
        self.assertNotIn("fictional", result.stdout)
        receipt = json.loads(result.stdout)
        self.assertEqual(receipt["converter_accepted_count"], 0)
        self.assertEqual(receipt["status"], "held")
        self.assertNotIn("trajectory_jsonl_sha256", receipt)

        report.update(accepted_count=1, refused_count=0)
        report["records"][0].update(status="accepted", reason_codes=[])
        forged = json.dumps(report, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
        self.report.write_bytes((forged + "\n").encode())
        result = self.verify()
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")
        self.assertNotIn("fictional", result.stderr)

    def test_matching_missing_session_stays_held(self):
        self.write_fixture()
        self.session.unlink()
        self.assertIn("missing_session_file", self.record_report()["records"][0]["reason_codes"])
        result = self.verify()
        self.assertEqual(result.returncode, 3, result.stderr)
        self.assertEqual(json.loads(result.stdout)["converter_refused_count"], 1)

    def test_mixed_accept_and_orphan_stays_held(self):
        self.write_fixture()
        (self.sessions / "orphan.session.json").write_bytes(self.session.read_bytes())
        report = self.record_report()
        self.assertEqual((report["accepted_count"], report["refused_count"]), (1, 1))
        result = self.verify()
        self.assertEqual(result.returncode, 3, result.stderr)
        receipt = json.loads(result.stdout)
        self.assertEqual(receipt["status"], "held")
        self.assertNotIn("trajectory_jsonl_sha256", receipt)

    def test_missing_recorded_report_emits_no_receipt(self):
        self.write_fixture()
        result = self.verify()
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")
        self.assertNotIn(str(self.root), result.stderr)

    def test_unselected_prometheus_checkout_cannot_supply_modules(self):
        self.write_fixture()
        self.assertEqual(self.record_report()["accepted_count"], 1)
        incomplete = self.root / "private-incomplete-checkout"
        (incomplete / "scripts").mkdir(parents=True)
        ambient_path = os.pathsep.join(filter(None, (
            str(self.prometheus / "scripts"), os.environ.get("PYTHONPATH"),
        )))
        result = self.verify(prometheus=incomplete, env={**os.environ, "PYTHONPATH": ambient_path})
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")
        self.assertEqual(
            result.stderr.strip(),
            "Required modules are missing from the selected Prometheus checkout.",
        )

    def test_missing_strict_schema_redacts_upstream_diagnostics(self):
        self.write_fixture()
        self.assertEqual(self.record_report()["accepted_count"], 1)
        incomplete = self.copy_prometheus_checkout()
        (incomplete / "schemas" / "pr_trajectory.schema.json").unlink()
        result = self.verify(prometheus=incomplete)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")
        self.assertEqual(result.stderr.strip(), "Unable to replay the Prometheus converter report.")

    def test_replay_uses_source_instead_of_stale_bytecode(self):
        self.write_fixture()
        self.assertEqual(self.record_report()["accepted_count"], 1)
        checkout = self.copy_prometheus_checkout()
        for filename in (
            "lib/__init__.py", "lib/medsynth_hermes_convert.py", "lib/hermes_safety.py",
            "validate_jsonl.py",
        ):
            source = checkout / "scripts" / filename
            original = source.read_bytes()
            stale = b"raise RuntimeError('fictional stale cache')\n"
            source.write_bytes(stale.ljust(len(original)))
            stamp = source.stat()
            py_compile.compile(str(source), doraise=True,
                               invalidation_mode=py_compile.PycInvalidationMode.TIMESTAMP)
            source.write_bytes(original)
            # The different source bytes have the size and mtime recorded in the cache.
            os.utime(source, ns=(stamp.st_atime_ns, stamp.st_mtime_ns))

        result = self.verify(prometheus=checkout)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        self.assertEqual(json.loads(result.stdout)["trajectory_jsonl_sha256"],
                         digest(self.trajectories.read_bytes()))

    def test_invalid_arguments_do_not_echo_private_path(self):
        result = self.verify(extra_args=(str(self.root / "private-archive.json"),))
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")
        self.assertEqual(result.stderr.strip(), "Invalid verifier arguments. Run with --help for usage.")
