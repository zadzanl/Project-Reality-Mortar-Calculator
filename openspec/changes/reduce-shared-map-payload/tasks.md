## 1. Baseline and Processing Design

- [x] 1.1 Preserve an independently copied baseline of the shared map payload and generate its manifest before any candidate output is staged.
- [x] 1.2 Add deterministic 2x2-to-1 heightmap reduction with boundary preservation, `uint16` validation, compact JSON, gzip output, and updated dimensions.
- [ ] 1.3 Add deterministic visual candidate generation for minimap and contour PNGs, including dimensions, quality/detail settings, and per-map failure reporting.

## 2. Metadata and Coverage

- [ ] 2.1 Update optimized metadata with format/optimization version, actual dimensions, file sizes, and preserved runtime filenames.
- [ ] 2.2 Validate exact 85-map coverage, map identity, required referenced assets, heightmap schemas, and metadata consistency in a staging tree.
- [ ] 2.3 Keep `www/` generated from the shared source path and verify browser and Android resolve the same optimized filenames.

## 3. Accuracy and Size Validation

- [ ] 3.1 Add reducer, boundary, precision, image, metadata, and failure-isolation tests in the existing processor test locations.
- [ ] 3.2 Compare original and optimized elevations and firing solutions on Korengal, Vadso, Burning Sands, and `test_bootcamp` when present, using the existing accuracy ceiling.
- [ ] 3.3 Generate baseline and candidate payload manifests and report complete shared, map-only, and optional APK sizes with strict-below and exact-threshold outcomes.
- [ ] 3.4 Stop promotion and record measured evidence if accuracy, coverage, metadata, runtime compatibility, or threshold validation fails.

## 4. Promotion and Documentation

- [ ] 4.1 Run the existing browser behavior checks for map selection, terrain display, contour toggling, and firing calculation against staged output.
- [ ] 4.2 Run the existing Android packaging path when the required toolchain is available and report the resulting APK size separately.
- [ ] 4.3 Replace generated assets only after every required gate passes; retain the baseline and document rollback and regeneration commands.
- [ ] 4.4 Update map-processing documentation with the selected measured settings, format version, validation evidence, and any `PARTIAL/ESCALATE` limitation.