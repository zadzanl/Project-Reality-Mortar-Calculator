//! Parity test harness against all 27 cases in `docs/golden_tests.json`.
//!
//! Uses `legacy_grid` strictly for the legacy coordinate/pipeline fixtures while
//! validating that `pr-core`'s default live Y-flipped `Heightmap::elevation_at`
//! matches live `calculator/static/js/heightmap.js` and logs exact comparison
//! against `legacyNoFlipReference` (the unflipped legacy JS test suite bug).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use pr_core::grid::legacy_grid;
use pr_core::{
    parse_grid_ref, solve_firing_solution, ArcMode, Heightmap, SolutionError, SolutionWarning,
    SolveOptions, Vec3, WeaponProfile, WeaponsConfig, PROJECT_GRAVITY,
};
use serde::Deserialize;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

#[derive(Deserialize)]
struct GoldenFile {
    generated_from: GeneratedFrom,
    ballistics_tests: Vec<BallisticsCase>,
    coordinate_tests: Vec<CoordinateCase>,
    map_pipeline_tests: Vec<MapPipelineCase>,
}

#[derive(Deserialize)]
struct GeneratedFrom {
    tolerances: Tolerances,
}

#[derive(Deserialize)]
struct Tolerances {
    distance_m: f64,
    azimuth_deg: f64,
    height_delta_m: f64,
    elevation_rad: f64,
    elevation_mils: f64,
    elevation_deg: f64,
    time_of_flight_s: f64,
}

