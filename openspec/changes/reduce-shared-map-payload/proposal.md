## Why

The offline browser and Android distributions currently carry the same large processed-map payload. The change reduces that shared payload to below 25% of its measured baseline where practical, while preserving all 85 selectable maps and keeping firing-solution accuracy within the existing project validation ceiling.

## What Changes

- Establish an authoritative baseline and candidate size report for the shared `www/` payload, with repository map-payload and final APK sizes reported separately when the Android toolchain is available.
- Preserve all 85 map directories, map names, metadata records, browser behavior, and Android/browser shared asset paths.
- Reduce heightmap sample count using the approved 2x2-to-1 direction, retaining 16-bit values, map boundaries, the existing elevation formula, and bilinear runtime sampling.
- Reduce minimap and contour visual payloads through deterministic dimensions and lossy PNG processing while retaining the existing filenames and Leaflet behavior.
- Regenerate metadata to describe optimized dimensions, format version, and output sizes.
- Validate payload size, map coverage, metadata, runtime compatibility, and representative firing-solution deltas before any live generated-map replacement.

## Capabilities

### New Capabilities

- None.

### Modified Capabilities

- `map-processor`: Change processed heightmap, visual-layer, metadata, coverage, and validation behavior for the optimized shared-map payload.

## Impact

- Processing notebooks and their tests will gain deterministic optimization and validation behavior.
- Generated `processed_maps/` output and the generated `www/` payload will change only after implementation approval and successful validation.
- Browser and Android runtime paths remain unchanged because the existing filenames and shared-source build flow are preserved.
- No new runtime dependency, server behavior, CDN, database, or separate platform asset set is introduced.