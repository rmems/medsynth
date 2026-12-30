# Merge queue

Keep queue requests on hold until the configuration lands on `main` and
Mergify reports the expected conditions. Confirm that GitHub branch rules
route updates to `main` through Mergify before relying on the queue for
enforcement. The owner must authorize any ruleset changes. See Mergify's
[exclusive mode](https://docs.mergify.com/merge-queue/deploy/#approach-2-exclusive-mode).
Provision the `mergify-ready` label at activation and keep Test Engine in
collection-only mode.

1. Record the PR head and current `main` SHAs. Bring the head up to date and
   confirm any stack predecessors have landed.
2. Verify the automated checks on that head from the publishers named in
   [the queue configuration](../.mergify.yml). The GitHub Actions `qlty` job
   must pass. A separate Qlty usage-only quota notice may be informational.
3. Record completed review evidence for required reviewers without a reliable
   success check, including Codex security review and CodeRabbit when it
   skips automatic review. Include any other requested reviews. Pending,
   skipped, or quota-blocked reviews require completion before qualification.
   Confirm that review requests, changes requested, and unresolved threads
   are cleared.
4. As `rmems`, post the `medsynth/reviewed-head` success status on the
   reviewed commit with a link to the evidence. Verify that the current
   status on that SHA was posted by `rmems` before applying `mergify-ready`
   and requesting the queue with `@mergifyio queue`. Mergify matches the
   status context by name and separately restricts who can request the queue.

A push or base change invalidates qualification. Cancel any pending queue
request and remove the label before qualifying the PR again. The queue
checks a current PR head in place. If Mergify creates a temporary batch
commit, hold the queue and investigate before proceeding.

## CodeFactor

Verify analysis on `main` and pull requests in the dashboard before
activation. Keep security, complexity, and duplication analysis enabled.
MedSynth has no repository-specific CodeFactor suppressions or exclusions.
Use the documented [tool settings](https://docs.codefactor.io/bootcamp/analysis-tools/)
for tool-specific configuration and [Ignore Files](https://docs.codefactor.io/common-tasks/ignoring-files/)
for any verified generated, vendor, or build paths.
