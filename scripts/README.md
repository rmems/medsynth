# Scripts

Thin entry points for the generation and verification pipelines.

The pipeline logic will live in the Rust workspace (`crates/`) — these
scripts are conveniences for humans and CI, not a second implementation.

Planned:

- `generate/` — batch record generation (#8): procedural templates +
  teacher-model drafting, seeded for reproducibility.
- `verify/` — the correctness gate (#9): schema validation, answer-key
  re-derivation, anchor resolution and claim-support checks, admission.

[`verify_hermes_receipt.py`](verify_hermes_receipt.py) replays the local
Prometheus converter, verifies an independently retained report and applies
strict trajectory validation in memory before reporting a JSONL digest. See the
[owner-operated handoff](../crates/medsynth-validate/README.md#owner-operated-handoff).
From the MedSynth root, run its integration tests with the converter's Python
dependencies available and `MEDSYNTH_TEST_PROMETHEUS` set to the trusted local
checkout.

```sh
python -B -m unittest discover -s scripts -p 'test_*.py'
```

The [content contract](../docs/contract.md) applies to these scripts and the
code they wrap.
