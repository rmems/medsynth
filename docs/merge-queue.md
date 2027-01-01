# Merge queue

The proposed queue is locked. Both stages require `base=main` and
`base!=main`, so neither can pass. The queue and requeue commands share that
hold and still require `rmems`. Command restrictions verify who requested the
queue. Review evidence must independently establish what was reviewed.

## Landing the hold

The current configuration on `main` governs merges until the hold lands.
Before merging the hold, have the owner pause the live queue for `main`,
remove queued PRs, and cancel pending queue requests. Ask contributors to
hold new requests, since [a paused queue can still accept them](https://docs.mergify.com/merge-queue/pause/).
Verify the pause and that the queue and pending requests are empty. Merge
the reviewed hold PR through the existing GitHub merge path with its checks
and protections, then verify the hold on `main`. Keep the queue paused
through the activation steps below.

## Before activation

1. Verify a trusted GitHub App can attest that the authorized maintainer
   completed review for this repository, PR number, head SHA, and current
   target base SHA. Require the app-qualified check. A user-posted status or
   a check with a matching name from another publisher cannot qualify.
2. Verify the attestation in both stages. At entry Mergify reads checks on
   the PR head. At merge it reads checks on the commit tested by the queue.
   Require the tested commit to be the attested PR head. A temporary batch
   commit, missing evidence, or any mismatch in PR, head, or base keeps
   the queue on hold. Passing in-place checks in a test is insufficient to
   establish what happens when the queue tests a different commit.
3. Validate the replacement policy in a test environment. Once both stages
   enforce the checks above, land the reviewed activation PR through the
   existing GitHub merge path and follow all existing checks and protections.
   Keep queue requests paused throughout the cutover.
4. Verify the replacement configuration on `main`. Record the current
   GitHub ruleset configuration and confirm who has authority to restore it.
   With the owner's authorization, enable and verify an active ruleset
   targeting `main` with **Restrict updates** and Mergify as the only exempt
   actor. This order preserves a way to merge the activation PR while the
   queue is on hold.
   See [Mergify exclusive mode](https://docs.mergify.com/merge-queue/deploy/#approach-2-exclusive-mode).
5. Once the ruleset and both stages are verified, recheck the queue and
   cancel any requests that arrived during the pause. Provision the
   `mergify-ready` label, then resume queue processing and accept fresh,
   qualified manual requests. Keep Test Engine in collection-only mode.

If verification on `main` fails, keep or return the queue to a paused state
and clear pending requests. Have the authorized owner restore the recorded
GitHub ruleset configuration, then land the fix through the existing
reviewed GitHub merge path. Repeat the activation checks before resuming
queue processing.

## Qualifying a pull request after activation

1. Bring the PR head up to date with `main` and confirm stack predecessors
   have landed. Verify the automated checks on that head from the publishers
   in [the queue configuration](../.mergify.yml). The GitHub Actions `qlty`
   job must pass. A separate Qlty usage-only quota notice may be informational.
2. Record completed review evidence for reviewers without a reliable success
   check, including Codex security review, CodeRabbit if it skips automatic
   review, and any other requested reviews. Pending, skipped, or quota-blocked
   reviews need completion. Clear review requests, changes requested, and
   unresolved threads.
3. Verify the trusted review evidence is current for the PR, head, and base.
   As `rmems`, apply `mergify-ready` and submit the manual queue request.

A push, retarget, or new base SHA invalidates qualification. Cancel a pending
request and remove the label before qualifying the PR again.

## CodeFactor

Verify analysis on `main` and pull requests in the dashboard before
activation. Keep security, complexity, and duplication analysis enabled.
MedSynth has no repository-specific CodeFactor suppressions or exclusions.
Use the documented [tool settings](https://docs.codefactor.io/bootcamp/analysis-tools/)
for tool-specific configuration and [Ignore Files](https://docs.codefactor.io/common-tasks/ignoring-files/)
for any verified generated, vendor, or build paths.
