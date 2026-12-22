# 26. Integrate ticket branches within one milestone PR

- Status: accepted; supersedes [0018](0018-git-workflow.md); amended by [0028](0028-close-tickets-on-integration.md)
- Date: 2026-12-14

## Context

A blanket ban on agent merges makes the owner integrate every independent
ticket before dependent work can start. The owner needs to test the combined
result and control what lands on `main`, not review a PR per ticket.

## Decision

Start one milestone branch from up-to-date `main` (`feat/…`, `fix/…`,
`docs/…` or `ci/…`). Use conventional commits. Agents may merge only
between that integration branch and its own ticket branches. Use separate
worktrees for concurrent tickets. Open one PR from the integration branch.

Only the owner merges into `main`. Agents never commit to or force-push
`main`, merge PRs or change repository settings.

## Consequences

Test dependencies against the integrated commits, not isolated ticket
branches. Keep issues open until the milestone PR lands. After opening it,
give the owner a test plan and wait for confirmation of merge before
starting the next milestone.
