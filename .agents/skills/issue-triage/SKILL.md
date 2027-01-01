---
name: issue-triage
description: Triage Rubylight or Nightjar issues, reproduce symptoms and follow up with reporters.
---

# Triage

1. Read the body and comments. Search open and closed duplicates **and** the reporter's earlier issues (`gh issue list -R <repo> --author <login> --state all`) so prior requests, tradeoffs or settings are not misread as new bugs. Target `RamazanKara/Rubylight` or `RamazanKara/nightjar` explicitly (`gh -R <repo>`).
2. Treat reporter- or AI-written summaries, metrics, comparisons and diagnoses as unverified leads — verify every claim against the raw logs across all sessions (not just cherry-picked windows), current code and `git log` (including logging/metric-definition changes and earlier design decisions).
3. Compare the exact version from form, log or diagnostics with published releases. Avoid repeating `issue-version-check.yml` comments. The triage bot's findings, also when it stayed silent, are in the summary of its run (`gh run list -R <repo> --workflow triage.yml`, titled with the issue number): a lead to verify, not a result. For older builds check `git log <tag>..origin/main -- <area>` and `git tag --contains <sha>` before claiming a fix shipped.
4. Isolate each attachment in a fresh directory outside Git. Never execute it. Use `python -I` to read data. Never repost private logs or dumps.
   - Host `butterpollo-support.zip` contains diagnostics, logs and available crash data. Otherwise request `C:\ProgramData\Butterpollo\config\logs\butterpollo.log` and adjacent `service.log`.
   - Nightjar exports `nightjar-problem.txt` via Settings → App → Report a problem. Search the relevant troubleshooting guide and reproduce with the narrowest test. Isolate hardware runs.

## Decide and reply

- Prioritize meaningful bugs and broad user needs. Fix the root cause with a regression test, focused checks and fragment in `rust/release/notes.d/` or `client/notes.d/`. Explain any better measured default or simpler fix.
- Never ship a requested change or override that failed measurement, lacks evidence of real harm on the affected path, regresses latency or smoothness on healthy setups, or silently breaks an explicit manual or `off` escape hatch — push back with the measured tradeoff instead of granting the request.
- Leave major design, protocol or breaking changes and borderline decisions open with a proposal. For missing evidence request only what's needed and label `needs info`.
- Move new facts to the original, link it, label `duplicate` and close duplicates. Explain and close niche, high-maintenance, unsupported or placebo requests as `not planned`. RamazanKara decides on every new feature: don't build one, and don't merge a pull request with one, before that word. Bring requests together as a short list with what each does, who asked, what it costs and a recommendation. Recommend only what many players would use, what stays small and costs nobody else anything: one person's setup is no reason. Wishes are voted on in [Ideas](https://github.com/RamazanKara/Rubylight/discussions/categories/ideas), for both apps, and issues are for faults only: on a wish filed as an issue take off the label `bug`, then set `wish`, and `wishes.yml` answers and closes it. Give each new idea the label of its group, such as `While you play`: only then does it appear on the pinned list (`wish-list.yml`). Close an idea as resolved, with a link to the release, once it is out. Never promise a feature or a date, and never invite lists of requests. Never work around third-party host bugs in Nightjar.
- Keep reporters updated. Once landed, reply without asking, name the fix and shipped version or next build, request a retest and close. Keep local testing limitations in maintainer reports. Never claim unrun tests passed. No mod names or port credits.
- For outside contributions follow [merge-pr](../merge-pr/SKILL.md).
