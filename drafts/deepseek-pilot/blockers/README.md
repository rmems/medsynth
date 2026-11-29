# Pilot blocker — pinned route refused by OpenRouter account privacy gates

**Captured:** 2026-11-28 (pilot run on `02eed15`)
**Pin:** `deepseek-v4.1-flash-openrouter` (`deepseek/deepseek-v4.1-flash-1017`, Hermes via OpenRouter)
**Request dispatched:** `5b0b2b65caa6e0805241a8e19c47605369139467cb4ccc546ffc76621e294933.request.json` (body unmodified)

**Status: resolved.** Both account-level privacy gates below were cleared by the
owner at <https://openrouter.ai/settings/privacy>. The same six request bodies were
then dispatched unchanged and served by `DeepSeek` (`HTTP 200`); the pilot produced
3 admitted drafts and 3 pipeline rejections. This file is retained as the record of
the refusal and its evidence.

## Stage 1 — paid model training (lifted during the session)

The request body was POSTed verbatim to `https://openrouter.ai/api/v1/chat/completions`
with `X-OpenRouter-Metadata: enabled`. OpenRouter returned **HTTP 404** before any
completion was produced:

```
0 endpoints out of 1 requested are available matching your guardrail restrictions
and data policy. We removed them for the following reasons:
Paid model training violation (account settings): 1 endpoint excluded;
configurable at https://openrouter.ai/settings/privacy
```

Routing funnel from `openrouter_metadata`:

| Step | Endpoints |
| --- | --- |
| Initial Endpoints | 57 |
| Filter by Tier Endpoint Rows | 53 |
| Filter by Allowed Providers (`provider.only: ["deepseek"]`) | 1 |
| Filter by Guardrails | **0** (`paid-model-training-violation-by-account`) |

The single endpoint matching the pin's provider restriction is the `DeepSeek`
endpoint for `deepseek/deepseek-v4.1-flash-20261017`. The account's privacy
setting excludes providers that may train on paid prompts, so the pin as written
has **no admissible route** for this account. All six requests carry the same
provider restriction and would fail identically.

## Evidence

- `5b0b2b65caa6e0805241a8e19c47605369139467cb4ccc546ffc76621e294933.openrouter-404.json`
  — the raw response body as received (6,198 bytes), SHA-256
  `22f3053e128ded031cf734e600d7710a833da26e405d1deb1aae5d19ad626eb0`.
- Dispatch executed by Hermes session
  `local-f265ff1d4ad75c9e9a540cf43bad05d5d5c6c98ba92773a67f3e21bd6d8552a2`
  (profile `teacher-model`, model `deepseek/deepseek-v4.1-flash-1017`).
- The refusal was copied here and removed from `fulfillments/`, so the
  fulfillment directory contains no file that could be mistaken for a teacher
  completion. The replay therefore reports the truthful state: 6 dispatched,
  0 produced, 6 dropped at `teacher_transport`.

## Stage 2 — zero data retention (active)

After the training-tier restriction was removed, the same body was re-dispatched
unchanged and the refusal reason changed to ZDR:

```
HTTP 404 — 0 endpoints out of 1 requested are available matching your guardrail
restrictions and data policy.
Reason: zdr-violation-by-account (1 endpoint excluded)
Configurable at https://openrouter.ai/settings/privacy
```

Evidence: `5b0b2b65caa6….openrouter-404-zdr.json`, SHA-256
`dbc9f929bf9898f146c7cb4292ea5f750aff6f70b6583f86b06550b2b306369f`.

The funnel is unchanged: 57 endpoints, 53 after the tier filter, 1 after the pin's
`provider.only: ["deepseek"]`, then 0 because the account requires
zero-data-retention endpoints and DeepSeek's own endpoint does not offer ZDR.

## Why this was not worked around

- The request body and its SHA-256 key are the pin's contract; adding
  `provider.data_collection: "allow"` or relaxing `provider.only` would change
  the body, change the fulfillment key, and silently substitute a serving route.
- Changing the account-wide privacy posture at
  <https://openrouter.ai/settings/privacy> is the account owner's rights
  decision, not a pilot step. It applies to every key and project under the
  account, not just medsynth.
- Re-pinning to another route is a reviewed change to `docs/teachers.md`.

## Remediation options (owner decision)

1. **Allow providers without zero-data-retention guarantees** in the OpenRouter
   account privacy settings, then rerun the same six requests unchanged. This is
   now the only remaining account-level gate; the training-tier gate is already
   lifted. No repo change.
2. **Re-pin to a ZDR-compliant serving route** for the same catalog id. A reviewed
   change to `docs/teachers.md`.
3. **Re-pin to a route the account already permits** (for example the Merge
   Gateway pin `deepseek-v4.1-flash`, which previously served this same model
   through DigitalOcean). Also a reviewed pin change; the owner has said Merge is
   not in use, so this is recorded for completeness only.

## Configuration drift noticed during the run (not modified)

`profiles/teacher-model/config.yaml` sets `extra_body.provider.only: ["baidu/fp8"]`
for the harness agent's own turns. That does not affect the dispatched request
body (`provider.only: ["deepseek"]`), but it is inconsistent with the pin's
stated serving provider and should be reconciled before the next teacher run.
