# 18. Git workflow

- Status: superseded by [0026](0026-milestone-integration.md)
- Date: 2026-12-09

## Context

Agents write much of the code. The owner must stay in control of what lands.

## Decision

- Never commit to `main`, except the very first commit.
- Every change: branch from up-to-date `main` (`feat/…`, `fix/…`, `docs/…`,
  `ci/…`), then a pull request.
- **Only the owner merges**; agents never merge.
- Conventional commits (`feat(wayland): …`), so `CHANGELOG.md` can be
  generated later.
- No GitHub branch protection for now.

## Consequences

- One milestone = one branch and one pull request, then a stop for owner
  testing.