#[derive(Deserialize)]
struct Point3 {
    x: f64,
    y: f64,
    z: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExpectedSolution {
    distance: f64,
    azimuth: f64,
    height_delta: f64,
    elevation_radians: Option<f64>,
    elevation_mils: Option<f64>,
    elevation_degrees: Option<f64>,
    time_of_flight: Option<f64>,
    valid: bool,
    status: String,
}

#[derive(Deserialize)]
struct BallisticsCase {
    id: String,
    mortar: Point3,
    target: Point3,
    expected: ExpectedSolution,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CoordinateCase {
    id: String,
    grid_ref: String,
    map_size: f64,
    expected: ExpectedCoord,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExpectedCoord {
    parsed: ParsedGrid,
    grid_scale: f64,
    xy: Point2,
    reverse_xy_to_grid: serde_json::Value,
}

#[derive(Deserialize)]
struct ParsedGrid {
    column: String,
    row: u8,
    keypad: u8,
}

#[derive(Deserialize)]
struct Point2 {
    x: f64,
    y: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MapPipelineCase {
    id: String,
    map_name: String,
    mortar_ref: String,
    target_ref: String,
    map_metadata: MapMetaFixture,
    resolved_positions: ResolvedPositions,
    legacy_no_flip_reference: LegacyNoFlipRef,
    expected: ExpectedSolution,
}

#[derive(Deserialize)]
struct MapMetaFixture {
    map_size: f64,
    height_scale: f64,
    grid_scale: f64,
    heightmap_resolution: usize,
}

#[derive(Deserialize)]
struct ResolvedPositions {
    mortar: Point3,
    target: Point3,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyNoFlipRef {
    mortar_z: f64,
    target_z: f64,
}

#[derive(Deserialize)]
struct HeightmapFixture {
    map_name: String,
    resolution: usize,
    samples: Vec<[usize; 2]>,
}

/// The original web calculator's mortar: 148.64 m/s, gravity 14.86, 89 degree stop.
fn legacy_mortar() -> WeaponProfile {
    let armory = WeaponsConfig::load_default().expect("load default weapons.toml");
    let mut mortar = armory.by_id("mortar_m252").expect("mortar_m252").clone();
    mortar.velocity = 148.64;
    mortar.gravity_modifier = 1.0;
    mortar.min_elev_deg = -90.0;
    mortar.max_elev_deg = 89.0;
    mortar.ttl_s = 0.0;
    mortar
}

fn legacy_options() -> SolveOptions {
    SolveOptions {
        arc: ArcMode::High,
        base_gravity: PROJECT_GRAVITY,
        ..Default::default()
    }
}

fn load_golden() -> GoldenFile {
    let path = repo_root().join("docs").join("golden_tests.json");
    let raw = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
    serde_json::from_str(&raw).expect("valid golden_tests.json")
}

fn assert_approx(label: &str, actual: f64, expected: f64, tol: f64) {
    let diff = (actual - expected).abs();
    assert!(
        diff <= tol,
        "{label}: actual={actual} expected={expected} diff={diff} > tol={tol}"
    );
}

#[test]
fn golden_ballistics_16_cases_match_legacy_parity() {
    let golden = load_golden();
    let tol = &golden.generated_from.tolerances;
    let mortar_legacy = &legacy_mortar();

    assert_eq!(golden.ballistics_tests.len(), 16);

    for tc in &golden.ballistics_tests {
        let launcher = Vec3::new(tc.mortar.x, tc.mortar.y, tc.mortar.z);
        let target = Vec3::new(tc.target.x, tc.target.y, tc.target.z);
        let res = solve_firing_solution(mortar_legacy, launcher, target, legacy_options());

        if tc.expected.valid {
            let sol = res.unwrap_or_else(|e| panic!("{}: expected valid, got {e}", tc.id));
            assert_approx(&format!("{}.distance", tc.id), sol.distance, tc.expected.distance, tol.distance_m);
            assert_approx(&format!("{}.azimuth", tc.id), sol.azimuth_deg, tc.expected.azimuth, tol.azimuth_deg);
            assert_approx(&format!("{}.heightDelta", tc.id), sol.height_delta, tc.expected.height_delta, tol.height_delta_m);
            assert_approx(&format!("{}.elevationRadians", tc.id), sol.elevation_radians, tc.expected.elevation_radians.unwrap(), tol.elevation_rad);
            assert_approx(&format!("{}.elevationMils", tc.id), sol.elevation_mils, tc.expected.elevation_mils.unwrap(), tol.elevation_mils);
            assert_approx(&format!("{}.elevationDegrees", tc.id), sol.elevation_degrees, tc.expected.elevation_degrees.unwrap(), tol.elevation_deg);
            assert_approx(&format!("{}.timeOfFlight", tc.id), sol.time_of_flight, tc.expected.time_of_flight.unwrap(), tol.time_of_flight_s);

            if tc.expected.status == "EXTREME_ELEVATION" {
                assert!(
                    sol.warnings.iter().any(|w| matches!(w, SolutionWarning::ExtremeElevation { .. })),
                    "{}: expected ExtremeElevation warning",
                    tc.id
                );
            }
        } else {
            let err = res.expect_err(&format!("{}: expected error status {}", tc.id, tc.expected.status));
            match tc.id.as_str() {
                "ballistics_13_too_close_half_meter" => {
                    assert!(matches!(err, SolutionError::OutOfRangeMin { .. }), "{}: got {err:?}", tc.id);
                }
                "ballistics_14_too_steep_30m_exceeds_89deg" => {
                    // Legacy JS had dead code for ANGLE_TOO_HIGH and returned UNREACHABLE.
                    // pr-core explicitly fixes this and surfaces AngleTooHigh.
                    assert!(matches!(err, SolutionError::AngleTooHigh { .. }), "{}: expected AngleTooHigh, got {err:?}", tc.id);
                }
                _ => {
                    assert!(matches!(err, SolutionError::OutOfRangeMax { .. }), "{}: expected OutOfRangeMax, got {err:?}", tc.id);
                }
            }
        }
    }
}

#[test]
fn golden_legacy_coordinates_4_cases_match_compat_adapter() {
    let golden = load_golden();
    assert_eq!(golden.coordinate_tests.len(), 4);

    for tc in &golden.coordinate_tests {
        let parsed = parse_grid_ref(&tc.grid_ref)
            .unwrap_or_else(|e| panic!("{}: parse_grid_ref failed: {e}", tc.id));
        assert_eq!(parsed.column.to_string(), tc.expected.parsed.column, "{}", tc.id);
        assert_eq!(parsed.row, tc.expected.parsed.row, "{}", tc.id);
        assert_eq!(parsed.keypad, tc.expected.parsed.keypad, "{}", tc.id);

        let scale = legacy_grid::calculate_grid_scale(tc.map_size);
        assert_approx(&format!("{}.gridScale", tc.id), scale, tc.expected.grid_scale, 1e-9);

        let xy = legacy_grid::grid_to_xy(parsed, scale).expect("legacy grid_to_xy");
        assert_approx(&format!("{}.xy.x", tc.id), xy.x, tc.expected.xy.x, 1e-6);
        assert_approx(&format!("{}.xy.y", tc.id), xy.y, tc.expected.xy.y, 1e-6);

        let rev = legacy_grid::xy_to_grid(xy.x, xy.y, scale);
        if tc.expected.reverse_xy_to_grid.get("error").is_some() {
            assert!(rev.is_err(), "{}: legacy M13-3 reverse must error", tc.id);
        } else {
            let r = rev.expect("legacy reverse");
            assert_eq!(
                r.to_string(),
                tc.expected.reverse_xy_to_grid["gridRef"].as_str().unwrap(),
                "{}",
                tc.id
            );
        }
    }
}

#[test]
fn golden_map_pipeline_7_cases_match_live_y_flip_and_report_unflipped_divergence() {
    let golden = load_golden();
    let tol = &golden.generated_from.tolerances;
    let mortar_legacy = &legacy_mortar();

    assert_eq!(golden.map_pipeline_tests.len(), 7);

    let fixture_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("map_pipeline_samples.json");
    let fixture_raw = fs::read_to_string(&fixture_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", fixture_path.display()));
    let fixtures: BTreeMap<String, HeightmapFixture> =
        serde_json::from_str(&fixture_raw).expect("parse map_pipeline_samples.json");

    let mut y_flip_divergent_maps = Vec::new();

    for tc in &golden.map_pipeline_tests {
        let fx = fixtures
            .get(&tc.id)
            .unwrap_or_else(|| panic!("missing fixture for {}", tc.id));
        assert_eq!(fx.map_name, tc.map_name, "{}", tc.id);
        let mut data = vec![0u16; fx.resolution * fx.resolution];
        for &[idx, value] in &fx.samples {
            data[idx] = value as u16;
        }

        let hm = Heightmap::new(
            fx.resolution,
            tc.map_metadata.map_size,
            tc.map_metadata.height_scale,
            data,
        )
        .expect("construct heightmap");
        assert_eq!(hm.resolution, tc.map_metadata.heightmap_resolution);

        let m_grid = parse_grid_ref(&tc.mortar_ref).expect("parse mortar ref");
        let t_grid = parse_grid_ref(&tc.target_ref).expect("parse target ref");
        let m_xy = legacy_grid::grid_to_xy(m_grid, tc.map_metadata.grid_scale).unwrap();
        let t_xy = legacy_grid::grid_to_xy(t_grid, tc.map_metadata.grid_scale).unwrap();

        // Live heightmap.js Y-flipped elevation (pr-core default)
        let m_z = hm.elevation_at(m_xy.x, m_xy.y);
        let t_z = hm.elevation_at(t_xy.x, t_xy.y);
        assert_approx(&format!("{}.mortar.z", tc.id), m_z, tc.resolved_positions.mortar.z, 1e-6);
        assert_approx(&format!("{}.target.z", tc.id), t_z, tc.resolved_positions.target.z, 1e-6);

        // Also cross-check explicit unflipped test-only method against legacyNoFlipReference
        let m_z_nf = hm.elevation_at_unflipped(m_xy.x, m_xy.y);
        let t_z_nf = hm.elevation_at_unflipped(t_xy.x, t_xy.y);
        assert_approx(&format!("{}.noflip.mortarZ", tc.id), m_z_nf, tc.legacy_no_flip_reference.mortar_z, 1e-6);
        assert_approx(&format!("{}.noflip.targetZ", tc.id), t_z_nf, tc.legacy_no_flip_reference.target_z, 1e-6);

        if (m_z - m_z_nf).abs() > 1e-3 || (t_z - t_z_nf).abs() > 1e-3 {
            y_flip_divergent_maps.push(format!(
                "{} ({}): flipped=({:.2}m, {:.2}m) vs unflipped=({:.2}m, {:.2}m)",
                tc.id, tc.map_name, m_z, t_z, m_z_nf, t_z_nf
            ));
        }

        let res = solve_firing_solution(
            mortar_legacy,
            Vec3::new(m_xy.x, m_xy.y, m_z),
            Vec3::new(t_xy.x, t_xy.y, t_z),
            legacy_options(),
        );

        if tc.expected.valid {
            let sol = res.unwrap_or_else(|e| panic!("{}: expected valid, got {e}", tc.id));
            assert_approx(&format!("{}.distance", tc.id), sol.distance, tc.expected.distance, tol.distance_m);
            assert_approx(&format!("{}.azimuth", tc.id), sol.azimuth_deg, tc.expected.azimuth, tol.azimuth_deg);
            assert_approx(&format!("{}.heightDelta", tc.id), sol.height_delta, tc.expected.height_delta, tol.height_delta_m);
            assert_approx(&format!("{}.elevationMils", tc.id), sol.elevation_mils, tc.expected.elevation_mils.unwrap(), tol.elevation_mils);
            assert_approx(&format!("{}.elevationDeg", tc.id), sol.elevation_degrees, tc.expected.elevation_degrees.unwrap(), tol.elevation_deg);
            assert_approx(&format!("{}.tof", tc.id), sol.time_of_flight, tc.expected.time_of_flight.unwrap(), tol.time_of_flight_s);
        } else {
            assert!(res.is_err(), "{}: expected unreachable error", tc.id);
        }
    }

    // All 7 real-map cases diverge between live heightmap.js (flipped) and legacy JS tests (unflipped).
    assert_eq!(y_flip_divergent_maps.len(), 7);
    eprintln!("Y-flip divergence report across 7 real-map golden cases:");
    for line in &y_flip_divergent_maps {
        eprintln!("  - {line}");
    }
}
