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

The archived request pairs differ only in the API `max_tokens` value and the
matching budget line in the user prompt:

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
| Passed generation checks | 1 / 2 | **2 / 2** |
| Cost (USD) | 0.000752 / 0.000884 | 0.000766 / 0.000524 |

Experiment anchors emitted by both attempts, in full:
`sec21.4A:lungs` and `sec4.2B:types-of-epithelial-tissue`. Manifest:
`{requested: 2, dispatched: 2, produced: 2, dropped: 0}`, `teacher_lane.status:
ran`, four anchor receipts resolved to registry entry `dd0b5bac…`,
`verification_status: unverified` on both records.

## 3. Interpretation

Both 3072-token reruns emitted the full locator and passed generation checks.
Both baseline attempts reached the 1200-token cap. That makes budget pressure a
plausible explanation for the malformed locator, but both the cap and the prompt
instruction changed, and provider seed handling is best-effort. The reruns
finished at 820 and 1,004 tokens, so they do not establish what caused the earlier
locator error.

**The gate was not weakened.** `check_anchor_allowlist` still compares exact
`(source_id, locator)` pairs. No retry, edit, or post-hoc repair was applied to the
baseline response, which remains rejected and frozen in the baseline directory.

## 4. Update to the pilot-wide picture

| Run | Cell | Budget | Attempts | Passed generation checks | Completion tokens | Cost (USD) |
| --- | --- | --- | --- | --- | --- | --- |
| Pilot baseline | mcq | 1200 | 2 | 2 | 1,699 | 0.001259 |
| Pilot baseline | tutoring | 1200 | 2 | 1 | 2,400 | 0.001636 |
| Pilot baseline | vignette | 1200 | 2 | 0 | 2,400 | 0.001744 |
| Exp 4096 | vignette | 4096 | 2 | 2 | 5,502 | 0.003379 |
| Exp 3072 | tutoring | 3072 | 2 | 2 | 1,824 | 0.001290 |
| **Total** | | | **10** | **7** | **13,825** | **$0.009307** |

Costs are rounded per row. The total uses the original provider amounts.

Both attempts per format passed generation checks at the tested settings: 4,096 for
vignettes, 3,072 for tutoring, and 1,200 for MCQs (819 and 880 tokens used).

## 5. Limitations and remaining uncertainties

1. **n = 2 per condition.** Two seeds, one cell, one temperature (0.2). The result describes
   the observed outcomes for this prompt and seed pair.
2. **Confounded by reasoning effort, not just budget.** Both 1200-token tutoring
   runs reached their completion-token cap. The experiment cannot separate
   "more budget" from "the model behaving differently when it is not being cut off".
3. **A single observed fabrication.** The baseline rate is 1 of 4 baseline responses that
   produced content. This is far too thin to estimate a fabrication rate for the
   30-draft pilot, and the 3072 runs do not prove fabrication is eliminated.
4. **Seed honoring is best-effort.** The API `seed` is a hint. The seed-2524
   comparison is strong because most of the prompt text is identical, but a provider that
   ignores seeds makes repetition non-deterministic. Deterministic *replay* here
   refers to the Rust pipeline reproducing identical outputs from recorded
   responses, which was verified (shard SHA-256 unchanged across two replays).
5. **Independent verification is pending.** All records remain `unverified` pending the independent medical
   verification workflow.
6. **Not tested:** whether a mid-range budget (e.g. 2048) would also clear the
   tutoring failure, or whether vignettes need the full 4096. The caps chosen were
   the two requested by the pilot owner, not the minimal sufficient values.

## 6. Artifacts

- Experiment config, manifest, shard, README: `drafts/deepseek-pilot-exp-tutoring-3072/`
- Fulfillment sets (2 keys, five files each): same dir under `fulfillments/`
- Frozen snapshots: `drafts/deepseek-pilot-baseline-2026-11-28/`,
  `drafts/deepseek-pilot-baseline-exp-4096-2026-11-28/`
- Tutoring snapshot: `drafts/deepseek-pilot-baseline-exp-tutoring-3072-2026-11-28/`
- Checksum inventories and verification command: see
  [the baseline report](REPORT-2026-11-28.md#artifact-locations).

`cargo test --workspace`: 170 passed, 0 failed. Nothing published, no verification
status advanced, issue #8 open.
