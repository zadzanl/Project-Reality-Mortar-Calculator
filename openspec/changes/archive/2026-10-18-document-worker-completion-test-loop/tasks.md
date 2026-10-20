## 1. Document the common worker loop

- [x] 1.1 Add a concise `AGENTS.md` section defining the per-change loop: inspect scope, choose gates, run focused checks, launch the current checkout, browser-check affected behavior, fix within scope, rerun, and report.
- [x] 1.2 Add the required status vocabulary (PASS, FAIL, SKIPPED, BLOCKED) and a completion-report template covering revision, scope, commands, URL, map/inputs, expected versus observed behavior, evidence, and remaining failures.

## 2. Document repository-specific startup and browser verification

- [x] 2.1 Document Windows startup from the repository root using `python calculator/server.py` or the approved launcher, requiring workers to use the printed localhost URL because the server selects ports 8080-8089 and has no auto-reloader.
- [x] 2.2 Document the integrated browser sequence using `open_browser_page`/`navigate_page`, `read_page`, interaction tools, reload/navigation, and screenshots only as supplemental evidence.
- [x] 2.3 Define the valid calculator smoke path: map list, selected map load, enabled controls, coordinate or marker changes, visible elevations, and populated firing-solution fields/status.
- [x] 2.4 Define one relevant negative/recovery path and a stale-result check, without hard-coding a map or numerical oracle that is not guaranteed by the checkout.

## 3. Add affected-layer gates and safety boundaries

- [x] 3.1 Add a small change-scope matrix for frontend/server, processor/generated data, documentation, and Android-targeted work, reusing existing commands rather than adding dependencies.
- [x] 3.2 Include the safe processor command excluding `processor/tests/test_update_manifest.py`, and require workers to record skips, unavailable fixtures, and unrelated failures.
- [x] 3.3 State that `calculator/templates/` and `calculator/static/` are source of truth, `www/` is generated, and Android changes require the existing build/sync path plus separate runtime evidence when available.

## 4. Dry-run and review the guidance

- [x] 4.1 Dry-run the documented desktop/browser sequence against the current checkout with an actually available map and record any command, selector, startup, or expected-state mismatch.
- [x] 4.2 Review the final `AGENTS.md` addition for standalone wording, offline constraints, accessibility/keyboard considerations where relevant, and no claims beyond verified evidence.
- [x] 4.3 Run documentation checks (`git diff --check` and OpenSpec status) and update the change artifacts with the dry-run result before implementation handoff.
