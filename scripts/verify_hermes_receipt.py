#!/usr/bin/env python3
"""Verify a separately retained Prometheus converter report by offline replay."""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path


class VerificationError(Exception):
    """A verification failure whose message contains no archive data."""


def verify_receipt(
    prometheus: Path, batch_manifest: Path, session_root: Path, recorded_report: Path
) -> dict:
    # The operator supplies the trusted local checkout that produced the report.
    # Reuse the converter's in-memory stage so even a passing replay never
    # writes trace content. Keep the version check next to the internal imports.
    sys.path.insert(0, str(prometheus.resolve(strict=True) / "scripts"))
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
    manifest_digest = sha256_bytes(manifest_bytes)
    replayed = _build_report(decisions, manifest, manifest_digest)
    if (canonical_dumps(replayed) + "\n").encode("utf-8") != original_report:
        raise VerificationError("Recorded converter report differs from the offline replay.")

    accepted = replayed["accepted_count"]
    refused = replayed["refused_count"]
    if accepted != len(artifacts) or accepted + refused != len(decisions) or not decisions:
        raise VerificationError("Prometheus returned inconsistent conversion decisions.")
    return {
        "status": "verified_converter_acceptance" if accepted and not refused else "held",
        "batch_manifest_sha256": manifest_digest,
        "converter_report_sha256": sha256_bytes(original_report),
        "converter_accepted_count": accepted,
        "converter_refused_count": refused,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prometheus", type=Path, required=True, help="trusted local checkout")
    parser.add_argument("--batch-manifest", type=Path, required=True, help="original manifest")
    parser.add_argument("--session-root", type=Path, required=True, help="authorized session files")
    parser.add_argument("--recorded-report", type=Path, required=True, help="retained report bytes")
    args = parser.parse_args()
    sys.dont_write_bytecode = True
    try:
        receipt = verify_receipt(
            args.prometheus, args.batch_manifest, args.session_root, args.recorded_report
        )
    except VerificationError as error:
        print(error, file=sys.stderr)
        return 2
    except Exception:
        # I/O and converter exceptions can contain private paths or input values.
        print("Unable to replay the Prometheus converter report.", file=sys.stderr)
        return 2

    print(json.dumps(receipt, sort_keys=True))
    return 0 if receipt["status"] == "verified_converter_acceptance" else 3


if __name__ == "__main__":
    raise SystemExit(main())
