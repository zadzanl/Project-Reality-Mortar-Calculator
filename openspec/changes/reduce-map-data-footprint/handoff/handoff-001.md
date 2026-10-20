# Handoff Brief: handoff-001

- **Brief ID:** handoff-001
- **Source change:** `reduce-map-data-footprint`
- **Generated:** 2026-10-19
- **Handoff Status:** Ready
- **Mode:** Recovery handoff (chat-session recovery). The precursor agent stopped mid-orchestration due to an OpenAI API rejection, immediately after two Explorer subagents returned regeneration-readiness research. No work was lost; no mutation was in flight.
- **Suggested branch:** Stay on `feat/opening-flow-simulator`. Do NOT switch, stash, or clean. The branch carries unrelated in-flight flow-simulator edits that must be preserved.
- **Snapshot note:** This brief reflects the working tree as of 2026-10-19. Trust your local state over this snapshot (see Reconciliation Rule).

---

## Repo Context

- **Project:** Project Reality: BF2 mortar firing-solutions calculator. Flask serves static files; all math runs in the browser. Fully offline.
- **Environment:** Windows, Python 3.11.4, Node 24.11.0, repo root `C:\Projects\Project_Reality-Mortar-Calculator`.
- **Truth precedence:** `AGENTS.md` at repo root is the first file to read. Its physics constants are non-negotiable: gravity `14.86`, projectile speed `148.64`, max range `1500 m`, height formula `pixel_value / 65535.0 * height_scale`. Never change these.
- **Safety rules:**
  - Never bulk-read `processed_maps/` (~11.5 GB, 22,093 files) or `raw_map_data/` (~8 GB). Probe with listings/sizes only.
  - Never modify `raw_map_data/`.
  - `the_falklands` is excluded from all processing.
  - Safe processor test command: `python -m pytest processor/tests/ --ignore=processor/tests/test_update_manifest.py` (the ignored test overwrites a raw manifest checksum at import time).
  - App source of truth is `calculator/templates/` and `calculator/static/`; never edit generated `www/` directly.
- **Status vocabulary:** PASS = verified expected behavior; FAIL = ran, unexpected; SKIPPED = not applicable, with reason; BLOCKED = evidence unavailable, with missing evidence. Unavailable evidence is never PASS. Never make unverified positive claims.

## Current State

### Done (verified, reviewed)

- **Tasks 1.1–3.4 complete** (12/20): baseline harness, obstruction gzip compaction (0.1 m rounding), terrain format 1.2 quantization with multi-version loader. Scoped 8-map regeneration passed baseline compare with 0 exceedances. Dual victory audits confirmed Phase 3.
- **Additional packaging phase APPROVED** (`artifacts/review/review-packaging-005.md`): `processor/package_runtime.py` builds a fail-closed Android base package (metadata + one heightmap + optional minimap; flow/terrain/obstruction/QA excluded). `build-android.bat`, `build-android.sh`, and `.github/workflows/build-release.yml` now call it; recursive `processed_maps` copying and global `.gz` renaming removed. 26 focused tests pass. Security Assurance PASS (`security-packaging-003.md`).
- **Real disposable package probe:** 85 maps, 255 files, **304,945,090 bytes** staged base payload, zero missing minimaps. This is a staging-tree byte total — NOT an APK/AAB/download-size measurement.
- **Worklog and task-record at Revision 10** (`worklog.md`, `artifacts/implementation/task-record.md`).

### Just completed (precursor's last action)

Two read-only Explorer research passes, both returned and verified on disk:

1. `artifacts/research/research-regeneration-readiness-001.md` — **Proceed per-map only; never use no-argument all-map invocations.** 85 manifest maps; 84 eligible; `andromeda` is BLOCKED (missing `raw_map_data/andromeda/server.zip`, `client.zip`, `gamelayers.json`, and any obstruction artifact). The three scripts select different default populations (extraction 84, terrain 85, flow 84), so a no-argument run is not one consistent pipeline and would build `andromeda` terrain from empty obstruction fallback. The exact 84 eligible map names and the exact per-map command sequence are in that file. Artifact existence + `git diff --check` verified (`artifact_check=PASS`).
2. `artifacts/research/research-regeneration-safety-001.md` — Per-map scope confirmed by source inspection for all three writers; obstruction writer is single-file atomic; terrain writer is per-map but NOT whole-map atomic (partial output possible on failure); flow v2 publication is staged with pointer-last activation, legacy flow writes are direct. Baseline-compare validity caveat: processor source is dirty, and the baseline records no source revision — freeze/record the source boundary and run an unchanged compare BEFORE regenerating. Do NOT run `build-android.bat` as one step; split package preparation from APK compilation. Exact metadata-only size commands are in that file.

