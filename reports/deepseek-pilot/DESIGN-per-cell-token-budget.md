# Design proposal — optional per-cell output-token budgets

**Status:** proposal for review. No code changed. Written after the 4096-token
vignette and 3072-token tutoring experiments (see
`EXPERIMENT-4096-2026-11-28.md`, `EXPERIMENT-3072-TUTORING-2026-11-28.md`).

## Problem

`TeacherSelection.max_output_tokens` is a single global value (default 1200). The
two controlled experiments show the cells need materially different budgets:
`case_vignette` finished at 3,225 and 2,277 completion tokens (needs > 2.4k),
`tutoring_example` finished at 1,004 and 820, and `mcq` at 819 and 1,200-capped.
A global raise is the only current lever, so the vignette fix also inflates the
budget ceiling for cheaper cells. That is tolerable today but it distorts cost
envelopes, changes fulfillment keys for every cell, and will get worse as cells
diverge.

## Proposed change

Add one optional field to `TargetCell` in `crates/medsynth-generate/src/config.rs`:

```rust
/// Per-cell override for the teacher output budget. `None` inherits
/// `teacher.max_output_tokens`.
#[serde(default, skip_serializing_if = "Option::is_none")]
pub max_output_tokens: Option<u32>,
```

Compatibility properties, all of which hold with this shape:

- `#[serde(default)]` keeps every existing config valid — the field is absent,
  inherits the global default, and nothing changes for current batches.
- `TargetCell` keeps `deny_unknown_fields`; the new key becomes part of the
  reviewed config surface rather than an ignored extra.
- `teacher.max_output_tokens` stays as the documented global default, so
  `docs/` guidance and existing examples remain correct.

### Resolution rule

Effective budget is computed in one place and used everywhere:

```rust
let effective = cell.max_output_tokens.unwrap_or(selection.max_output_tokens);
```

`cells.rs::request_completion` currently passes `ctx.selection.max_output_tokens`
into `TeacherRequest.max_tokens`; it should pass `effective`. The prompt builder
also embeds `Output token budget: {n}.` in the user message, so it must receive
the same resolved value — otherwise the instruction and the API `max_tokens`
disagree, which is exactly the kind of silent mismatch the experiments warn about.

### Validation

In `TargetCell::check`, when the override is `Some`:

- reject `0` (`per-cell max_output_tokens must be positive`);
- reject values above a documented ceiling (proposal: `27_000`, the smallest
  context headroom we can justify against a 6,000-token prompt and the pinned
  model's window) so a typo cannot create an unbounded spend;
- leave the existing global-budget positivity check in place.

### Manifest capture

`CellReport` in `manifest.rs` should gain two fields:

```rust
pub effective_max_output_tokens: u32,
pub output_token_budget_source: String, // "cell" | "teacher"
```

The manifest already snapshots the resolved config (`config.cells`), so adding the
effective value makes the *actual* budget used by each cell auditable without
re-deriving it from two documents that may have been edited since. This matters
for provenance: the fulfillment key already encodes the budget through the request
body, but the manifest is what a reviewer reads.

### Interaction with fulfillment keys

Any per-cell budget change alters the request body (`max_tokens` and the prompt's
budget line), so keys change and fresh dispatches are required. That is correct
and should be documented in the cell-override docs: overrides are not a way to
"retry the same sample with more room"; they create a new request identity. The
current behavior is already this way; the proposal only makes it explicit.

### Alternatives considered

1. **Raise the global default to 4096.** Simplest, and it is what the pilot did
   experimentally. Rejected as the long-term answer: it permanently inflates every
   cell's ceiling and cost envelope to serve one expensive cell.
2. **Format-keyed budget map in `TeacherSelection`** (e.g. `budgets_by_format`).
   Less flexible than the cell override and introduces a second lookup key that
   can drift from `TargetCell`; a cell already carries `format`.
3. **Auto-scaling budget by measured completion length.** Rejected for now: it
   makes the request body depend on run history, which weakens reproducibility.

## Recommendation on sequencing

**Open this as its own GitHub issue and land it before the expanded 30-draft
pilot.** Reasons:

- The 30-draft pilot mixes cells with very different output profiles; a single
  global budget will either waste ceiling on MCQ/tutoring or under-serve
  vignettes.
- The change touches config, prompt construction, request identity, manifest
  shape and tests — it needs its own review and migration note, not a rider on a
  data-generation pilot.
- Two controlled experiments already justify the feature; deferring it means the
  30-draft pilot bakes in either a too-small or a wasteful budget.

Suggested acceptance criteria for that issue:

1. `TargetCell.max_output_tokens: Option<u32>`, serde-default, backwards
   compatible; existing configs produce byte-identical requests.
2. One resolution helper used by both the prompt builder and the request builder.
3. Validation rejects `0` and values above the documented ceiling.
4. Manifest `CellReport` records `effective_max_output_tokens` and its source.
5. Tests: override wins; absent override inherits; existing sample config
   unchanged; request key changes when the override changes; manifest records the
   effective value.
