# Orchestration Record: document-worker-completion-test-loop

## Intent
Implement the approved OpenSpec change by adding a concrete, per-change worker completion and integrated-browser verification loop to `AGENTS.md`.

## Constraints
- Documentation-first implementation; do not alter application behavior, physics constants, generated map data, `www/`, or Android assets directly.
- Reuse existing tests and commands; add no browser automation dependency.
- Preserve offline/source-of-truth rules and the safe processor pytest exclusion.
- Android verification is conditional on Android-targeted work.
- Current environment: Windows; Python 3.11.4, Node v24.11.0, NumPy 1.26.4 from prior verified context.

## Decisions
- Per-change gate, not release-only.
- Browser smoke is required for affected user-facing/server behavior, not a substitute for processor/data gates.
- Unavailable evidence is BLOCKED or SKIPPED, never silently PASS.
- Use the actual printed Flask URL because ports 8080-8089 are selected dynamically.

## Evidence
- OpenSpec artifacts complete: proposal, design, spec, tasks.
- Repository inspection identified `calculator/server.py`, `calculator/templates/index.html`, `calculator/static/js/app.js`, existing JS/Flask/processor tests, and Android build script.
- Official VS Code browser testing guidance fetched: define observable acceptance criteria before interaction.

## Handoffs
- Veteran review: SEND IT; scope valid and no user clarification required.
- Implementation worker: completed Revision 2; `AGENTS.md` and change artifacts updated, no application/generated files changed.
- Review Orchestrator: `review-002.md` APPROVED; execution health COMPLETE.

## Verification
- Planned: inspect diff, `git diff --check`, OpenSpec status, dry-run the browser guidance against current checkout, and report any unavailable runtime evidence.

## Revisions
- Revision 1: approved plan transitioned to implementation on 2026-10-18.
- Revision 2: addressed review-001 findings only. Cleared `AGENTS.md` skip-worktree with `git update-index --no-skip-worktree AGENTS.md`; `git ls-files -v` now reports `H`, and the visible diff plus pre-existing unrelated AGENTS edits were preserved and attributed in `artifacts/implementation/impl-002.md`. Corrected the browser negative/recovery example, exact frontend/server gates, baseline-fixture rule, and Android regeneration-versus-sync wording. Tasks remain 12/12 checked.

### Revision 2 evidence and verification
- `npm test` — PASS: all JavaScript suites passed.
- `python -m pytest calculator/tests/test_server.py` — PASS: 7 passed.
- `python -m pytest processor/tests/ --ignore=processor/tests/test_update_manifest.py` — PASS: 143 passed.
- Baseline comparison — BLOCKED: no validated fixture was supplied for this change; another change's similarly named artifact was not used.
- Fresh owned server — PASS startup at the printed `http://localhost:8081`; browser evidence is in `artifacts/browser-evidence-002.md`. Verified cleared-storage pre-load state, exact native alert `Please load a map first`, Adak load, markers, elevations, full firing solution, and changed-input refresh. Stored-map reload restored Adak and enabled Calculate, so the prior unconditional reload claim was removed. Ordinary click/keypress tool behavior was not overstated after timeouts; dispatched browser events supplied the captured evidence.
- Android build/device — SKIPPED: docs-only change; no Android-targeted source work.
- `git diff --check` — PASS (only CRLF conversion warnings for the working tree and unrelated `processor/render_qa.py`).
- `openspec validate document-worker-completion-test-loop --strict` — PASS: change valid.
- `openspec instructions apply --change document-worker-completion-test-loop --json` — PASS: 12/12 tasks complete, state `all_done`.
- No application, generated-data, `www/`, or Android asset fixes were made. The owned async server was stopped after evidence collection.
- Revision 3: review-002 approved the remediation. Confirmed `AGENTS.md` is visible/tracked, the negative/recovery path is reachable and evidenced, commands are explicit, Android regeneration precedes sync, and no blocking findings remain. Change is implementation-complete and ready for optional archive; archive was not performed because the user requested implementation, not archival.
