# Proposal

## Why

As a PR:BF2 player, I want to speak a grid, check it and apply it without typing. A focused, offline Windows proof of concept (PoC) can test whether this is useful for international players speaking English, without treating a valid-looking transcript as proof that the game grid is correct.

## What Changes

- Make the first experiment a full, opt-in Windows desktop PoC for fictional PR:BF2 target-grid entry, not a recognizer benchmark alone. With the app focused, hold push-to-talk to capture one English grid and release to see a final, editable preview; only explicit confirmation applies it. Keep existing typing and keypad entry available even if voice is disabled or unavailable.
- Normalize spoken letters or NATO words, rows (including 10–13), keypad digits, and optional sub-keypad digits deterministically into one complete grid. Reuse canonical grid validation; a bare `B3` is incomplete. Do not present ambiguous, incomplete, unrelated, or multiple grids as ready to apply. A syntactically valid but wrong grid can still pass validation, so neither partial nor final recognition output may alter the target. Revalidate edited previews at confirmation, and discard cancelled or stale results and previews when the map or target context changes, including target-slot reuse.
- Use local **sherpa-onnx 2.0.4** with the [English streaming Zipformer June 26, 2023 export](https://huggingface.co/csukuangfj/sherpa-onnx-streaming-zipformer-en-2023-06-26/tree/main) for the first integration trial. The chunk-16/left-128 variant uses an INT8 encoder and joiner, float decoder, tokens and `bpe.model`; its listed files total 70.27 MiB before runtime. Verify the matching `bpe.vocab` if testing hotword bias. The first choice reflects model file footprint, not proven accuracy or latency. Defer native Moonshine Streaming Medium (256.83 MiB for the evaluated model files before runtime) as a possible comparison, not a second integration or shipping commitment. Neither figure measures RAM, compressed download size, or speed.
- Keep microphone capture explicit and inference local. Exclude always-listening mode, background/global hotkeys, cloud fallback, multilingual recognition, mobile and web voice support, and dual-engine shipping. This change currently authorizes proposal paperwork only: no source changes, provisioning, or benchmarks.

## Capabilities

### New Capabilities

- `voice-grid-entry`: Opt-in spoken entry of one PR:BF2 target grid with focused capture, editable preview, explicit confirmation, and manual fallback. Planned requirements and scenarios: [spec](specs/voice-grid-entry/spec.md).

### Modified Capabilities

## Impact

- **Application:** The future PoC affects Windows desktop microphone capture, target-grid UI and target application. Reuse the existing grid parser and target application path rather than simulating keystrokes or relying on field blur. No changes to grid semantics, external APIs, or non-Windows behavior are proposed.
- **Dependencies and packaging:** The [design](design.md) covers the local runtime, microphone lifecycle, cancellation and stale-context handling, native dependencies, and Windows portable packaging. Verify the exact model revision and licenses, runtime compatibility, and clean-host offline behavior before any distribution claim. The PoC assumes offline operation after manual provisioning.
- **Evidence and follow-up:** The [research record](research.md) preserves upstream sources, alternatives, export details, and evidence gaps. The [tasks](tasks.md) cover the full interaction and future checks: held-out English speakers across accents, pauses and clipped endings, game audio, silence and unrelated speech, cancellation, manual edits, and stale targets. Measure exact grids, valid-but-wrong grids, false accepts and rejects, release-to-preview latency (including p95), cold start, memory, package footprint, and game frame times. If the comparator is warranted, use identical consented recordings and shared parsing, with bias off and on per engine. Reference hardware, speaker coverage and acceptance thresholds are not yet set; no local accuracy, latency or packaging results are claimed.
