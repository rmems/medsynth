#!/usr/bin/env python3
"""Verify a separately retained Prometheus converter report by offline replay."""

from __future__ import annotations

import argparse
import json
import os
import sys
from contextlib import redirect_stderr, redirect_stdout
from importlib.util import find_spec
from pathlib import Path


class VerificationError(Exception):
    """A verification failure whose message contains no archive data."""


class ReceiptArgumentParser(argparse.ArgumentParser):
    def error(self, message: str) -> None:
        self.exit(2, "Invalid verifier arguments. Run with --help for usage.\n")


def _check_prometheus_imports(scripts: Path) -> None:
    for module, filename in (
        ("lib", "lib/__init__.py"),
        ("validate_jsonl", "validate_jsonl.py"),
        ("lib.hermes_normalize", "lib/hermes_normalize.py"),
        ("lib.medsynth_hermes_common", "lib/medsynth_hermes_common.py"),
        ("lib.medsynth_hermes_convert", "lib/medsynth_hermes_convert.py"),
    ):
        spec = find_spec(module)
        if (
            spec is None
            or spec.origin is None
            or Path(spec.origin).resolve() != scripts / filename
        ):
            raise VerificationError(
                "Required modules are missing from the selected Prometheus checkout."
            )


def _strict_trajectory_policy_allows(jsonl: bytes, expected_count: int) -> bool:
    from validate_jsonl import (
        SCHEMA_V0_PATH,
        SCHEMA_V1_PATH,
        _LineValidationContext,
        _line_errors,
        _schema_validator,
    )

    # Split on the converter's LF delimiter only. Preserve Unicode separators
    # inside JSON strings and reject a partial serialization or blank row.
    if not jsonl.endswith(b"\n"):
        return False
    lines = jsonl[:-1].decode("utf-8").split("\n")
    if len(lines) != expected_count:
        return False

    context = _LineValidationContext(
        filename="hermes-replay.jsonl",
        validators=(_schema_validator(SCHEMA_V0_PATH), _schema_validator(SCHEMA_V1_PATH)),
        strict_policy=True,
        seen_ids={},
    )
    return all(
        line and not _line_errors(line, lineno, context)
        for lineno, line in enumerate(lines, 1)
    )


def _qualify_trajectories(
    artifacts: list[dict], report: dict, report_sha256: str
) -> dict[str, str | int]:
    from lib.hermes_normalize import sha256_bytes
    from lib.medsynth_hermes_convert import _artifact_jsonl_bytes

    accepted = report["accepted_count"]
    refused = report["refused_count"]
    decisions = report["records"]
    if not decisions:
        raise VerificationError("Prometheus returned no conversion decisions.")
    if (accepted, accepted + refused) != (len(artifacts), len(decisions)):
        raise VerificationError("Prometheus returned inconsistent conversion decisions.")

    receipt = {
        "status": "held",
        "batch_manifest_sha256": report["batch_manifest_sha256"],
        "converter_report_sha256": report_sha256,
        "converter_accepted_count": accepted,
        "converter_refused_count": refused,
    }
    if refused:
        return receipt

    jsonl = _artifact_jsonl_bytes(artifacts)
    if not _strict_trajectory_policy_allows(jsonl, accepted):
        return {**receipt, "hold_reason": "strict_trajectory_policy"}
    return {
        **receipt,
        "status": "verified_converter_acceptance",
        "trajectory_jsonl_sha256": sha256_bytes(jsonl),
    }


def _replay_receipt(
    batch_manifest: Path, session_root: Path, recorded_report: Path
) -> dict[str, str | int]:
    from lib.hermes_normalize import LocalFileBoundary, canonical_dumps, sha256_bytes
    from lib.medsynth_hermes_common import (
        CONVERTER_VERSION,
        REPORT_SCHEMA_VERSION,
        _build_report,
        _ConversionInput,
    )
    from lib.medsynth_hermes_convert import (
        _convert_documents,
        _parse_batch_manifest,
        _session_file_names,
    )

    if (CONVERTER_VERSION, REPORT_SCHEMA_VERSION) != (
        "medsynth-hermes-convert/0.1.0",
        "medsynth_hermes_convert_report_v1",
    ):
        raise VerificationError("Unsupported Prometheus converter report contract.")

    boundary = LocalFileBoundary()
    original_report = boundary.read_bytes(recorded_report)
    manifest_bytes = boundary.read_bytes(batch_manifest)
    manifest, manifest_reason = _parse_batch_manifest(manifest_bytes)
    session_names, session_root_reasons = _session_file_names(session_root)
    artifacts, decisions = _convert_documents(
        _ConversionInput(
            manifest_bytes=manifest_bytes,
            manifest=manifest,
            manifest_reason=manifest_reason,
            session_root=session_root,
            session_names=session_names,
            session_root_reasons=session_root_reasons,
            boundary=boundary,
        )
    )
    replayed = _build_report(decisions, manifest, sha256_bytes(manifest_bytes))
    if (canonical_dumps(replayed) + "\n").encode("utf-8") != original_report:
        raise VerificationError("Recorded converter report differs from the offline replay.")
    return _qualify_trajectories(artifacts, replayed, sha256_bytes(original_report))


def main() -> int:
    parser = ReceiptArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--prometheus", type=Path, required=True, help="trusted local checkout")
    parser.add_argument("--batch-manifest", type=Path, required=True, help="original manifest")
    parser.add_argument("--session-root", type=Path, required=True, help="authorized session files")
    parser.add_argument("--recorded-report", type=Path, required=True, help="retained report bytes")
    args = parser.parse_args()
    sys.dont_write_bytecode = True
    try:
        # Each CLI process uses one trusted local Prometheus checkout.
        converter_scripts = args.prometheus.resolve(strict=True) / "scripts"
        sys.path.insert(0, str(converter_scripts))
        try:
            # Upstream helpers can print diagnostics before raising or exiting.
            with (
                open(os.devnull, "w", encoding="utf-8") as sink,
                redirect_stdout(sink),
                redirect_stderr(sink),
            ):
                _check_prometheus_imports(converter_scripts)
                receipt = _replay_receipt(args.batch_manifest, args.session_root, args.recorded_report)
        finally:
            sys.path.remove(str(converter_scripts))
    except VerificationError as error:
        print(error, file=sys.stderr)
        return 2
    except (Exception, SystemExit):
        # I/O and converter exceptions can contain private paths or input values.
        print("Unable to replay the Prometheus converter report.", file=sys.stderr)
        return 2

    print(json.dumps(receipt, sort_keys=True))
    return 0 if receipt["status"] == "verified_converter_acceptance" else 3


if __name__ == "__main__":
    raise SystemExit(main())
