---
name: merge-pr
description: Review and land contributor PRs with Git attribution, release credit and follow-up.
---

# Contributor PRs

For authors other than RamazanKara on Rubylight or Nightjar, inspect the diff, commits, author identities, comments and reviews. Apply Nightjar changes only under `Rubylight/client/`. Check compatibility and platform rules in the applicable agent guides.

1. Preserve each Git author when cherry-picking. For adapted or squashed work keep the main contributor as author or add standalone `Co-authored-by: Full Name <email>` trailers after a blank line. Use the commit identity or the contributor's GitHub noreply address. Never put trailers in bullets.
2. Verify every contributor before pushing with `git log <base>..HEAD --format='%h %an <%ae> | %(trailers:key=Co-authored-by,valueonly)'`.
3. Add a user-facing fragment under `rust/release/notes.d/` or `client/notes.d/` (`## en` or `## desktop`). End the bullet with `Thanks to **Name** (@login, #N).` above any `<details>`. Use full URLs across repositories. Keep port credits out of notes.
4. Add a new contributor to `CONTRIBUTORS.md` or `client/CONTRIBUTORS.md` and to `www/src/components/legal/cast.ts`. The website's test compares them.
5. Before landing a change in `client/`, check that its author gave the [App Store Distribution Exception](../../../client/APP-STORE-EXCEPTION.md): the box in the pull request, a yes in its thread, or an earlier yes in [nightjar#527](https://github.com/RamazanKara/nightjar/issues/527). If not, ask once in the pull request. Without a yes it may still land, but its code stays out of the App Store build (feature `app-store`): say so in the commit message. Nobody can give it for code ported from another project; credit that in `NOTICE` as usual.
6. Run `python3 tools/dev.py check --local`, `python3 tools/code_map.py check`, `python3 tools/arch_check.py --check-stale` and `git diff --check`. Include required Windows checks, including Windows-only desktop changes. Get independent read-only review before merge. Pull requests start no checks on GitHub ([what a pull request runs](../../../docs/building.md#what-a-pull-request-runs)); test the change together with the branch it is merged into.
7. Once on main, thank the contributor with the exact landed SHA and next-build status. Close the PR without asking and remove the finished worktree and branch.
