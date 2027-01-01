# medsynth-validate

The repo's data-validation gate — one Rust binary, no Python, no shell
scripts. Run from the workspace root:

```sh
cargo run -p medsynth-validate -- .
```

It validates every `*.json` record and `*.jsonl` shard under `data/`
(including the three flat `data/gold/<format>.jsonl` shards)
and every `valid-*.json` fixture under `fixtures/`, reports every failure
with the file, record id, check name, and the failing rule/path, and exits
nonzero if any record fails. The intentionally defective
`data/gold/near-miss/` subtree and `data/gold/review-manifest.json` metadata
are excluded from the positive corpus. Unknown data files are not excluded.

## Checks

| Check | What it enforces |
| --- | --- |
| `schema` | JSON Schema validation against the generated schemas from `medsynth-schema` (the single source of truth — this crate duplicates no schema rules), then deserialization into the typed record and its cross-field `validate()`. |
| `key-rationale` | Rationale present and non-empty and referencing the keyed answer: for `mcq`, `key_explanation`/`strongest_distractor` text is non-blank and anchored, and the keyed option shares more content words (lowercased tokens, len ≥ 4) with `key_explanation` than any other option — a wrong key leaves the rationale explaining a different option. For `case_vignette`, every `questions[].answer` and `teaching_points[]` claim is non-blank and anchored; for `tutoring_example`, `tutor_response.text` is non-blank. |
| `anchor-presence` | No record with `verification_status` above `unverified` (`key-checked`, `anchor-checked`, `admitted` — the declaration order of `medsynth-schema`'s `VerificationStatus`) may carry zero anchors anywhere in the record. This gate never advances a status. |
| `originality` | Smoke originality screen (below). |

## Smoke originality screen

A cheap, deterministic near-duplicate screen over record text fields —
the values of `text`, `presentation`, `question`, and all strings inside
`findings`/`options` arrays, lowercased and split on non-alphanumerics.

- **Shingles:** word **5-grams**, hashed into a set per record.
- **Threshold:** a record is flagged when its **containment** in another
  record's shingle set — `|shared 5-grams| / |its 5-grams|` — reaches
  **0.6**. Both records of a pair are reported.

A copied record shares ~1.0 containment; two records merely on the same
topic share few 5-grams. This is the smoke screen only — the full
originality & contamination audit is #11.

## Gold and near-miss probes (#7)

`data/gold/near-miss/manifest.json` identifies each planted defect and its
required #9 rejection stage. These probes are never loaded as positive
corpus records. The fixture-behavior integration test loads them explicitly:
all must pass schema/deserialization/cross-field checks, and the two wrong
keys must fail only `key-rationale`. The four claim-level omissions
intentionally pass the shallow smoke gate at `unverified`; #9 stage 3 must
reject them by examining attached anchors and actual passage support.
The `ci_check` field is null for these semantic defects, not a promised
rejection by a nonexistent verifier.

`cargo test -p medsynth-schema` checks the gold/near-miss record shapes,
coverage, registry locator syntax, and per-record independent review
evidence, bound to the exact record content by SHA-256. Neither suite
advances a verification status or substitutes for #9 admission.

## Citation-support audit (#26)

`medsynth-citation-audit` is the deeper citation check: it resolves the text
at each cited locator where `docs/citation-access.json` says the source
license permits text access, submits claim/passage pairs to an independent
adjudicator, and writes a per-run report containing record id, claim path,
anchor, verdict, passage SHA-256, passage URL, access basis, and adjudicator
run id. Passage text itself is confined to the working cache under `target/`
and is never written to `data/` or emitted in the report.

```sh
cargo run -p medsynth-validate --bin medsynth-citation-audit -- \
  --root . \
  --records data/gold \
  --gold-review data/gold/review-manifest.json \
  --report reports/citation-audit/gold.json
```

Sources absent from `docs/citation-access.json` are not skipped: every anchor
to one is reported as `unverifiable` with access `receipt-level-only`, and the
source is named in `unverifiable_by_design_sources`. Verdicts are
`supported`, `unsupported`, or `unverifiable`. `unsupported` is
release-blocking: the binary exits nonzero and the report's
`release_blocking_record_ids` is the exclusion list release assembly must
apply until the record is re-anchored and re-audited.

Semantic adjudication uses the same recorded-fulfillment pattern as admission:
the audit writes `<key>.audit.request.json` files containing claim text,
passage text, and passage hash, then reads hash-bound
`<key>.audit.response.json` files with a verdict and non-empty independent
`run_id`. A response missing, malformed, unbound, or using an
unknown/drafting run id is `unverifiable`, never silently supported. Response
`detail` text is not copied into the report, so reviewer prose cannot smuggle
passage text into the committed artifact. For the existing gold set only, the
independently produced `data/gold/review-manifest.json` is accepted as the
adjudication when its record SHA-256 matches exactly and quoted review
evidence still appears in the retrieved passage; a hash-bound response for
the current passage takes precedence when present. Future batches use the
request/response exchange.

The committed gold report is `reports/citation-audit/gold.json`. It was
generated from the three independent CC BY-SA 4.0 LibreTexts sources in the
access policy: 24 records, 103 claim blocks, 108 anchor occurrences, all
supported, across 24 distinct retrieved passages. The policy records license
provenance and exact allowlisted retrieval URLs; passage text stays out of the
committed report.

## Originality & contamination audit (#11)

`medsynth-originality-audit` is the release-candidate audit behind the smoke
screen above. It compares item prompts — MCQ stems, vignette presentations,
and tutoring learner prompts — against a rights-documented public reference
corpus, detects same-cell internal duplication, and groups same-anchor-passage
near-duplicates so dataset assembly can keep them split-aware.

```sh
cargo run -p medsynth-validate --bin medsynth-originality-audit -- \
  --root . \
  --records data/gold \
  --records drafts/sample-batch/mcq.jsonl \
  --references docs/contamination-reference.jsonl \
  --report reports/originality-audit/candidate.json
```

The audit is deterministic and writes JSON containing record ids, coverage
cells, prompt hashes, per-record canonical-content hashes, anchor-passage keys,
pair counts, containment scores, deterministic evidence-bound flag ids,
contamination groups with linking-pair evidence, split-check status,
dispositions, and the release-blocking record-id exclusion list. It never
copies external reference text into the report.

Three comparisons are distinct:

- **External overlap:** prompt 5-gram containment against every entry in the
  reference corpus; the default review threshold is 0.6.
- **Internal dedup:** same domain/format/tier cell plus overlapping anchor
  passages plus prompt containment at the default 0.35 threshold.
- **Contamination hygiene:** same-anchor-passage near-duplicates are unioned
  into groups. When `--splits` is supplied, one group assigned to multiple
  splits is a release-blocking cross-split violation.

Any flag starts as `needs-review` and blocks release. A `--dispositions` JSON
file binds human review to the deterministic evidence-bound `flag_id` with
a decision of `rewrite`, `replace`, or `not-a-duplicate`, plus an independent
`reviewer_run_id` and rationale. Changing the compared record or reference
evidence changes the flag id, so stale reviews cannot clear new text.
`rewrite`/`replace` remain release-blocking until the candidate data changes;
`not-a-duplicate` clears only a reviewed false positive for the exact evidence
reviewed. Unused disposition ids are reported, never silently ignored.

`docs/contamination-reference.md` documents the JSONL reference-entry schema
and provenance requirements. The seed corpus is intentionally small and
rights-documented; release sign-off requires expanding it across the public
sample-item landscape before the 300-record v0.1 audit can be called complete.
## Recorded Hyperagent lineage

Run the lineage check locally with the quarantined output of
`medsynth-generate hyperagent-import` and the independently recorded receipt
from the original exchange. The importer accepts a receipt with no `run_id`.
Lineage verification requires a non-empty observed drafting `run_id` without
surrounding whitespace or control characters. Use the trusted teacher
registry snapshot for the run if the registry has changed.

```sh
cargo run --locked -p medsynth-validate --bin medsynth-hyperagent-lineage -- \
  --batch /private/imported-batch \
  --operator-receipt /private/exchange/operator-receipt.json \
  --teachers docs/teachers.md
```

Use a stable local snapshot throughout verification. The batch manifest,
independent receipt, four preserved originals, three shards and teacher
registry must be regular files, with no symlink at the final path component.
Each file is limited to 1 MiB. The three shards together must also fit in 1 MiB.

The command checks the exact channel, displayed model, capture time, and
drafting run ID against the operator receipt. It checks the task pack, original
return and return manifest byte for byte through their recorded digests, and
reuses the admission loader to bind the replayed rows to their tasks. The
import directory must contain only the manifest, four preserved originals,
and three imported shards. Each draft
must have a matching content digest and exactly one rights envelope
bound to the trusted smoke pin. Keep the operator receipt independently of the
imported copy. The check trusts that root of evidence and cannot attest to
what happened inside the provider.

Success prints a deterministic `held_metadata_only` receipt with the hashes,
batch and run identity, and rights pin reference. A mismatch exits nonzero
without a receipt. The receipt carries no drafts, prompts, transcripts, or
session identifiers and gives no approval for admission, training, or release.

### Owner-operated handoff

The MedSynth operator keeps raw returns and the imported batch quarantined
and may share the metadata receipt for lineage tracking. The direct-Hyperagent
receipt uses the observed model label. A Hyperagent run ID gives no evidence
of a Hermes session or a serving provider.

OpenRouter 1017 remains a separate fallback route. Preserve the exact model
`deepseek/deepseek-v4.1-flash-1017`, the observed serving provider required by
the pin, and the original response and session hashes when the operator records
them. Direct Hyperagent archives without bound sessions use the metadata-only
command above.

#### Capture a separately authorized Hermes session

1. Record the owner's authorization for the bounded engineering task, exact
   Hermes route and teacher pin, capture scope, and private evidence custodian
   before the run. Use a dedicated fulfillment directory and approved inputs.
   Keep credentials, medical content, private conversations, and unrelated
   runs outside the capture scope. If authorized evidence is unavailable, keep
   the batch held and record the missing evidence.
2. Preserve the original request, response, and `<key>.session.json` bytes
   under their actual fulfillment key. Keep the producer's observed run,
   session, task and raw-trace IDs, completion flags, and ordered messages.
   Retain `<key>.session.txt` with the response and session hashes. Preserve
   the provider evidence required by the [teacher pin](../../docs/teachers.md).
   Freeze the resulting MedSynth manifest and rights envelopes. Check that
   every envelope binds the exact session basename and SHA-256 to its draft.
3. From a clean, trusted Prometheus checkout at the recorded revision, run the
   [existing converter](https://github.com/rmems/operation-prometheus/blob/main/docs/hermes-first-party-medsynth.md)
   with an empty Python bytecode cache on the frozen manifest and fulfillment
   directory. Use separate private output paths outside Git and the input directory.

   ```sh
   python -B scripts/convert_medsynth_hermes_sessions.py \
     --batch-manifest /private/batch/manifest.json \
     --session-root /private/fulfillment \
     --output /private/conversion/trajectory.jsonl \
     --report /private/receipt-store/conversion-report.json
   ```

4. At conversion time, retain the report's original bytes independently from
   the batch archive. Record the converter revision, operator, UTC timestamp,
   authorization reference, and SHA-256 of the original report and JSONL in
   that private receipt store. Preserve the original bytes and any refusals.
   If conversion reports a secret or policy failure, quarantine the inputs
   and keep the batch held. A future acceptance attempt needs a fresh,
   clean authorized capture with its own report.

#### Replay the retained report

From the MedSynth root, use a Python environment with the Prometheus converter
dependencies already installed. Supply the same trusted local Prometheus
checkout at the recorded revision and the authorized archived inputs. The
verifier loads the converter, its local helpers, and the strict validator
directly from that checkout's Python source.

```sh
python -B scripts/verify_hermes_receipt.py \
  --prometheus /local/operation-prometheus \
  --batch-manifest /private/batch/manifest.json \
  --session-root /private/fulfillment \
  --recorded-report /private/receipt-store/conversion-report.json
```

The verifier replays Prometheus's `medsynth-hermes-convert/0.1.0` policy in
memory. It compares the original report byte for byte, including the exact
manifest digest, each record's canonical rights-envelope hash, the session
digest, and the converter decision. Retain the report without reformatting it
or regenerating it during verification. The operator verifies authorization
and independent custody from the capture record.

- Exit `0` verifies the report when all sessions were accepted by Prometheus,
  the replayed JSONL row count matches the accepted artifact count, and each
  row passes strict trajectory validation. Compare `converter_report_sha256` and
  `trajectory_jsonl_sha256` with the independently retained digests before
  recording acceptance evidence for RM-2630. Fixture results establish offline
  behavior only.
- Exit `3` reports a matching receipt as `held` when Prometheus refused any
  evidence, including missing sessions, orphaned files, or secret findings.
  A strict validation failure also stays held and reports the fixed code
  `strict_trajectory_policy`. Held receipts carry no trajectory JSONL digest.
- Exit `2` indicates a mismatch, missing report, or replay error and emits no receipt.

The strict validator runs in memory. The receipt prints status, counts and
digests. Session contents, identifiers, validator diagnostics and engineering
trajectories stay out of the output. The verifier performs no network calls and
grants no admission, training, or release approval. Direct Hyperagent archives
without bound sessions use the metadata-only command above.
