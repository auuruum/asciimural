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
- Check open blockers before starting. A blocker is satisfied once its
  tested change is merged into the milestone branch and that branch is
  pushed. Record the commit in the handoff. A label alone never establishes
  readiness.
- When a ticket's change is pushed to the milestone branch, close it
  (`gh issue close N --comment ...`) naming the commit and what was and was
  not verified (ADR 0028). Still reference each ticket in the final PR.

**PRs as a request surface: no.**
