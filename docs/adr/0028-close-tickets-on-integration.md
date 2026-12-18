# 28. Close tickets when their work is pushed to the milestone branch

- Status: accepted; amends [0026](0026-milestone-integration.md)
- Date: 2026-12-14

## Context

0026 kept every ticket open until the owner merged the milestone PR. On a
33-ticket milestone the parent issue then shows 0% progress for weeks, and the
owner cannot tell finished work from pending work.

## Decision

A ticket is done when its tested change is merged into the milestone branch
and that branch is pushed to GitHub. Then close the ticket with a comment
naming the commit and what was and was not verified (build, automated tests,
native hardware). Only the owner merges into `main`.

## Consequences

The parent issue's sub-issue counter shows real progress. A closed blocker
satisfies its dependents. Native checks still outstanding stay listed in the
closing comment and in the final test checklist. If later work finds a
defect, reopen the ticket or file a new one.