### Blocked / pending

- **OpenSpec tasks 4.1–5.4** (8 tasks) — the entire remaining scope, assigned below.
- `andromeda` source recovery is unresolved. It must not be silently omitted from any "all maps" completion claim.
- Android build/sync, browser smoke, device/emulator runtime: unverified.
- Residual documented limits: Windows junction/reparse-point detection, concurrent TOCTOU, crash consistency (packaging helper).

## Assigned Tasks

Change-level handoff of all remaining tasks, 4.1–5.4, executed in order with a Review Orchestrator pass after each phase.

### 4.1 Regenerate all maps

- Use the explicit 84-map list from `research-regeneration-readiness-001.md` (NOT no-argument invocations). Per map, in order:
  ```powershell
  python processor/extract_obstructions.py <map>
  python processor/build_terrain_cost.py <map>
  python processor/build_flow_fields.py --workers 1 <map>
  ```
  with `$LASTEXITCODE` checks between steps. A ready-made preflight + loop script (inspected, not yet run) is in the readiness artifact.
- Do NOT run `python processor/generate_maps_list.py` — the root manifest already matches the 85 processed-map directories.
- `the_falklands` stays excluded. `andromeda` is skipped (missing inputs) and recorded as BLOCKED.
- Terrain writer is not whole-map atomic: if a map fails mid-write, record it, do not silently continue to flow for that map.

### 4.2 Baseline compare

- First run an unchanged compare to establish the pre-regeneration boundary:
  ```powershell
  python processor/baseline.py compare --baseline openspec/changes/reduce-map-data-footprint/artifacts/baseline-pre-change.json --report <report-outside-protected-trees>
  ```
- After regeneration, compare again and iterate on writer bugs until all tolerances pass. Record the final report in the change artifacts. Note the dirty-source caveat from the safety research when interpreting diffs.

### 4.3 Measure

- Measure `processed_maps/` with the metadata-only command in `research-regeneration-safety-001.md` §4.1. If the ~3–4 GB target is missed, apply design decision D3 (gzip `.bin` grids, native browser decode) and re-verify; otherwise record why D3 was skipped.
- Keep staged-package bytes (304,945,090), APK archive, AAB, Play download, and installed size as separate measurements. Never conflate them.

### 4.4 Firing-solution spot check

- Node fixture is feasible (ballistics.js is pure ESM; `node --test processor/tests/test_baseline_firing.mjs` already passed, 6 tests). Run it post-regeneration; supplement with manual QA of fixed mortar/target pairs on `adak` and `muttrah_city_2` if needed.

### 5.1 Cleanup (only after 4.x evidence)

- Delete legacy `obstructions.json` only after all readers are verified against gzip and baseline/raster checks pass (full gate list in `research-regeneration-safety-001.md` §5.1).
- Remove stale flow generations only by active-pointer reachability with an explicit retention policy.
- Remove orphaned map folders absent from the manifest; confirm no loader references remain via search.

### 5.2 Resync and smoke

- Rebuild `www/` via `build-android.bat`, then `npx cap sync android`. Treat package preparation and APK compilation as separate gates.
- Browser smoke per AGENTS.md: map list populates, map loads, markers, Calculate enables, results refresh on input change, negative/recovery path (clear `localStorage`, reload, Enter on dropdown without map → native alert).

### 5.3 Docs

- Update `AGENTS.md` format references (terrain format 1.2, `obstructions.json.gz`, baseline harness usage) and `processed_maps/README.md` if it names formats.

### 5.4 Final verification

- Safe pytest suite, baseline compare re-run, exact final sizes, and an honest report of what was and was not verified (completion report template in AGENTS.md).

## Relevant Files

- `AGENTS.md` — project contract, physics constants, pipeline reference, verification workflow.
- `openspec/changes/reduce-map-data-footprint/proposal.md`, `design.md`, `tasks.md`, `worklog.md` — change definition and history (Revision 10).
- `artifacts/implementation/task-record.md` — running task record (Revision 10).
- `artifacts/research/research-regeneration-readiness-001.md` — exact per-map commands, 84-map eligible list, coverage inventory, `andromeda` blocker.
- `artifacts/research/research-regeneration-safety-001.md` — writer safety profiles, baseline-validity caveat, size commands, cleanup gates, Android staging split.
- `artifacts/review/review-packaging-005.md` — approved packaging review with explicit unverified scope.
- `artifacts/baseline-pre-change.json` — baseline anchor (8 maps); `artifacts/compare-unchanged-report.json`, `artifacts/compare-phase3-8maps-report.json` — prior compare evidence.
- `processor/package_runtime.py`, `processor/tests/test_package_runtime.py` — approved packaging helper (26 tests).
- `processor/extract_obstructions.py`, `processor/build_terrain_cost.py`, `processor/build_flow_fields.py`, `processor/terrain_artifact.py`, `processor/baseline.py` — regeneration/compare writers (several are dirty from unrelated flow work — preserve, do not revert).

