## Context

The browser webapp and Android package consume the same generated asset set through `www/`. The existing map processor stores 16-bit JSON heightmaps, PNG minimaps, PNG contour layers, and per-map metadata. The requested reduction is lossy, but all 85 maps must remain available and calculation data must remain compatible with browser-side elevation sampling.

This paperwork records the previously agreed direction; it does not authorize implementation or generated-map replacement. The existing size-reduction plan is the source of the detailed processing and validation intent.

## Goals / Non-Goals

**Goals:**

- Measure the baseline and candidate shared payload using the same file set for browser and Android.
- Reduce visual assets aggressively first and use the approved 2x2-to-1 heightmap direction only with measured accuracy checks.
- Preserve 85-map coverage, 16-bit height values, map boundaries, existing filenames, offline operation, and runtime calculation formulas.
- Require a staged output, explicit coverage/metadata checks, representative firing comparisons, and a rollback path before replacement.

**Non-Goals:**

- Do not remove maps, redesign the UI, replace Leaflet, change ballistics constants or formulas, or create separate platform payloads.
- Do not edit `www/` as a source of truth, commit or push generated data, or run implementation tests during this paperwork phase.
- Do not claim the size or accuracy target is met before implementation measurements exist.

## Decisions

- **Use the generated shared payload as the measurement boundary.** The baseline and candidate reports cover the files copied into `www/`; processed-map totals and APK size are additional breakdowns. This directly measures the same source set used by both platforms.
- **Keep existing runtime filenames and formats.** Optimized visual layers remain `minimap.png` and `contourmap.png`; heightmaps remain compact JSON with gzip packaging. This avoids runtime URL and Android path changes.
- **Use boundary-preserving 2x2-to-1 heightmap reduction.** Interior output samples use the rounded mean of each source 2x2 group, while the final row and column copy the source boundary. Output remains `uint16` with the existing 0-65535 range.
- **Benchmark visual candidates before selecting settings.** Candidate dimensions and PNG detail/palette settings must be measured rather than assumed. A candidate that cannot preserve runtime display behavior is rejected.
- **Gate replacement on evidence.** Staging output is compared against an independently preserved baseline for map coverage, metadata, payload size, and representative elevation/firing deltas. Failure stops replacement and records the measured difference.
- **Report both threshold outcomes.** Strictly below 25% is the primary target; exactly 25% is a separately identified fallback. Above 25%, lost coverage, invalid metadata, or unacceptable measured accuracy is not silently accepted.

## Risks / Trade-offs

- **[Risk] Reduced heightmap sampling changes firing solutions.** -> Compare original and optimized data on Korengal, Vadso, Burning Sands, and `test_bootcamp` when present; stop if the existing accuracy ceiling is exceeded.
- **[Risk] Visual reduction makes terrain or contours unusable.** -> Benchmark deterministic candidates, retain PNG filenames, and verify browser layer toggles before replacement.
- **[Risk] A partial or inconsistent map regeneration breaks selection.** -> Require exact 85-map and referenced-asset coverage checks in a separate staging tree.
- **[Risk] Android packaging differs from browser payload.** -> Use the existing `build-android.bat` shared-source path and report APK size separately when its toolchain is available.
- **[Risk] The target cannot be reached without an unapproved trade-off.** -> Record `PARTIAL/ESCALATE` with measurements rather than removing maps or widening accuracy limits.

Known paperwork limitations: size and accuracy are untested, the Android toolchain has not been assessed in this phase, and the user stopped further review. The exact visual encoding settings remain an implementation-time benchmark decision within these constraints.