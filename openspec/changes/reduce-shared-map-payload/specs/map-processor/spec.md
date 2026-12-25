## MODIFIED Requirements

### Requirement: JSON Heightmap Conversion

The system SHALL convert an optimized NumPy `uint16` heightmap to a compact, web-compatible JSON structure that preserves the full 0-65535 value range and reports the reduced dimensions. The approved reduction SHALL preserve the map boundary and use a deterministic 2x2-to-1 output rule before serialization.

#### Scenario: Successful optimized conversion
- **WHEN** a valid square odd-resolution `uint16` heightmap is reduced with factor 2
- **THEN** each interior output sample is the rounded mean of its source 2x2 group
- **AND** the final output row and column copy the corresponding source boundary samples
- **AND** the JSON contains `resolution`, `width`, `height`, `format: "uint16"`, a flat integer `data` array, and gzip-compatible compact encoding metadata
- **AND** all output values remain integers in the inclusive range 0 through 65535

#### Scenario: Invalid optimized conversion input
- **WHEN** the reducer receives a non-square, non-`uint16`, even-resolution, too-small, unsupported-factor, or out-of-range input
- **THEN** processing fails with an explicit validation error
- **AND** the source map is not silently replaced by a guessed or partial heightmap

### Requirement: Metadata JSON Generation

The system SHALL generate metadata for each optimized map while preserving `map_name`, `map_size`, `height_scale`, `grid_scale`, and the optimized `heightmap_resolution`. Metadata SHALL also identify the optimization/format version and actual output dimensions and file sizes for heightmap, minimap, and contour assets when present.

#### Scenario: Optimized metadata is generated
- **WHEN** an optimized map is staged successfully
- **THEN** `metadata.json` remains valid and retains the existing required map and elevation fields
- **AND** `heightmap_resolution` and visual dimensions match the generated files
- **AND** the metadata records the optimization/format version and actual output file sizes
- **AND** existing minimap and contour filename fields remain compatible with runtime loading

#### Scenario: Metadata generation follows a failed map operation
- **WHEN** a required heightmap or metadata operation fails
- **THEN** the map is reported as failed
- **AND** no metadata claims that an ungenerated optimized asset exists

### Requirement: Resolution Matching via Interpolation

The system SHALL continue to use bilinear interpolation over the declared optimized heightmap resolution when runtime elevation is sampled. Processing MAY reduce heightmap resolution, but it SHALL preserve the map boundary and SHALL not change the existing elevation normalization formula.

#### Scenario: Runtime samples an optimized heightmap
- **WHEN** a browser loads a valid optimized heightmap and samples an in-between coordinate
- **THEN** bilinear interpolation uses the four surrounding optimized samples
- **AND** the sample coordinates are interpreted using the declared optimized resolution
- **AND** elevation is calculated as `(pixel_value / 65535.0) * height_scale`

#### Scenario: Optimized boundary is sampled
- **WHEN** a browser samples a coordinate on an optimized heightmap edge or corner
- **THEN** the preserved boundary sample is used without reading outside the heightmap

## ADDED Requirements

### Requirement: Shared Optimized Map Coverage

The system SHALL retain exactly the existing set of 85 selectable maps and SHALL produce a valid optimized directory and referenced assets for every retained map before replacement is allowed.

#### Scenario: Complete optimized coverage
- **WHEN** staged output validation runs against the baseline map inventory
- **THEN** map names, map paths, metadata names, and referenced heightmap, minimap, and contour assets are compared
- **AND** validation succeeds only when no map is missing, duplicated, or unexpectedly added

#### Scenario: Incomplete optimized coverage
- **WHEN** any baseline map or required referenced asset is missing or duplicated in staged output
- **THEN** validation fails with the missing or unexpected records
- **AND** the live processed-map tree is not replaced

### Requirement: Shared Payload Size Threshold Reporting

The system SHALL report the complete shared payload size and map-only payload size against an authoritative baseline generated from the same source boundary. The primary target SHALL be strictly below 25% of baseline, with exactly 25% reported as a distinct fallback outcome rather than silently treated as below target.

#### Scenario: Candidate is below the strict threshold
- **WHEN** the complete candidate shared payload is less than 25% of the baseline
- **THEN** the size validation reports success with absolute bytes and percentage

#### Scenario: Candidate is exactly at the fallback threshold
- **WHEN** the complete candidate shared payload is exactly 25% of the baseline
- **THEN** validation reports the distinct exact-threshold fallback status
- **AND** it does not claim strict below-25% success

#### Scenario: Candidate exceeds the threshold
- **WHEN** the complete candidate shared payload is greater than 25% of the baseline
- **THEN** size validation fails
- **AND** map replacement is not authorized by this change

### Requirement: Optimized Map Accuracy Gate

The system SHALL compare representative original and optimized elevation and firing-solution results before replacing generated maps. The comparison SHALL use the existing project accuracy ceiling and SHALL stop on a measured violation rather than widening the limit.

#### Scenario: Representative accuracy remains within the ceiling
- **WHEN** original and optimized data are compared at shared coordinates on the required representative maps
- **THEN** the report records elevation and firing-solution deltas
- **AND** staging may proceed only when the established accuracy limits are not exceeded

#### Scenario: Representative accuracy exceeds the ceiling
- **WHEN** any required comparison exceeds the established accuracy limit
- **THEN** validation fails with the measured map, coordinate, and delta
- **AND** the optimized output is not promoted

### Requirement: Staged Replacement and Rollback

The system SHALL generate optimized assets in a distinct staging tree and SHALL preserve an independently measurable baseline until coverage, metadata, size, and accuracy checks complete successfully.

#### Scenario: All promotion gates pass
- **WHEN** staged output passes all required validation gates
- **THEN** the implementation may replace the live generated-map tree atomically or through the documented replacement procedure
- **AND** the baseline report remains available for comparison and rollback

#### Scenario: A promotion gate fails
- **WHEN** any required validation gate fails or required tooling is unavailable
- **THEN** the live generated-map tree remains unchanged
- **AND** the result is recorded as failed or `PARTIAL/ESCALATE` with the exact unverified condition