# Shared-map payload reduction worklog

## 2026-11-21 — approved implementation, Phase A

The user approved the existing plan and requested useful subagent delegation. Two independent researchers inspected processing and runtime contracts. Three implementation workers built baseline/report tooling, notebook processing helpers/tests, and a production-sampler accuracy harness. Conversion remains in the established notebooks; tests execute extracted actual functions without running setup/upload cells.

An independent shared baseline was copied and hashed outside the repository: 369,135,025 bytes total, 368,490,253 map bytes, 85 maps. See `artifacts/baseline-manifest.json` and `artifacts/impl-baseline.md` for inventory and location. The earlier plan total was arithmetically inconsistent; this measured manifest is authoritative.

Tripwires addressed uint16 coercion/overflow, half-up rounding, the production Y flip, identical-root/checksum comparisons, ambiguous compressed suffixes, malformed asset metadata and metadata symlink read ordering. Parent's five final targeted regression cases failed before repairs; the final combined focused suite passed 41 tests. JavaScript aggregate tests, direct integration and map self-tests passed in independent review. Temporary fixture stage/validate/contour/validate passed. Full notebooks were not executed because setup/upload/live-write cells are unsafe for this workflow and Jupyter is unavailable.

Three Phase A review rounds ran. Final verdict: **NEEDS_REVISION — ESCALATE**, execution health **DEGRADED**. Prior defects were closed, but Security/S-1 S-01 reproduced redirected writes through predictable temporary-file symlinks in image generation. The review budget is exhausted. A separately authorized, narrowly scoped temporary-file repair and new review are required before real candidate generation. See `artifacts/review-phase-a-r3.md` for evidence and exact closure criteria.

No live maps, runtime files, generated www/Android assets, dependencies, commits or pushes were changed. No optimized size ratio, actual 85-map candidate accuracy, browser behavior, Android APK or in-game impact evidence exists. OpenSpec tasks 1.1 and 1.2 are complete; remaining tasks stay unchecked. No promotion is authorized.

## 2026-11-21 — authorized parent-boundary repair

`review-security-r1.md` found symlinked parent directories could redirect optimizer, staging, and contour writes. An initial inline notebook edit did not persist and its two new tests failed; this was verified rather than ignored. The persisted fix adds final notebook wrapper cells that reject existing symlink components before delegating to the original helpers. The AST test harness was updated to execute wrapper assignment dependencies, exposing the real guarded entry points.

Evidence: parent optimizer/staging tests passed (2); complete focused Python suites passed (46); remaining JavaScript/JSON/diff gates are being rerun. No real candidates, live maps, www/Android assets, dependencies, commits or pushes changed. A fresh security review is required before candidate generation.

## Current pause — security review not approved

Subsequent security reviews r2–r4 found Windows junction handling, notebook rerun behavior, and an ineffective copied-namespace regression test. Repairs introduced private process base functions and immutable guarded wrappers; the contour base was renamed private after r4. Current focused Python suites pass 50 tests and diff checks pass, but the latest change has not been reviewed and the active-namespace rerun proof gap and sentinel-refresh documentation remain open.

The orchestrator continued beyond the three-round security review budget; this was an error. Work is paused pending user direction, with no further repair loop authorized. No optimized candidate or live replacement occurred. See task-record Revision 8 and review-security-r4.md for the precise unresolved state. The size-reduction and accuracy targets are still unmeasured.