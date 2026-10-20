## Why

Future workers are told to verify their work, but `AGENTS.md` does not yet give them a repeatable completion loop tied to this repository's actual Flask server, browser controls, offline map data, and layer-specific test commands. This change turns that expectation into an evidence-based per-change gate so workers can distinguish verified behavior from skipped, blocked, or unrelated failures.

## What Changes

- Add a standalone worker completion and verification loop to `AGENTS.md`.
- Document how to identify the affected layer and select the applicable automated checks.
- Document the Windows startup flow for `calculator/server.py`, including using the printed port and stopping only the worker-owned server.
- Document integrated browser-tool actions for page inspection, map loading, coordinate changes, firing-solution verification, one negative/recovery path, and evidence capture.
- Separate desktop browser verification from processor/data regression checks and conditional Android packaging/runtime checks.
- Define a required completion report containing revision, scope, commands, browser URL, inputs, expected/observed results, evidence, and skipped or blocked checks.

## Capabilities

### New Capabilities
- `worker-completion-verification`: A repository-specific, per-change verification loop and reporting contract for future workers.

### Modified Capabilities
- None.

## Impact

- Documentation: `AGENTS.md` is the implementation target.
- Existing commands and tests are reused: `npm test`, targeted Flask tests, the safe processor pytest command, baseline capture/compare, and conditional Android build/sync commands.
- No application code, generated map data, dependencies, APIs, physics constants, or browser automation framework are added.
