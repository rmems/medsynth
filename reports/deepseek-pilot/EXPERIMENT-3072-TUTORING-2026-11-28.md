# Controlled experiment — tutoring citation under a 3072-token budget (2026-11-28)

**Baselines (immutable):**
`drafts/deepseek-pilot-baseline-2026-11-28/` (six-request pilot, `SHA256SUMS` verified)
and `drafts/deepseek-pilot-baseline-exp-4096-2026-11-28/` (vignette experiment).
**Experiment:** `drafts/deepseek-pilot-exp-tutoring-3072/`
**Single changed variable:** `teacher.max_output_tokens` (1200 → 3072).

## 1. Question and control

The baseline `tutoring_example` attempt hero-000 (seed 2524) was rejected because it
emitted `locator: "sec4"`, a prefix of two approved locators rather than an approved
locator itself. The question was whether a larger budget removes that failure or
whether it is an independent citation-generation defect.

Control quality is stronger here than in the vignette experiment: the system prompt
is byte-identical to the baseline request, and the user prompt differs by exactly
one line —

```
- Output token budget: 1200.      →      - Output token budget: 3072.
```

Same batch seed 2524 (API seeds 2524 and 2525), same cell and count, same pin
`deepseek-v4.1-flash-openrouter`, same model id, DeepSeek-only provider with
fallbacks disabled, temperature 0.2, `teacher-draft-v1`, one gold exemplar, same
anchor allowlist.

## 2. Result

| Metric | Baseline (1200) | Experiment (3072) |
| --- | --- | --- |
| Attempts dispatched | 2 | 2 |
| HTTP / provider | 200 / DeepSeek | 200 / DeepSeek |
| `finish_reason: stop` | 0 / 2 | **2 / 2** |
| `finish_reason: length` | 2 / 2 | 0 / 2 |
| Completion tokens | 1,200 / 1,200 | 1,004 / 820 |
| Reasoning chars | 5,083 / 5,009 | 3,835 / 2,578 |
| Content chars | 956 / 978 | 1,221 / 1,366 |
| Valid JSON | 2 / 2 | 2 / 2 |
| Citations on allowlist | 3 / 4 (one `sec4`) | **4 / 4** |
| Pipeline-admitted | 1 / 2 | **2 / 2** |
| Cost (USD) | 0.000752 / 0.000884 | 0.000766 / 0.000524 |

Experiment anchors emitted by both attempts, in full:
`sec21.4A:lungs` and `sec4.2B:types-of-epithelial-tissue`. Manifest:
`{requested: 2, dispatched: 2, produced: 2, dropped: 0}`, `teacher_lane.status:
ran`, four anchor receipts resolved to registry entry `dd0b5bac…`,
`verification_status: unverified` on both records.

## 3. Interpretation

**The larger budget resolves the malformed citation; it does not reveal an
independent citation-generation failure.** The decisive evidence is the seed-2524
attempt: identical prompt and identical seed to the rejected baseline response,
differing only in the budget line and `max_tokens`. At 1200 it emitted a truncated
locator; at 3072 it emitted the full approved locator and was admitted.

Mechanism consistent with the observations: under a 1200-token cap, both tutoring
attempts hit `finish_reason: length`, and the failing response's reasoning tail ends
mid-deliberation about anchors ("Both support same fact; use both. Fine. Final JSON
only.") before emitting the valid anchor plus a degraded second one. With headroom,
the model selected and copied the anchor cleanly and finished early (820/1,004
tokens) — it did not simply spend the extra budget.

**The gate was not weakened.** `check_anchor_allowlist` still compares exact
`(source_id, locator)` pairs. No retry, edit, or post-hoc repair was applied to the
baseline response, which remains rejected and frozen in the baseline directory.

## 4. Update to the pilot-wide picture

| Run | Cell | Budget | Attempts | Admitted | Completion tokens | Cost (USD) |
| --- | --- | --- | --- | --- | --- | --- |
| Pilot baseline | mcq | 1200 | 2 | 2 | 2,019 | 0.001259 |
| Pilot baseline | tutoring | 1200 | 2 | 1 | 2,400 | 0.001636 |
| Pilot baseline | vignette | 1200 | 2 | 0 | 2,400 | 0.001744 |
| Exp 4096 | vignette | 4096 | 2 | 2 | 5,502 | 0.003379 |
| Exp 3072 | tutoring | 3072 | 2 | 2 | 1,824 | 0.001290 |
| **Total** | | | **10** | **7** | **14,145** | **$0.009307** |

Best-known per-cell budgets after these runs: vignette ~4,096, tutoring ~3,072
(both finished well below their cap once headroom existed), MCQ 1,200 (both
finished at or below the cap; 819 and 1,200).

## 5. Limitations and remaining uncertainties

1. **n = 2 per condition.** Two seeds, one cell, one temperature (0.2). The result
   establishes causation for *this* prompt and seed pair, not a population rate for
   fabricated locators.
2. **Confounded by reasoning effort, not just budget.** Both 1200-token tutoring
   runs consumed their entire budget on reasoning. The experiment cannot separate
   "more budget" from "the model behaving differently when it is not being cut off".
3. **A single observed fabrication.** The baseline rate is 1 of 5 responses that
   produced content. This is far too thin to estimate a fabrication rate for the
   30-draft pilot, and the 3072 runs do not prove fabrication is eliminated.
4. **Seed honoring is best-effort.** The API `seed` is a hint. The seed-2524
   comparison is strong because the prompt text is identical, but a provider that
   ignores seeds makes repetition non-deterministic. Deterministic *replay* here
   refers to the Rust pipeline reproducing identical outputs from recorded
   responses, which was verified (shard SHA-256 unchanged across two replays).
5. **Budget headroom is not a quality measure.** Both experiments show admission,
   not correctness. All records remain `unverified` pending the independent medical
   verification workflow.
6. **Not tested:** whether a mid-range budget (e.g. 2048) would also clear the
   tutoring failure, or whether vignettes need the full 4096. The caps chosen were
   the two requested by the pilot owner, not the minimal sufficient values.

## 6. Artifacts

- Experiment config, manifest, shard, README: `drafts/deepseek-pilot-exp-tutoring-3072/`
- Fulfillment sets (2 keys, five files each): same dir under `fulfillments/`
- Frozen snapshots: `drafts/deepseek-pilot-baseline-2026-11-28/`,
  `drafts/deepseek-pilot-baseline-exp-4096-2026-11-28/`
- Hermes dispatch sessions: `profiles/teacher-model/state.db`
  (`local-…` rows for each key; `task_id` in each session record equals its key)

`cargo test --workspace`: 170 passed, 0 failed. Nothing published, no verification
status advanced, issue #8 open.