## Reconciliation Rule

This brief is a snapshot. Your local checkout is the truth. Before acting, re-run `git status --short --branch` and `openspec status --change "reduce-map-data-footprint" --json`; if local state disagrees with this brief (new commits, new revisions, resolved blockers), trust the local state and note the discrepancy in your first worklog entry.

## Before You Start

Send a pre-work acknowledgement before substantive edits:

1. Confirm you have read this brief, `AGENTS.md`, the worklog tail (Revision 10), and both regeneration research artifacts.
2. Confirm the task-record revision you are starting from (expect Revision 10).
3. Confirm `git status` shows the expected dirty paths and no unexpected tracked changes under `processed_maps/`, `mapsList.json`, `raw_map_data/`, or `raw_game_data/`.
4. State which task (4.1 first) you are starting and any discrepancy found.

## When You're Done

- Per phase: smallest correct change, focused verification, Raw Implementation Report, then dispatch the Review Orchestrator. Never self-approve. Max 3 revision loops per phase, then escalate.
- After each accepted phase: append a new worklog revision and update `artifacts/implementation/task-record.md`. Only the local orchestrator modifies `tasks.md` checkboxes.
- Final report must use the AGENTS.md completion template: revision, scope, per-command PASS/FAIL/SKIPPED/BLOCKED, browser URL, selected map/inputs, expected vs observed, evidence, skipped/blocked items, unrelated failures.

### Verification matrix

| Gate | Command / method | Required result |
|---|---|---|
| Safe processor suite | `python -m pytest processor/tests/ --ignore=processor/tests/test_update_manifest.py` | exit 0 (pre-existing flow-work failures documented if still present) |
| Packaging tests | `python -m pytest processor/tests/test_package_runtime.py -q` | 26 passed |
| Node firing fixture | `node --test processor/tests/test_baseline_firing.mjs` | 6 passed |
| Frontend | `npm test` | all passed |
| Baseline compare | `python processor/baseline.py compare --baseline .../baseline-pre-change.json --report <tmp>` | 0 exceedances, expected inventory changes only |
| Size | metadata-only `Get-ChildItem` sums (see safety research §4) | recorded separately per layer |
| Browser smoke | AGENTS.md smoke path via integrated browser | all observable criteria PASS or explicitly SKIPPED/BLOCKED |
| Android | `build-android.bat` + `npx cap sync android` | assets regenerated; APK/AAB size measured separately; device runtime BLOCKED/PENDING if unavailable |

## Constraints

- Never change physics constants (14.86, 148.64, 1500, 65535 formula).
- No new dependencies without asking. No unrequested abstractions. Fewest line changes.
- Do not revert, stash, or "tidy" the unrelated dirty flow-simulator files (`processor/build_flow_fields.py`, `processor/build_terrain_cost.py`, `processor/extract_obstructions.py`, `processor/terrain_artifact.py`, `processor/render_qa.py`, and related tests are modified; `processor/package_runtime.py` and several test files are untracked — all intentional).
- Do not implement 8-bit/binary heightmap delivery before baseline/regeneration evidence exists.
- Do not claim the `<100 MB` / `200 MB` target is met until the actual selected distribution metric is measured.
- Do not bulk-read `processed_maps/`; do not modify `raw_map_data/`; `the_falklands` stays excluded.
- `andromeda` is BLOCKED (missing raw archives + gamelayers). Record it; never silently omit it from completion claims.

## Handoff Lifecycle

- **Lifecycle status:** OPEN
- **Assigned task IDs:** 4.1, 4.2, 4.3, 4.4, 5.1, 5.2, 5.3, 5.4
- **Recovery note:** Precursor session ended on an OpenAI API rejection with no work in flight. Last verified action: `artifact_check=PASS` on `research-regeneration-readiness-001.md`. Next action on resume: pre-work acknowledgement, then Phase 4.1 per-map regeneration using the explicit 84-map list.
