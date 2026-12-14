# Issue tracker: GitHub

Use GitHub Issues in `auuruum/asciimural` for specs and tickets. Verify the
target with `gh repo view --json nameWithOwner` before publishing. Use
`gh issue view NUMBER --json title,body,labels,comments,parent,blockedBy`
to read a ticket, then read its parent spec and comments too.

- Publish the spec as a parent issue. Show the proposed tickets and
  dependencies to the owner before creating them.
- Create one sub-issue per independently testable slice, blockers first:
  `gh issue create --parent SPEC --label ready-for-agent --title TITLE --body-file FILE`.
  Add `--blocked-by N,M` for native GitHub dependencies, not a second list
  in the body. To add an edge later: `gh issue edit CHILD --add-blocked-by N`.
- Check open blockers before starting. Within a single milestone PR,
  tickets stay open until merge: a blocker is satisfied for dependent
  work only once its tested change is in the integration branch. Record
  that commit in the handoff. A label alone never establishes readiness.
- Link the spec and each completed ticket from the milestone PR with a
  separate `Closes #NUMBER` reference. Let GitHub close them when the owner
  merges into `main`; do not close them when a ticket branch lands.

**PRs as a request surface: no.**
