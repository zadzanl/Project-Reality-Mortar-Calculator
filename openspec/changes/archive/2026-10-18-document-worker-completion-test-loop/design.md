## Context

The application is a Flask static-file server plus browser-side calculator. `calculator/server.py` selects an available port in the 8080-8089 range, prints the URL, and runs with the reloader disabled. `calculator/templates/index.html` exposes map selection, mortar/target coordinate controls, map interaction instructions, and firing-solution result fields. `calculator/static/js/app.js` loads `/maps/list`, loads a selected map, enables calculation, and renders results. Existing automated checks already cover browser-independent JavaScript behavior, Flask routes, processor artifacts, and selected Android preparation steps.

The worker guidance must be usable by junior contributors and agents using the integrated browser tools. It must not imply that opening the page proves processor correctness, that a fixed port is guaranteed, or that a green command covers skipped fixtures and unrelated failures.

## Goals / Non-Goals

**Goals:**

- Define a per-change loop: identify scope, run focused checks, launch the current checkout, perform observable browser actions, test one relevant failure/recovery path, rerun after fixes, and report evidence.
- Make the browser sequence concrete enough to execute with `open_browser_page`, `read_page`, `click_element`, `type_in_page`, navigation/reload, and screenshots where useful.
- Establish stable acceptance observations without hard-coding a map that may not exist on every checkout.
- Preserve the repository's offline, source-of-truth, generated-output, and processor-test safety rules.
- Make Android verification conditional on Android-specific work and explicit when unavailable.

**Non-Goals:**

- Adding Playwright, Selenium, Cypress, or another browser test dependency.
- Creating a new automated end-to-end test suite.
- Making browser smoke testing a substitute for baseline/data comparisons, processor tests, or in-game fixture checks.
- Requiring Android runtime verification for ordinary desktop/frontend changes that do not target Android packaging or runtime.
- Fixing unrelated failures discovered during the loop.

## Decisions

1. **Use a per-change tiered gate.** Every worker applies the smallest relevant set of checks based on changed files; this avoids both the false confidence of homepage-only testing and the cost of running every maintainer pipeline for a CSS-only change.
2. **Use the server's printed URL, not a hard-coded port.** `find_available_port()` may choose any port from 8080 through 8089, so the runbook will instruct workers to observe and use the actual startup output.
3. **Define browser acceptance as expected-versus-observed behavior.** The core scenario will require map-list population, map loading, coordinate/marker interaction, non-empty result fields, and a changed result after changed inputs. A negative/recovery scenario is required when relevant. Screenshots are supplemental, not the sole oracle.
4. **Keep browser checks and artifact checks separate.** Processor and footprint work must use focused processor tests and baseline comparisons; browser smoke only verifies the serving/consumption surface.
5. **Make generated-copy rules explicit.** Frontend source is `calculator/templates/` and `calculator/static/`; `www/` is regenerated. Android work must use the build/sync path before runtime claims are made.
6. **Require honest status categories.** Workers must report PASS, FAIL, SKIPPED, or BLOCKED with the reason and evidence. Missing maps, unavailable browser tools, unavailable devices, and known unrelated failures must not be silently converted into PASS.

## Risks / Trade-offs

- [Risk] A locally available map may differ across machines. → The runbook will require workers to record the actual selected map and avoid invented numeric expected values; use structural/result-state assertions unless a checked-in fixture supplies tolerances.
- [Risk] A browser smoke test can miss data-pipeline regressions. → The affected-layer matrix will require processor tests and baseline comparison for generated-data changes.
- [Risk] The loop becomes too long to use. → Keep a short common loop and conditional branches instead of one universal checklist.
- [Risk] Documentation drifts as controls or commands change. → Reference stable IDs/symbols and require the documentation change itself to be dry-run against the current checkout before adoption.
- [Risk] Android `www/` or packaged assets are stale. → State that `calculator/` is source of truth and require `build-android.bat` or the approved sync/build command for Android-targeted changes.
