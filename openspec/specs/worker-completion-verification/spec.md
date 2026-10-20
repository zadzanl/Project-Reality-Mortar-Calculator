# worker-completion-verification Specification

## Purpose
TBD - created by archiving change document-worker-completion-test-loop. Update Purpose after archive.
## Requirements
### Requirement: Workers SHALL use a scope-appropriate completion loop

A worker SHALL identify the changed layer, run the smallest relevant automated checks, perform browser verification for affected user-facing behavior, and report any skipped or blocked evidence before declaring the change complete.

#### Scenario: Frontend or server change is verified
- **WHEN** a worker changes `calculator/templates/`, `calculator/static/`, or `calculator/server.py`
- **THEN** the worker runs the relevant existing tests, launches the current checkout, verifies the affected behavior in the integrated browser, and records expected versus observed results

#### Scenario: Processor or generated-data change is verified
- **WHEN** a worker changes `processor/` or generated map artifacts
- **THEN** the worker runs focused processor tests and the applicable baseline/data comparison, while treating browser smoke as supplemental evidence rather than the data gate

#### Scenario: Unavailable evidence is encountered
- **WHEN** a required tool, fixture, map, device, or runtime is unavailable
- **THEN** the worker reports the check as BLOCKED or SKIPPED with a reason and does not claim that evidence as PASS

### Requirement: The browser loop SHALL test observable calculator behavior

The runbook SHALL instruct a worker to use the integrated browser tools to inspect the current page, select an available map, wait for map loading, change mortar and target inputs or markers, and verify visible firing-solution fields and status behavior.

#### Scenario: Valid calculator smoke path
- **WHEN** the local server is running and an available map is selected
- **THEN** the browser shows the map loaded state, enabled calculation controls, updated coordinate/elevation displays, and non-empty distance, azimuth, height delta, mils, degrees, time-of-flight, and status outputs after calculation

#### Scenario: Input change is not stale
- **WHEN** the worker changes a coordinate or marker position and recalculates
- **THEN** at least one relevant displayed result changes or the worker records why the chosen input is expected not to change it

#### Scenario: Negative or recovery path
- **WHEN** a relevant invalid input, unavailable artifact, or failed load path is exercised
- **THEN** the UI presents an explicit error/warning state and a subsequent valid input or retry returns to the expected usable state without silently presenting stale results

### Requirement: The runbook SHALL preserve repository safety boundaries

The guidance SHALL identify `calculator/templates/` and `calculator/static/` as browser source of truth, prohibit direct edits to generated `www/`, preserve offline/local vendor expectations, and include the safe processor pytest exclusion.

#### Scenario: Android-targeted change
- **WHEN** a change targets Android packaging or runtime
- **THEN** the worker regenerates/synchronizes from source, verifies the packaged path separately, and reports runtime verification as pending or blocked when no device/emulator is available

#### Scenario: Processor tests are run
- **WHEN** a worker runs the processor test suite
- **THEN** the documented command excludes `processor/tests/test_update_manifest.py` and the worker records any unrelated failures rather than modifying raw manifests to obtain a green result

### Requirement: Completion reports SHALL be auditable

A worker SHALL report the revision and changed scope, commands and outcomes, browser URL, selected map and inputs, expected versus observed behavior, evidence locations, and all skipped, blocked, or unrelated failures.

#### Scenario: Completion report is produced
- **WHEN** the worker finishes the loop
- **THEN** another worker can identify what was tested, what was not tested, and why without rerunning the entire investigation

