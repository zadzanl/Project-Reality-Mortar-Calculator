//! Integration test suite (A7) for Opening Flow Phase A routing, clearance,
//! string-pulling, resumability, reverse search, and flow likelihood.

use std::collections::BTreeMap;
use std::f64::consts::SQRT_2;
use std::sync::Arc;

use pr_core::routing::edt_05m_window;
use pr_core::{
    air_flight_time_s, extract_shoreline_dismount_sources, flight_time_1d, flow_likelihood,
    route_boat_to_land, solve_air_field, solve_air_field_per_source, AirFlightProfile, AirSource,
    CostField, DomainMode, DsmGrid, DsmTile, FieldSearch, Heightmap, LikelihoodField, MergedField,
    MoverKind, MoverProfile, MoversConfig, NavGrid, RoadClass, RoadGrid, RoadTile, Route,
    RouteFailure, RouteLegKind, RoutingError, SearchStatus, ShorelineSeeds, Source, Vec2,
    WinnerSlot, AIR_SEA_OOB_HALF_MAP_MULT, DSM_TILE_CELLS, DSM_TILE_DIM, ROAD_TILE_CELLS,
    ROAD_TILE_DIM,
};

fn mover(kind: MoverKind) -> MoverProfile {
    MoversConfig::load_default()
        .expect("default movers.toml must load")
        .by_kind(kind)
        .expect("mover kind must exist")
        .clone()
}

fn flat_heightmap(res: usize, map_size: f64, water_level: Option<f64>) -> Heightmap {
    Heightmap::new(res, map_size, 100.0, vec![0u16; res * res])
        .expect("valid flat heightmap")
        .with_water_level(water_level)
}

fn ramp_heightmap(res: usize, map_size: f64, height_scale: f64, slope_x: f64) -> Heightmap {
    let mut data = vec![0u16; res * res];
    for iy in 0..res {
        // Heightmap row 0 is South; elevation depends only on X here.
        for ix in 0..res {
            let x = (ix as f64 / (res - 1) as f64) * map_size;
            let h = (x * slope_x).clamp(0.0, height_scale);
            data[iy * res + ix] = ((h / height_scale) * 65535.0).round() as u16;
        }
    }
    Heightmap::new(res, map_size, height_scale, data).expect("valid ramp heightmap")
}

/// Mirror of `physics_tests.rs::dsm_from_cells` for 1 m DSM grids.
fn dsm_from_cells(grid_size: u16, cells: &[(usize, usize, f64)]) -> DsmGrid {
    let mut by_tile: BTreeMap<(u16, u16), Box<[u8; DSM_TILE_CELLS]>> = BTreeMap::new();
    for &(ix, iy, agl_m) in cells {
        let tx = (ix / DSM_TILE_DIM) as u16;
        let ty = (iy / DSM_TILE_DIM) as u16;
        let lx = ix % DSM_TILE_DIM;
        let ly = iy % DSM_TILE_DIM;
        let raw = (agl_m / 0.5).round().clamp(0.0, 255.0) as u8;
        let tile = by_tile
            .entry((ty, tx))
            .or_insert_with(|| Box::new([0u8; DSM_TILE_CELLS]));
        tile[ly * DSM_TILE_DIM + lx] = tile[ly * DSM_TILE_DIM + lx].max(raw);
    }
    let tiles = by_tile
        .into_iter()
        .map(|((ty, tx), heights)| DsmTile { tx, ty, heights })
        .collect();
    DsmGrid::new(grid_size, 1.0, 0.5, tiles).expect("valid test DSM")
}

fn roads_from_cells(
    grid_size: u16,
    cell_size_m: f64,
    cells: &[(usize, usize, RoadClass)],
) -> RoadGrid {
    let mut by_tile: BTreeMap<(u16, u16), Box<[u8; ROAD_TILE_CELLS]>> = BTreeMap::new();
    for &(ix, iy, class) in cells {
        let tx = (ix / ROAD_TILE_DIM) as u16;
        let ty = (iy / ROAD_TILE_DIM) as u16;
        let lx = ix % ROAD_TILE_DIM;
        let ly = iy % ROAD_TILE_DIM;
        let tile = by_tile
            .entry((ty, tx))
            .or_insert_with(|| Box::new([0u8; ROAD_TILE_CELLS]));
        tile[ly * ROAD_TILE_DIM + lx] = tile[ly * ROAD_TILE_DIM + lx].max(class as u8);
    }
    let tiles = by_tile
        .into_iter()
        .map(|((ty, tx), classes)| RoadTile { tx, ty, classes })
        .collect();
    RoadGrid::new(grid_size, cell_size_m, tiles).expect("valid test RoadGrid")
}

fn run_search(
    grid: &Arc<NavGrid>,
    profile: &MoverProfile,
    forbidden: &Arc<Vec<bool>>,
    sources: &[Source],
    horizon_s: f64,
    reverse: bool,
) -> CostField {
    let mut search = FieldSearch::new(
        Arc::clone(grid),
        profile.clone(),
        Arc::clone(forbidden),
        sources,
        horizon_s,
        reverse,
    )
    .expect("valid FieldSearch");
    assert_eq!(search.step(usize::MAX), SearchStatus::Done);
    search.finish()
}

fn src(x: f64, y: f64) -> Source {
    Source {
        at: Vec2::new(x, y),
        radius_m: 0.0,
        start_s: 0.0,
        weight: 1.0,
    }
}

fn empty_forbidden(grid: &NavGrid) -> Arc<Vec<bool>> {
    Arc::new(vec![false; grid.dim() * grid.dim()])
}

fn route_between(
    ground: &Heightmap,
    dsm: Option<&DsmGrid>,
    roads: Option<&RoadGrid>,
    cell_m: f64,
    profile: &MoverProfile,
    start: Vec2,
    goal: Vec2,
) -> Result<Route, RouteFailure> {
    let grid = Arc::new(NavGrid::build(ground, dsm, roads, cell_m).expect("valid NavGrid"));
    let forb = empty_forbidden(&grid);
    let field = run_search(&grid, profile, &forb, &[src(start.x, start.y)], 900.0, false);
    field.route_to(goal, &grid, profile, &forb, dsm)
}

fn brute_dist_to_squares(px: f64, py: f64, blocked: &[bool], w: usize, h: usize) -> f64 {
    let mut best_d2 = f64::INFINITY;
    for oy in 0..h {
        for ox in 0..w {
            if !blocked[oy * w + ox] {
                continue;
            }
            let cx = px.clamp(ox as f64, (ox + 1) as f64);
            let cy = py.clamp(oy as f64, (oy + 1) as f64);
            let dx = px - cx;
            let dy = py - cy;
            best_d2 = best_d2.min(dx * dx + dy * dy);
        }
    }
    best_d2.sqrt().min(4.0)
}

/// Deterministic xorshift64 PRNG so tests never depend on external crates.
struct XorShift64(u64);

impl XorShift64 {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

fn assert_polyline_max_grade(route: &Route, ground: &Heightmap, max_grade_deg: f64) {
    let max_slope = max_grade_deg.to_radians().tan();
    for seg in route.polyline.windows(2) {
        let a = seg[0];
        let b = seg[1];
        let len = (b.x - a.x).hypot(b.y - a.y);
        let steps = (len / 2.0).ceil().max(1.0) as usize;
        let ds = len / steps as f64;
        let mut prev_z = ground.elevation_at(a.x, a.y);
        for i in 1..=steps {
            let t = i as f64 / steps as f64;
            let p = Vec2::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
            let z = ground.elevation_at(p.x, p.y);
            let slope = ((z - prev_z) / ds).abs();
            assert!(
                slope <= max_slope + 0.05,
                "segment ({:.1},{:.1})->({:.1},{:.1}) exceeded max grade at t={t:.2}: slope={slope:.3} > {max_slope:.3}",
                a.x, a.y, b.x, b.y
            );
            prev_z = z;
        }
    }
}

// ---------------------------------------------------------------------------
// 1. Flat plane (axis-aligned)
// ---------------------------------------------------------------------------

#[test]
fn flat_plane_axis_aligned_1000m_at_10mps() {
    let ground = flat_heightmap(2, 1024.0, None);
    let truck = mover(MoverKind::Truck); // 10.0 m/s offroad
    // Cell centers on 4 m grid: ix=2 -> 10.0, ix=252 -> 1010.0 (exact 1000.0 m).
    let route = route_between(
        &ground,
        None,
        None,
        4.0,
        &truck,
        Vec2::new(10.0, 510.0),
        Vec2::new(1010.0, 510.0),
    )
    .expect("axis-aligned route");
    assert!(
        (route.eta_s - 100.0).abs() <= 0.5,
        "expected eta 100.0 ± 0.5, got {}",
        route.eta_s
    );
    assert!(
        (route.distance_m - 1000.0).abs() <= 1.0,
        "expected distance ~1000.0, got {}",
        route.distance_m
    );
}

// ---------------------------------------------------------------------------
// 2. Flat plane (off-axis 26.57 deg)
// ---------------------------------------------------------------------------

#[test]
fn flat_plane_off_axis_26_57_deg_string_pulls_to_at_most_3_vertices() {
    let ground = flat_heightmap(2, 1024.0, None);
    let truck = mover(MoverKind::Truck); // 10.0 m/s offroad
    // dx = 896, dy = 448 => angle = atan2(1,2) = 26.565 deg, distance = 1001.76 m, ETA = 100.18 s.
    let start = Vec2::new(62.0, 262.0);
    let goal = Vec2::new(958.0, 710.0);
    let angle_deg = (goal.y - start.y).atan2(goal.x - start.x).to_degrees();
    assert!((angle_deg - 26.57).abs() <= 0.05);

    let route = route_between(&ground, None, None, 4.0, &truck, start, goal)
        .expect("off-axis route");
    assert!(
        (route.eta_s - 100.0).abs() <= 0.5,
        "expected eta 100.0 ± 0.5, got {}",
        route.eta_s
    );
    assert!(
        route.polyline.len() <= 3,
        "expected <= 3 vertices after string pulling, got {}",
        route.polyline.len()
    );
}

// ---------------------------------------------------------------------------
// 3. Uniform ramp (S = ±0.15)
// ---------------------------------------------------------------------------

#[test]
fn uniform_ramp_uphill_slower_than_downhill_for_foot_and_vehicle() {
    let map_size = 512.0;
    let slope_x = 0.15;
    let ground = ramp_heightmap(129, map_size, 100.0, slope_x);
    let west = Vec2::new(50.0, 258.0);
    let east = Vec2::new(450.0, 258.0);

    for kind in [MoverKind::Foot, MoverKind::Truck] {
        let prof = mover(kind);
        let up = route_between(&ground, None, None, 4.0, &prof, west, east)
            .expect("uphill route");
        let down = route_between(&ground, None, None, 4.0, &prof, east, west)
            .expect("downhill route");
        assert!(
            up.eta_s > down.eta_s + 5.0,
            "{kind:?}: expected uphill ({:.2}) > downhill ({:.2})",
            up.eta_s,
            down.eta_s
        );
        let dist = east.x - west.x;
        let expected_up = dist / (prof.offroad_mps * prof.grade_factor(slope_x));
        let expected_down = dist / (prof.offroad_mps * prof.grade_factor(-slope_x));
        assert!(
            (up.eta_s - expected_up).abs() <= 1.0,
            "{kind:?} uphill eta {:.2} vs expected {expected_up:.2}",
            up.eta_s
        );
        assert!(
            (down.eta_s - expected_down).abs() <= 1.0,
            "{kind:?} downhill eta {:.2} vs expected {expected_down:.2}",
            down.eta_s
        );
    }
}

// ---------------------------------------------------------------------------
// 4. Steep cliff detour
// ---------------------------------------------------------------------------

#[test]
fn steep_cliff_ridge_forces_detour_through_saddle_gap() {
    let res = 129usize; // 4 m spacing on 512 m map
    let map_size = 512.0;
    let height_scale = 80.0;
    let mut data = vec![0u16; res * res];
    for iy in 0..res {
        // Heightmap row 0 is South -> world_y = (res - 1 - iy) * 4.0.
        let world_y = ((res - 1 - iy) as f64 / (res - 1) as f64) * map_size;
        let in_gap = (320.0..=384.0).contains(&world_y);
        for ix in 0..res {
            let world_x = (ix as f64 / (res - 1) as f64) * map_size;
            let elev = if in_gap {
                0.0
            } else if (240.0..=272.0).contains(&world_x) {
                let d_edge = (world_x - 240.0).min(272.0 - world_x);
                (d_edge * 5.0).min(60.0) // slope ~5.0 (~78 deg), well above truck 22 deg
            } else {
                0.0
            };
            data[iy * res + ix] = ((elev / height_scale) * 65535.0_f64).round() as u16;
        }
    }
    let ground = Heightmap::new(res, map_size, height_scale, data).expect("cliff map");
    let truck = mover(MoverKind::Truck);
    let route = route_between(
        &ground,
        None,
        None,
        4.0,
        &truck,
        Vec2::new(102.0, 126.0),
        Vec2::new(410.0, 126.0),
    )
    .expect("detour through saddle gap");

    assert!(
        route.polyline.iter().any(|p| p.y > 300.0),
        "expected route to detour south through saddle gap [320, 384], got {:?}",
        route.polyline
    );
    assert_polyline_max_grade(&route, &ground, truck.max_grade_deg);
}

// ---------------------------------------------------------------------------
// 5. 1 m wall with 2 m gap vs 8 m gap (phase shifts 0, 2, 4 m)
// ---------------------------------------------------------------------------

#[test]
fn one_meter_wall_2m_vs_8m_gap_across_phase_shifts() {
    let map_size = 256.0;
    let ground = flat_heightmap(2, map_size, None);
    let foot = mover(MoverKind::Foot);
    let truck = mover(MoverKind::Truck);

    for shift in [0usize, 2, 4] {
        let wall_x = 128 + shift;
        let gap2_y0 = 60 + shift; // 2 m gap: [gap2_y0, gap2_y0 + 2)
        let gap8_y0 = 160 + shift; // 8 m gap: [gap8_y0, gap8_y0 + 8)
        let mut cells = Vec::new();
        for y in 0..256usize {
            let in_2m = y >= gap2_y0 && y < gap2_y0 + 2;
            let in_8m = y >= gap8_y0 && y < gap8_y0 + 8;
            if !in_2m && !in_8m {
                cells.push((wall_x, y, 5.0));
            }
        }
        let dsm = dsm_from_cells(256, &cells);
        let start = Vec2::new(60.0, gap2_y0 as f64 + 1.0);
        let goal = Vec2::new(196.0, gap2_y0 as f64 + 1.0);

        for cell_m in [4.0, 8.0] {
            let foot_route = route_between(&ground, Some(&dsm), None, cell_m, &foot, start, goal)
                .unwrap_or_else(|e| {
                    panic!("foot should pass 2m gap at shift={shift}, cell_m={cell_m}: {e:?}")
                });
            assert!(
                foot_route.polyline.iter().all(|p| p.y < 110.0),
                "foot should use 2m gap at shift={shift}, cell_m={cell_m}, got {:?}",
                foot_route.polyline
            );

            let truck_route =
                route_between(&ground, Some(&dsm), None, cell_m, &truck, start, goal)
                    .unwrap_or_else(|e| {
                        panic!("truck should detour via 8m gap at shift={shift}, cell_m={cell_m}: {e:?}")
                    });
            assert!(
                truck_route.polyline.iter().any(|p| p.y >= (gap8_y0 as f64 - 8.0)),
                "truck must detour through 8m gap at shift={shift}, cell_m={cell_m}, got {:?}",
                truck_route.polyline
            );
        }
    }
}

// ---------------------------------------------------------------------------
// 6. Gapless 1 m wall & 2 m wall across a road cell
// ---------------------------------------------------------------------------

#[test]
fn gapless_wall_and_wall_across_road_block_correctly() {
    let ground = flat_heightmap(2, 128.0, None);
    let foot = mover(MoverKind::Foot);
    let truck = mover(MoverKind::Truck);

    // Gapless 1 m wall across the whole map.
    let wall_cells: Vec<(usize, usize, f64)> = (0..128).map(|y| (64, y, 5.0)).collect();
    let wall_dsm = dsm_from_cells(128, &wall_cells);
    for kind in [MoverKind::Foot, MoverKind::Truck] {
        let res = route_between(
            &ground,
            Some(&wall_dsm),
            None,
            4.0,
            &mover(kind),
            Vec2::new(20.0, 62.0),
            Vec2::new(100.0, 62.0),
        );
        assert_eq!(res, Err(RouteFailure::NoPath), "{kind:?} must be blocked by gapless wall");
    }

    // Solid 2 m thick wall across a Paved road cell blocks both truck and foot.
    let road_cells: Vec<(usize, usize, RoadClass)> = (0..64)
        .flat_map(|x| (30..34).map(move |y| (x, y, RoadClass::Paved)))
        .collect();
    let roads = roads_from_cells(64, 2.0, &road_cells);
    let solid_2m: Vec<(usize, usize, f64)> = (0..128)
        .flat_map(|y| [(63, y, 5.0), (64, y, 5.0)])
        .collect();
    let solid_2m_dsm = dsm_from_cells(128, &solid_2m);
    assert_eq!(
        route_between(
            &ground,
            Some(&solid_2m_dsm),
            Some(&roads),
            4.0,
            &truck,
            Vec2::new(20.0, 62.0),
            Vec2::new(100.0, 62.0),
        ),
        Err(RouteFailure::NoPath)
    );
    assert_eq!(
        route_between(
            &ground,
            Some(&solid_2m_dsm),
            Some(&roads),
            4.0,
            &foot,
            Vec2::new(20.0, 62.0),
            Vec2::new(100.0, 62.0),
        ),
        Err(RouteFailure::NoPath)
    );

    // Road narrowed by DSM walls to a 2 m opening: foot passes, truck blocked.
    let narrowed_cells: Vec<(usize, usize, f64)> = (0..128)
        .filter(|&y| !(63..65).contains(&y))
        .flat_map(|y| [(63, y, 5.0), (64, y, 5.0)])
        .collect();
    let narrowed_dsm = dsm_from_cells(128, &narrowed_cells);
    assert!(route_between(
        &ground,
        Some(&narrowed_dsm),
        Some(&roads),
        4.0,
        &foot,
        Vec2::new(20.0, 62.0),
        Vec2::new(100.0, 62.0),
    )
    .is_ok());
    assert_eq!(
        route_between(
            &ground,
            Some(&narrowed_dsm),
            Some(&roads),
            4.0,
            &truck,
            Vec2::new(20.0, 62.0),
            Vec2::new(100.0, 62.0),
        ),
        Err(RouteFailure::NoPath)
    );
}

// ---------------------------------------------------------------------------
// 7. Diagonal corner-cutting trap & intra-cell staggered Z-wall baffle
// ---------------------------------------------------------------------------

#[test]
fn diagonal_corner_trap_and_intracell_z_baffle_block_all_movers() {
    let ground = flat_heightmap(2, 128.0, None);

    // Two wall segments meeting ONLY diagonally at shared corner vertex (64.0, 64.0).
    let mut diag_cells = Vec::new();
    for y in 0..64 {
        diag_cells.push((64, y, 6.0)); // includes (64, 63) -> [64,65] x [63,64]
    }
    for y in 64..128 {
        diag_cells.push((63, y, 6.0)); // includes (63, 64) -> [63,64] x [64,65]
    }
    let diag_dsm = dsm_from_cells(128, &diag_cells);

    for cell_m in [4.0, 8.0] {
        for kind in MoverKind::GROUND {
            let res = route_between(
                &ground,
                Some(&diag_dsm),
                None,
                cell_m,
                &mover(kind),
                Vec2::new(20.0, 60.0),
                Vec2::new(100.0, 60.0),
            );
            assert_eq!(
                res,
                Err(RouteFailure::NoPath),
                "diagonal corner trap failed at cell_m={cell_m} for {kind:?}"
            );
        }
    }

    // Intra-cell zero-gap staggered Z-wall baffle inside single 8 m cell [64,72) x [64,72).
    let mut z_cells = Vec::new();
    for y in 0..64 {
        z_cells.push((65, y, 6.0)); // north seal entering cell at (65, 64)
    }
    for y in 64..=69 {
        z_cells.push((65, y, 6.0)); // left leg down inside cell
    }
    for x in 65..=70 {
        z_cells.push((x, 69, 6.0)); // horizontal bar across cell
    }
    for y in 66..=69 {
        z_cells.push((70, y, 6.0)); // staggered return leg inside cell
    }
    for x in 67..=70 {
        z_cells.push((x, 66, 6.0)); // upper stagger lip inside cell
    }
    for y in 69..128 {
        z_cells.push((70, y, 6.0)); // south seal exiting cell at (70, 72)
    }
    let z_dsm = dsm_from_cells(128, &z_cells);

    for kind in MoverKind::GROUND {
        let res = route_between(
            &ground,
            Some(&z_dsm),
            None,
            8.0,
            &mover(kind),
            Vec2::new(20.0, 68.0),
            Vec2::new(108.0, 68.0),
        );
        assert_eq!(
            res,
            Err(RouteFailure::NoPath),
            "intra-cell Z-baffle leaked for {kind:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// 8. Clearance precision, corridors, road anchor, oracle & Round 4 seams
// ---------------------------------------------------------------------------

fn diagonal_corridor_dsm(grid_size: u16, width_m: f64, off_m: f64) -> DsmGrid {
    let half = width_m * 0.5;
    let mut cells = Vec::new();
    for iy in 0..usize::from(grid_size) {
        let cy = iy as f64 + 0.5;
        for ix in 0..usize::from(grid_size) {
            let cx = ix as f64 + 0.5;
            let perp = ((cy - cx) / SQRT_2 - off_m).abs();
            if perp > half {
                cells.push((ix, iy, 5.0));
            }
        }
    }
    dsm_from_cells(grid_size, &cells)
}

#[test]
fn angled_5m_corridor_4m_grid_passes_truck_and_tank_at_all_phases() {
    let ground = flat_heightmap(2, 128.0, None);
    let truck = mover(MoverKind::Truck);
    let tank = mover(MoverKind::Tank);

    for off in [0.0, 0.25, 0.5, 0.707] {
        let dsm = diagonal_corridor_dsm(128, 5.0, off);
        let start = Vec2::new(18.0, 18.0 + off * SQRT_2);
        let goal = Vec2::new(110.0, 110.0 + off * SQRT_2);
        assert!(
            route_between(&ground, Some(&dsm), None, 4.0, &truck, start, goal).is_ok(),
            "truck failed 45-deg 5.0m corridor at off={off}"
        );
        assert!(
            route_between(&ground, Some(&dsm), None, 4.0, &tank, start, goal).is_ok(),
            "tank failed 45-deg 5.0m corridor at off={off}"
        );
    }
}

#[test]
fn angled_6m_corridor_8m_grid_passes_foot_and_truck() {
    let ground = flat_heightmap(2, 128.0, None);
    let foot = mover(MoverKind::Foot);
    let truck = mover(MoverKind::Truck);
    let dsm = diagonal_corridor_dsm(128, 6.0, 0.0);
    let start = Vec2::new(20.0, 20.0);
    let goal = Vec2::new(108.0, 108.0);
    assert!(route_between(&ground, Some(&dsm), None, 8.0, &foot, start, goal).is_ok());
    assert!(route_between(&ground, Some(&dsm), None, 8.0, &truck, start, goal).is_ok());
}

#[test]
fn straight_corridors_and_doorways_match_mover_widths() {
    let ground = flat_heightmap(2, 128.0, None);
    let start = Vec2::new(20.0, 62.0);
    let goal = Vec2::new(100.0, 62.0);

    // Straight 4.0 m road: truck (3.5 m) & tank (4.0 m) pass.
    let road4: Vec<(usize, usize, f64)> = (0..128)
        .filter(|&y| !(60..64).contains(&y))
        .flat_map(|y| (0..128).map(move |x| (x, y, 5.0)))
        .collect();
    let dsm4 = dsm_from_cells(128, &road4);
    assert!(route_between(&ground, Some(&dsm4), None, 4.0, &mover(MoverKind::Truck), start, goal).is_ok());
    assert!(route_between(&ground, Some(&dsm4), None, 4.0, &mover(MoverKind::Tank), start, goal).is_ok());

    // 2.0 m gap: foot (1.0 m) & bike (1.5 m) pass; jeep (2.5 m) & truck (3.5 m) blocked.
    let gap2: Vec<(usize, usize, f64)> = (0..128)
        .filter(|&y| !(61..63).contains(&y))
        .map(|y| (64, y, 5.0))
        .collect();
    let dsm2 = dsm_from_cells(128, &gap2);
    assert!(route_between(&ground, Some(&dsm2), None, 4.0, &mover(MoverKind::Foot), start, goal).is_ok());
    assert!(route_between(&ground, Some(&dsm2), None, 4.0, &mover(MoverKind::Bike), start, goal).is_ok());
    assert_eq!(
        route_between(&ground, Some(&dsm2), None, 4.0, &mover(MoverKind::Jeep), start, goal),
        Err(RouteFailure::NoPath)
    );
    assert_eq!(
        route_between(&ground, Some(&dsm2), None, 4.0, &mover(MoverKind::Truck), start, goal),
        Err(RouteFailure::NoPath)
    );

    // 1.0 m doorway: foot (1.0 m) passes; bike (1.5 m) blocked.
    let door1: Vec<(usize, usize, f64)> = (0..128)
        .filter(|&y| y != 62)
        .map(|y| (64, y, 5.0))
        .collect();
    let dsm1 = dsm_from_cells(128, &door1);
    assert!(route_between(&ground, Some(&dsm1), None, 4.0, &mover(MoverKind::Foot), start, goal).is_ok());
    assert_eq!(
        route_between(&ground, Some(&dsm1), None, 4.0, &mover(MoverKind::Bike), start, goal),
        Err(RouteFailure::NoPath)
    );
}

#[test]
fn road_preferring_anchor_prevents_severance_by_disconnected_courtyard() {
    // 8 m row y=[64, 72) contains:
    //   y=[64, 67): continuous 3 m paved road across map (clearance 3.0 m)
    //   y=67: 1 m dividing wall
    //   y=[68, 72): disconnected 4 m courtyard rooms divided every 8 m (clearance 4.0 m)
    let ground = flat_heightmap(2, 128.0, None);
    let mut road_cells = Vec::new();
    for x in 0..128 {
        for y in 64..67 {
            road_cells.push((x, y, RoadClass::Paved));
        }
    }
    let roads = roads_from_cells(128, 1.0, &road_cells);

    let mut wall_cells = Vec::new();
    for x in 0..128 {
        wall_cells.push((x, 63, 5.0)); // north boundary of road
        wall_cells.push((x, 67, 5.0)); // divider between road & courtyard
        wall_cells.push((x, 72, 5.0)); // south boundary of courtyard
    }
    for x in (0..128).step_by(8) {
        for y in 68..72 {
            wall_cells.push((x, y, 5.0)); // walls splitting courtyard into isolated pockets
        }
    }
    let dsm = dsm_from_cells(128, &wall_cells);

    let start = Vec2::new(12.0, 66.0);
    let goal = Vec2::new(116.0, 66.0);
    for kind in [MoverKind::Foot, MoverKind::Jeep] {
        route_between(&ground, Some(&dsm), Some(&roads), 8.0, &mover(kind), start, goal)
            .unwrap_or_else(|e| panic!("{kind:?} must remain connected along 3m road: {e:?}"));
    }
}

#[test]
fn edt_05m_window_matches_brute_force_oracle_on_random_40x40_tiles() {
    let w = 40usize;
    let h = 40usize;
    let lw = w * 2 + 1;
    let lh = h * 2 + 1;
    let mut rng = XorShift64(0x9E37_79B9_7F4A_7C15);

    for trial in 0..3 {
        let mut blocked = vec![false; w * h];
        // Test varied densities including sparse single-cell pillars and walls.
        let thresh = match trial {
            0 => 10,
            1 => 25,
            _ => 5,
        };
        for cell in &mut blocked {
            *cell = (rng.next_u64() % 100) < thresh;
        }
        let got = edt_05m_window(&blocked, w, h);
        let mut max_err = 0.0_f64;
        for hy in 0..lh {
            for hx in 0..lw {
                let oracle = brute_dist_to_squares(hx as f64 * 0.5, hy as f64 * 0.5, &blocked, w, h);
                let err = (f64::from(got[hy * lw + hx]) - oracle).abs();
                if err > max_err {
                    max_err = err;
                }
            }
        }
        assert!(
            max_err < 1e-6,
            "trial {trial}: max EDT error {max_err} >= 1e-6"
        );
    }
}

#[test]
fn tile_seam_min_merge_empty_halo_and_invalid_dsm_cell_size() {
    let ground = flat_heightmap(2, 64.0, None);

    // (a) Obstacles at x=27 (tile 0,0) AND x=32 (tile 1,0). Tile (1,0)'s halo reaches
    // x=28.0 and must NOT erase tile (0,0)'s wall at x=27.
    let mut seam_cells: Vec<(usize, usize, f64)> = (0..64).map(|y| (27, y, 6.0)).collect();
    for y in 20..44 {
        seam_cells.push((32, y, 6.0));
    }
    let seam_dsm = dsm_from_cells(64, &seam_cells);
    let grid = NavGrid::build(&ground, Some(&seam_dsm), None, 4.0).expect("seam grid");
    // Cell ix=6 covers [24,28), ix=7 covers [28,32). Edge crossing x=27 must be 0 dm.
    for iy in 0..grid.dim() {
        let u = iy * grid.dim() + 6;
        let v = iy * grid.dim() + 7;
        assert_eq!(
            grid.edge_w_dm(u, v),
            0,
            "tile-seam overlap erased x=27 wall on row {iy}"
        );
    }
    assert_eq!(
        route_between(
            &ground,
            Some(&seam_dsm),
            None,
            4.0,
            &mover(MoverKind::Foot),
            Vec2::new(10.0, 30.0),
            Vec2::new(50.0, 30.0),
        ),
        Err(RouteFailure::NoPath)
    );

    // (b) Obstacle ONLY at x=32 (tile 1,0); tile (0,0) is empty.
    // Wall at x=32 with 2 m gap at y=[30, 32): halo must propagate into tile (0,0).
    let left_empty_cells: Vec<(usize, usize, f64)> = (0..64)
        .filter(|&y| !(30..32).contains(&y))
        .map(|y| (32, y, 6.0))
        .collect();
    let left_empty_dsm = dsm_from_cells(64, &left_empty_cells);
    let left_grid = NavGrid::build(&ground, Some(&left_empty_dsm), None, 4.0).expect("left empty grid");
    // Edge completely inside tile (0,0) touching x=32.0 (ix=6 -> ix=7) must be < 255.
    let e_in_empty = left_grid.edge_w_dm(7 * left_grid.dim() + 6, 7 * left_grid.dim() + 7);
    assert!(
        e_in_empty < 255,
        "halo from x=32 did not populate empty tile (0,0): edge_w_dm={e_in_empty}"
    );
    assert!(route_between(
        &ground,
        Some(&left_empty_dsm),
        None,
        4.0,
        &mover(MoverKind::Foot),
        Vec2::new(10.0, 31.0),
        Vec2::new(50.0, 31.0),
    )
    .is_ok());
    assert_eq!(
        route_between(
            &ground,
            Some(&left_empty_dsm),
            None,
            4.0,
            &mover(MoverKind::Jeep),
            Vec2::new(10.0, 31.0),
            Vec2::new(50.0, 31.0),
        ),
        Err(RouteFailure::NoPath)
    );

    // (c) Non-1 m DsmGrid must return Err(RoutingError::InvalidCellSize).
    let bad_dsm = DsmGrid::new(32, 2.0, 0.5, vec![]).expect("valid 2m DsmGrid");
    assert_eq!(
        NavGrid::build(&ground, Some(&bad_dsm), None, 4.0).unwrap_err(),
        RoutingError::InvalidCellSize
    );
}

// ---------------------------------------------------------------------------
// 9. bridge_over_river_with_dsm_deck (AC-6)
// ---------------------------------------------------------------------------

#[test]
fn bridge_over_river_with_dsm_deck() {
    let res = 65usize; // 4 m spacing on 256 m map
    let map_size = 256.0;
    let height_scale = 30.0;
    let mut data = vec![0u16; res * res];
    for iy in 0..res {
        for ix in 0..res {
            let x = (ix as f64 / (res - 1) as f64) * map_size;
            let elev = if (112.0..=144.0).contains(&x) {
                0.0 // deep river trench with steep banks (20 m drop over 4 m)
            } else {
                20.0
            };
            data[iy * res + ix] = ((elev / height_scale) * 65535.0_f64).round() as u16;
        }
    }
    let ground = Heightmap::new(res, map_size, height_scale, data)
        .expect("river heightmap")
        .with_water_level(Some(10.0));

    // 8 m wide DSM bridge deck (>= 1.5 m AGL) at y=[124, 132).
    let deck_cells: Vec<(usize, usize, f64)> = (108..148)
        .flat_map(|x| (124..132).map(move |y| (x, y, 10.0)))
        .collect();
    let dsm = dsm_from_cells(256, &deck_cells);

    let bridge_cells: Vec<(usize, usize, RoadClass)> = (108..148)
        .flat_map(|x| (124..132).map(move |y| (x, y, RoadClass::Bridge)))
        .collect();
    let roads = roads_from_cells(256, 1.0, &bridge_cells);

    let start = Vec2::new(62.0, 62.0);
    let goal = Vec2::new(194.0, 62.0);

    for kind in [MoverKind::Foot, MoverKind::Truck] {
        let prof = mover(kind);
        // Without RoadClass::Bridge: impassable river + steep banks.
        assert_eq!(
            route_between(&ground, Some(&dsm), None, 4.0, &prof, start, goal),
            Err(RouteFailure::NoPath),
            "{kind:?} must not cross river without Bridge road class"
        );

        // With RoadClass::Bridge: crosses river at deck.
        let route = route_between(&ground, Some(&dsm), Some(&roads), 4.0, &prof, start, goal)
            .unwrap_or_else(|e| panic!("{kind:?} must cross DSM bridge deck: {e:?}"));
        assert!(
            route.polyline.iter().any(|p| (120.0..=136.0).contains(&p.y)),
            "{kind:?} route did not cross at bridge deck y=[124,132): {:?}",
            route.polyline
        );
    }
}

// ---------------------------------------------------------------------------
// 10. All 5 RouteFailure variants (NoPath + BeyondHorizon on ONE map)
// ---------------------------------------------------------------------------

#[test]
fn all_five_route_failure_variants_including_combined_nopath_and_beyond_horizon() {
    let map_size = 4096.0;
    let res = 33usize;
    let mut data = vec![((20.0_f64 / 40.0) * 65535.0).round() as u16; res * res];
    // Small water pool near (400, 400).
    for iy in 0..res {
        let world_y = ((res - 1 - iy) as f64 / (res - 1) as f64) * map_size;
        for ix in 0..res {
            let world_x = (ix as f64 / (res - 1) as f64) * map_size;
            if (380.0..=520.0).contains(&world_x) && (380.0..=520.0).contains(&world_y) {
                data[iy * res + ix] = 0;
            }
        }
    }
    let ground = Heightmap::new(res, map_size, 40.0, data)
        .expect("large map")
        .with_water_level(Some(5.0));

    // Walled-off disconnected island at [200, 260] x [200, 260] (interior open!).
    let mut island_wall = Vec::new();
    for i in 200..=260 {
        island_wall.push((i, 200, 6.0));
        island_wall.push((i, 260, 6.0));
        island_wall.push((200, i, 6.0));
        island_wall.push((260, i, 6.0));
    }
    let dsm = dsm_from_cells(4096, &island_wall);
    let foot = mover(MoverKind::Foot); // 3.5 m/s => 900 s reaches ~3150 m; corner ~5700 m.
    let grid = Arc::new(NavGrid::build(&ground, Some(&dsm), None, 16.0).expect("grid"));
    let forb = empty_forbidden(&grid);

    let field = run_search(&grid, &foot, &forb, &[src(40.0, 40.0)], 900.0, false);

    // 1. OutOfBounds
    assert_eq!(
        field.route_to(Vec2::new(-10.0, 40.0), &grid, &foot, &forb, Some(&dsm)),
        Err(RouteFailure::OutOfBounds)
    );
    assert_eq!(
        field.route_to(Vec2::new(map_size + 10.0, 40.0), &grid, &foot, &forb, Some(&dsm)),
        Err(RouteFailure::OutOfBounds)
    );

    // 2. GoalBlocked (water cell)
    assert_eq!(
        field.route_to(Vec2::new(450.0, 450.0), &grid, &foot, &forb, Some(&dsm)),
        Err(RouteFailure::GoalBlocked)
    );

    // 3. NoPath (inside walled-off island, which has valid interior edges!)
    assert_eq!(
        field.route_to(Vec2::new(230.0, 230.0), &grid, &foot, &forb, Some(&dsm)),
        Err(RouteFailure::NoPath)
    );

    // 4. BeyondHorizon (reachable far corner on the SAME map & CostField!)
    assert_eq!(
        field.route_to(Vec2::new(4070.0, 4070.0), &grid, &foot, &forb, Some(&dsm)),
        Err(RouteFailure::BeyondHorizon)
    );

    // 5. StartBlocked (water spawn)
    let blocked_field = run_search(&grid, &foot, &forb, &[src(450.0, 450.0)], 900.0, false);
    assert_eq!(
        blocked_field.route_to(Vec2::new(1000.0, 1000.0), &grid, &foot, &forb, Some(&dsm)),
        Err(RouteFailure::StartBlocked)
    );
}

// ---------------------------------------------------------------------------
// 11. String-pulling guards
// ---------------------------------------------------------------------------

#[test]
fn string_pulling_respects_water_bay() {
    let truck = mover(MoverKind::Truck);
    let res = 33usize;
    let map_size = 128.0;
    let mut water_data = vec![((10.0_f64 / 20.0) * 65535.0).round() as u16; res * res];
    for iy in 0..res {
        let wy = ((res - 1 - iy) as f64 / (res - 1) as f64) * map_size;
        for ix in 0..res {
            let wx = (ix as f64 / (res - 1) as f64) * map_size;
            if (48.0..=80.0).contains(&wx) && (0.0..=84.0).contains(&wy) {
                water_data[iy * res + ix] = 0;
            }
        }
    }
    let water_map = Heightmap::new(res, map_size, 20.0, water_data)
        .expect("water map")
        .with_water_level(Some(2.0));
    let water_route = route_between(
        &water_map,
        None,
        None,
        4.0,
        &truck,
        Vec2::new(18.0, 30.0),
        Vec2::new(110.0, 30.0),
    )
    .expect("around water bay");
    let water_grid = NavGrid::build(&water_map, None, None, 4.0).unwrap();
    for seg in water_route.polyline.windows(2) {
        for i in 0..=40 {
            let t = i as f64 / 40.0;
            let p = Vec2::new(
                seg[0].x + (seg[1].x - seg[0].x) * t,
                seg[0].y + (seg[1].y - seg[0].y) * t,
            );
            let (ix, iy) = water_grid.world_to_cell(p).unwrap();
            assert!(
                !water_grid.is_water_cell(iy * water_grid.dim() + ix),
                "route cut water at {p:?}"
            );
        }
    }
}

#[test]
fn string_pulling_respects_forbidden_zone_and_cliff() {
    let truck = mover(MoverKind::Truck);
    let flat = flat_heightmap(2, 128.0, None);
    let fgrid = Arc::new(NavGrid::build(&flat, None, None, 4.0).unwrap());
    let forb = Arc::new(
        fgrid.forbid_from(|p| (48.0..=80.0).contains(&p.x) && (0.0..=84.0).contains(&p.y)),
    );
    let ffield = run_search(&fgrid, &truck, &forb, &[src(18.0, 30.0)], 900.0, false);
    let frout = ffield
        .route_to(Vec2::new(110.0, 30.0), &fgrid, &truck, &forb, None)
        .expect("around forbidden");
    for seg in frout.polyline.windows(2) {
        for i in 0..=40 {
            let t = i as f64 / 40.0;
            let p = Vec2::new(
                seg[0].x + (seg[1].x - seg[0].x) * t,
                seg[0].y + (seg[1].y - seg[0].y) * t,
            );
            let (ix, iy) = fgrid.world_to_cell(p).unwrap();
            assert!(
                !forb[iy * fgrid.dim() + ix],
                "route cut forbidden zone at {p:?}"
            );
        }
    }

    // Cliff guard: narrow cliff nose between start and goal forces detour around south tip.
    let res = 33usize;
    let map_size = 128.0;
    let height_scale = 60.0;
    let mut cliff_data = vec![0u16; res * res];
    for iy in 0..res {
        let wy = ((res - 1 - iy) as f64 / (res - 1) as f64) * map_size;
        for ix in 0..res {
            let wx = (ix as f64 / (res - 1) as f64) * map_size;
            let elev = if (52.0..=76.0).contains(&wx) && wy <= 80.0 {
                let d_edge = (wx - 52.0).min(76.0 - wx).min(80.0 - wy);
                (d_edge * 5.0).min(45.0)
            } else {
                0.0
            };
            cliff_data[iy * res + ix] = ((elev / height_scale) * 65535.0).round() as u16;
        }
    }
    let cliff_map = Heightmap::new(res, map_size, height_scale, cliff_data).expect("cliff map");
    let cliff_route = route_between(
        &cliff_map,
        None,
        None,
        4.0,
        &truck,
        Vec2::new(18.0, 30.0),
        Vec2::new(110.0, 30.0),
    )
    .expect("around cliff nose");
    assert_polyline_max_grade(&cliff_route, &cliff_map, truck.max_grade_deg);
}

#[test]
fn string_pulling_stays_on_faster_l_shaped_road() {
    let flat = flat_heightmap(2, 128.0, None);
    let truck = mover(MoverKind::Truck);
    let mut l_road = Vec::new();
    for x in 12..108 {
        for y in 16..24 {
            l_road.push((x, y, RoadClass::Paved));
        }
    }
    for y in 16..108 {
        for x in 100..108 {
            l_road.push((x, y, RoadClass::Paved));
        }
    }
    let l_roads = roads_from_cells(128, 1.0, &l_road);
    let l_route = route_between(
        &flat,
        None,
        Some(&l_roads),
        4.0,
        &truck,
        Vec2::new(18.0, 18.0),
        Vec2::new(102.0, 102.0),
    )
    .expect("L-road route");
    // Road ETA ~ (84 + 84) / 22 = 7.64 s vs diagonal offroad ~ 118.8 / 10 = 11.88 s.
    assert!(
        l_route.eta_s < 9.0,
        "route pulled off faster L-road: eta={:.2}",
        l_route.eta_s
    );
    assert!(
        l_route.polyline.iter().any(|p| p.x >= 96.0 && p.y <= 28.0),
        "route must bend at NE road corner, got {:?}",
        l_route.polyline
    );
}

#[test]
fn string_pulling_rejects_1m_pillar_on_bike_centerline() {
    let flat = flat_heightmap(2, 128.0, None);
    let bike = mover(MoverKind::Bike);
    // 1 m pillar at (64, 62) sits on exact centerline y = 62.0 between (18, 62) and (110, 62).
    let bike_pillar = dsm_from_cells(128, &[(64, 62, 5.0)]);
    let bike_route = route_between(
        &flat,
        Some(&bike_pillar),
        None,
        4.0,
        &bike,
        Vec2::new(18.0, 62.0),
        Vec2::new(110.0, 62.0),
    )
    .expect("bike around centerline pillar");
    // Direct chord (18,62)->(110,62) must be rejected.
    assert!(
        bike_route.polyline.len() > 2,
        "string-pulling pulled bike straight through centerline pillar (64,62): {:?}",
        bike_route.polyline
    );
    // Returned polyline itself must not pass through the solid pillar at (64, 62),
    // and must still reach the goal cell center (110.0, 62.0).
    assert_chord_clears_cell(&bike_route, (64, 62), bike.min_width_m);
    let last = *bike_route.polyline.last().expect("non-empty polyline");
    assert!(
        (last.x - 110.0).hypot(last.y - 62.0) <= 1e-6,
        "route stopped short of goal cell center: {last:?}"
    );
}

#[test]
fn string_pulling_rejects_1m_pillar_at_plus_1_3m_off_tank_chord() {
    let flat = flat_heightmap(2, 128.0, None);
    let tank = mover(MoverKind::Tank);

    // B3-4: Chord (22, 58) -> (102, 62) passes x=66.5 at y=60.225.
    // Pillar cell (66, 61) center is (66.5, 61.5): perpendicular offset = +1.273 m (~+1.3 m).
    // With k = 3 rays ([-2, 0, +2]) this slipped between rays; k = 5 ([-2, -1, 0, +1, +2]) catches it.
    let pillar_13 = dsm_from_cells(128, &[(66, 61, 5.0)]);
    let start = Vec2::new(22.0, 58.0);
    let goal = Vec2::new(102.0, 62.0);
    let dx = goal.x - start.x;
    let dy = goal.y - start.y;
    let len = dx.hypot(dy);
    let perp = ((66.5 - start.x) * (-dy) + (61.5 - start.y) * dx) / len;
    assert!((perp - 1.3).abs() < 0.05, "expected ~+1.3m offset, got {perp:.3}m");

    let route = route_between(&flat, Some(&pillar_13), None, 4.0, &tank, start, goal)
        .expect("tank around +1.3m pillar");
    assert!(
        route.polyline.len() > 2,
        "string-pulling pulled tank chord directly past +1.3m pillar (66,61): {:?}",
        route.polyline
    );
    assert_chord_clears_cell(&route, (66, 61), tank.min_width_m);
    let last = *route.polyline.last().expect("non-empty polyline");
    assert!(
        (last.x - goal.x).hypot(last.y - goal.y) <= 1e-6,
        "tank route stopped short of goal cell center: {last:?}"
    );
}

fn point_to_unit_square_dist(p: Vec2, ix: usize, iy: usize) -> f64 {
    let cx = p.x.clamp(ix as f64, (ix + 1) as f64);
    let cy = p.y.clamp(iy as f64, (iy + 1) as f64);
    (p.x - cx).hypot(p.y - cy)
}

fn assert_chord_clears_cell(route: &Route, cell: (usize, usize), min_width_m: f64) {
    let req_r = min_width_m * 0.5;
    for seg in route.polyline.windows(2) {
        let len = (seg[1].x - seg[0].x).hypot(seg[1].y - seg[0].y);
        let steps = (len / 0.1).ceil().max(1.0) as usize;
        for i in 0..=steps {
            let t = i as f64 / steps as f64;
            let p = Vec2::new(
                seg[0].x + (seg[1].x - seg[0].x) * t,
                seg[0].y + (seg[1].y - seg[0].y) * t,
            );
            let d = point_to_unit_square_dist(p, cell.0, cell.1);
            assert!(
                d >= req_r - 0.55,
                "chord clipped within {d:.2}m of pillar {cell:?} (need half-width {req_r:.2}m) at {p:?}"
            );
            assert!(
                d > 0.0,
                "chord intersected pillar {cell:?} directly at {p:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// 12. Roofed & water-trapped spawn semantics
// ---------------------------------------------------------------------------

#[test]
fn roofed_water_wide_roof_horizon_deferred_and_oob_spawn_semantics() {
    let res = 33usize;
    let map_size = 128.0;
    let mut data = vec![((20.0_f64 / 40.0) * 65535.0).round() as u16; res * res];
    // Water pool at [80, 120] x [80, 120].
    for iy in 0..res {
        let wy = ((res - 1 - iy) as f64 / (res - 1) as f64) * map_size;
        for ix in 0..res {
            let wx = (ix as f64 / (res - 1) as f64) * map_size;
            if (80.0..=120.0).contains(&wx) && (80.0..=120.0).contains(&wy) {
                data[iy * res + ix] = 0;
            }
        }
    }
    let ground = Heightmap::new(res, map_size, 40.0, data)
        .expect("ground")
        .with_water_level(Some(5.0));

    // Small roof over (10, 10) covering [8, 12) x [8, 12): spawn cell has 0 edges, neighbor open.
    let small_roof: Vec<(usize, usize, f64)> = (8..12)
        .flat_map(|y| (8..12).map(move |x| (x, y, 8.0)))
        .collect();
    // Wide sealed roof [20, 60) x [20, 60): no open cell within max(0, 2*cell_m=8 m) of (40, 40).
    let mut all_roofs = small_roof;
    for y in 20..60 {
        for x in 20..60 {
            all_roofs.push((x, y, 8.0));
        }
    }
    let dsm = dsm_from_cells(128, &all_roofs);
    let grid = Arc::new(NavGrid::build(&ground, Some(&dsm), None, 4.0).expect("grid"));
    let forb = empty_forbidden(&grid);
    let truck = mover(MoverKind::Truck);

    // Roofed spawn snaps cleanly.
    let roofed = run_search(&grid, &truck, &forb, &[src(10.0, 10.0)], 100.0, false);
    assert_eq!(roofed.snapped_sources, 1);
    assert_eq!(roofed.seeded_sources, 1);
    assert_eq!(roofed.unseeded_sources, 0);

    // Water-trapped spawn stays blocked, not unseeded.
    let water = run_search(&grid, &truck, &forb, &[src(100.0, 100.0)], 100.0, false);
    assert_eq!(water.seeded_sources, 0);
    assert_eq!(water.unseeded_sources, 0);
    assert_eq!(water.snapped_sources, 0);

    // Non-water wide roofed spawn increments unseeded_sources == 1.
    let wide = run_search(&grid, &truck, &forb, &[src(40.0, 40.0)], 100.0, false);
    assert_eq!(wide.seeded_sources, 0);
    assert_eq!(wide.unseeded_sources, 1);
    assert_eq!(wide.snapped_sources, 0);

    // Horizon-deferred (start_s >= horizon_s) and OOB spawns do NOT increment unseeded_sources.
    let ignored = [
        Source { at: Vec2::new(6.0, 110.0), radius_m: 0.0, start_s: 100.0, weight: 1.0 },
        Source { at: Vec2::new(6.0, 110.0), radius_m: 0.0, start_s: 150.0, weight: 1.0 },
        Source { at: Vec2::new(-5.0, 10.0), radius_m: 0.0, start_s: 0.0, weight: 1.0 },
        Source { at: Vec2::new(135.0, 10.0), radius_m: 0.0, start_s: 0.0, weight: 1.0 },
    ];
    let def_oob = run_search(&grid, &truck, &forb, &ignored, 100.0, false);
    assert_eq!(def_oob.seeded_sources, 0);
    assert_eq!(def_oob.snapped_sources, 0);
    assert_eq!(def_oob.unseeded_sources, 0);
}

// ---------------------------------------------------------------------------
// 13. MergedField unmerged tracing
// ---------------------------------------------------------------------------

#[test]
fn merged_field_picks_faster_truck_and_unmerged_trace_matches_time_at() {
    let ground = flat_heightmap(2, 1024.0, None);
    let grid = Arc::new(NavGrid::build(&ground, None, None, 4.0).expect("grid"));
    let forb = empty_forbidden(&grid);
    let foot = mover(MoverKind::Foot);
    let truck = mover(MoverKind::Truck);

    let u = Vec2::new(102.0, 510.0);
    let v = Vec2::new(602.0, 510.0); // 500 m east: Foot ~142.9 s, Truck 30 + 50 = 80.0 s

    let f_foot = run_search(&grid, &foot, &forb, &[src(u.x, u.y)], 900.0, false);
    let f_truck = run_search(
        &grid,
        &truck,
        &forb,
        &[Source { at: u, radius_m: 0.0, start_s: 30.0, weight: 1.0 }],
        900.0,
        false,
    );

    let mut merged = MergedField::empty(grid.dim(), grid.cell_m());
    merged.merge_class(&f_foot, MoverKind::Foot);
    merged.merge_class(&f_truck, MoverKind::Truck);

    assert_eq!(merged.winner_at(v), Some(MoverKind::Truck));
    let merged_t = merged.time_at(v).expect("reached in merged field");
    let route = f_truck
        .route_to(v, &grid, &truck, &forb, None)
        .expect("trace on unmerged truck field");
    assert!(
        (route.eta_s - merged_t).abs() <= 0.5,
        "unmerged truck eta {:.3} vs merged {:.3}",
        route.eta_s,
        merged_t
    );
}

// ---------------------------------------------------------------------------
// 14. resumable_equivalence (AC-3)
// ---------------------------------------------------------------------------

#[test]
fn resumable_equivalence() {
    let res = 65usize;
    let map_size = 256.0;
    let mut data = vec![0u16; res * res];
    for iy in 0..res {
        let wy = ((res - 1 - iy) as f64 / (res - 1) as f64) * map_size;
        for ix in 0..res {
            let wx = (ix as f64 / (res - 1) as f64) * map_size;
            let h = 10.0 + 3.0 * (wx / 40.0).sin() * (wy / 35.0).cos();
            data[iy * res + ix] = ((h / 40.0) * 65535.0).round() as u16;
        }
    }
    let ground = Heightmap::new(res, map_size, 40.0, data).expect("ground");

    let mut wall_cells = Vec::new();
    for y in 20..180 {
        wall_cells.push((120, y, 6.0));
    }
    for x in 120..210 {
        wall_cells.push((x, 180, 6.0));
    }
    let dsm = dsm_from_cells(256, &wall_cells);

    let mut road_cells = Vec::new();
    for x in 10..240 {
        for y in 200..208 {
            road_cells.push((x, y, RoadClass::Paved));
        }
    }
    let roads = roads_from_cells(256, 1.0, &road_cells);

    let grid = Arc::new(NavGrid::build(&ground, Some(&dsm), Some(&roads), 4.0).expect("grid"));
    let forb = empty_forbidden(&grid);
    let truck = mover(MoverKind::Truck);
    let sources = [src(22.0, 50.0)];

    let mut full_s = FieldSearch::new(
        Arc::clone(&grid),
        truck.clone(),
        Arc::clone(&forb),
        &sources,
        900.0,
        false,
    )
    .expect("full search");
    assert_eq!(full_s.step(usize::MAX), SearchStatus::Done);
    let full = full_s.finish();

    let mut step_s = FieldSearch::new(
        Arc::clone(&grid),
        truck.clone(),
        Arc::clone(&forb),
        &sources,
        900.0,
        false,
    )
    .expect("stepped search");
    let mut chunks = 0usize;
    loop {
        chunks += 1;
        match step_s.step(250) {
            SearchStatus::InProgress { pops } => assert!(pops <= 250),
            SearchStatus::Done => break,
        }
    }
    assert!(chunks > 1, "test map must exercise multiple step(250) chunks");
    let stepped = step_s.finish();

    assert_eq!(full.parent, stepped.parent);
    for (i, (a, b)) in full.time_s.iter().zip(stepped.time_s.iter()).enumerate() {
        assert_eq!(a.to_bits(), b.to_bits(), "time_s bit mismatch at cell {i}");
    }

    let goal = Vec2::new(220.0, 50.0);
    let r_full = full
        .route_to(goal, &grid, &truck, &forb, Some(&dsm))
        .expect("full route");
    let r_step = stepped
        .route_to(goal, &grid, &truck, &forb, Some(&dsm))
        .expect("stepped route");

    assert_eq!(r_full.eta_s.to_bits(), r_step.eta_s.to_bits());
    assert_eq!(r_full.distance_m.to_bits(), r_step.distance_m.to_bits());
    assert_eq!(r_full.polyline.len(), r_step.polyline.len());
    for (pa, pb) in r_full.polyline.iter().zip(r_step.polyline.iter()) {
        assert_eq!(pa.x.to_bits(), pb.x.to_bits());
        assert_eq!(pa.y.to_bits(), pb.y.to_bits());
    }
}

// ---------------------------------------------------------------------------
// 15. reverse = true
// ---------------------------------------------------------------------------

#[test]
fn reverse_search_matches_transposed_ramp_time_and_zeroes_objective() {
    let ground = ramp_heightmap(65, 256.0, 60.0, 0.15);
    let grid = Arc::new(NavGrid::build(&ground, None, None, 4.0).expect("grid"));
    let forb = empty_forbidden(&grid);
    let truck = mover(MoverKind::Truck);
    assert!(truck.boarding_delay_s > 0.0);

    let west = Vec2::new(30.0, 126.0);
    let east = Vec2::new(226.0, 126.0);

    let fwd_up = run_search(&grid, &truck, &forb, &[src(west.x, west.y)], 900.0, false);
    let rev_to_east = run_search(
        &grid,
        &truck,
        &forb,
        &[Source { at: east, radius_m: 0.0, start_s: 45.0, weight: 1.0 }],
        f64::INFINITY,
        true,
    );
    let rev_to_west = run_search(
        &grid,
        &truck,
        &forb,
        &[Source { at: west, radius_m: 0.0, start_s: 45.0, weight: 1.0 }],
        f64::INFINITY,
        true,
    );

    assert_eq!(rev_to_east.time_at(east), Some(0.0));
    assert_eq!(rev_to_west.time_at(west), Some(0.0));

    let t_fwd_up = fwd_up.time_at(east).expect("fwd up");
    let t_rev_up = rev_to_east.time_at(west).expect("rev up");
    let t_rev_down = rev_to_west.time_at(east).expect("rev down");

    assert!(
        (t_fwd_up - t_rev_up).abs() < 1e-3,
        "transposed reverse uphill {t_rev_up:.4} must match forward uphill {t_fwd_up:.4}"
    );
    assert!(
        t_rev_up > t_rev_down + 2.0,
        "reverse must preserve ramp asymmetry: up={t_rev_up:.2}, down={t_rev_down:.2}"
    );
}

// ---------------------------------------------------------------------------
// 16. likelihood_* tests (AC-4)
// ---------------------------------------------------------------------------

#[test]
fn likelihood_conserves_mass() {
    let ground = flat_heightmap(2, 256.0, None);
    let wall: Vec<(usize, usize, f64)> = (60..190).map(|y| (128, y, 5.0)).collect();
    let dsm = dsm_from_cells(256, &wall);
    let grid = Arc::new(NavGrid::build(&ground, Some(&dsm), None, 8.0).expect("grid"));
    let forb = empty_forbidden(&grid);
    let truck = mover(MoverKind::Truck);

    let obj = src(236.0, 124.0);
    let rev = run_search(&grid, &truck, &forb, &[obj], f64::INFINITY, true);
    let srcs = [
        Source { at: Vec2::new(20.0, 124.0), radius_m: 0.0, start_s: 0.0, weight: 3.0 },
        Source { at: Vec2::new(20.0, 40.0), radius_m: 0.0, start_s: 0.0, weight: 1.5 },
    ];
    let like = flow_likelihood(&rev, &grid, &truck, &forb, &srcs, 4.0).expect("likelihood");
    assert!((like.total_injected - 4.5).abs() <= 1e-6);
    assert!(
        (like.total_absorbed - like.total_injected).abs() <= 1e-4,
        "absorbed={} injected={}",
        like.total_absorbed,
        like.total_injected
    );
    assert!(like.mass.iter().all(|m| m.is_finite() && *m >= 0.0));
}

#[test]
fn likelihood_radius_conserves_weight_across_seeded_cells() {
    let ground = flat_heightmap(2, 256.0, None);
    let grid = Arc::new(NavGrid::build(&ground, None, None, 8.0).expect("grid"));
    let forb = empty_forbidden(&grid);
    let jeep = mover(MoverKind::Jeep);
    let rev = run_search(&grid, &jeep, &forb, &[src(240.0, 124.0)], f64::INFINITY, true);

    let s = Source {
        at: Vec2::new(40.0, 124.0),
        radius_m: 20.0,
        start_s: 0.0,
        weight: 5.0,
    };
    let like = flow_likelihood(&rev, &grid, &jeep, &forb, &[s], 3.0).expect("likelihood");
    assert!((like.total_injected - 5.0).abs() <= 1e-6);
    assert!((like.total_absorbed - 5.0).abs() <= 1e-4);

    // Multiple cells near (40, 124) should have received non-zero mass.
    let seeded_nonzero = (0..grid.dim() * grid.dim())
        .filter(|&i| {
            let c = grid.cell_center(i);
            (c.x - s.at.x).hypot(c.y - s.at.y) <= s.radius_m && like.mass[i] > 0.0
        })
        .count();
    assert!(seeded_nonzero >= 4, "expected multiple seeded cells, got {seeded_nonzero}");
}

#[test]
fn likelihood_exponent_sharpens_optimal_path() {
    let ground = flat_heightmap(2, 256.0, None);
    let grid = Arc::new(NavGrid::build(&ground, None, None, 8.0).expect("grid"));
    let forb = empty_forbidden(&grid);
    let jeep = mover(MoverKind::Jeep);
    let rev = run_search(&grid, &jeep, &forb, &[src(236.0, 124.0)], f64::INFINITY, true);
    let srcs = [src(20.0, 124.0)];

    let low = flow_likelihood(&rev, &grid, &jeep, &forb, &srcs, 0.5).expect("low exp");
    let high = flow_likelihood(&rev, &grid, &jeep, &forb, &srcs, 16.0).expect("high exp");

    let count_significant = |lf: &LikelihoodField| {
        lf.mass.iter().filter(|&&m| m > 0.05).count()
    };
    assert!(
        count_significant(&high) < count_significant(&low),
        "high exponent should concentrate mass onto fewer cells: high={} vs low={}",
        count_significant(&high),
        count_significant(&low)
    );
}

#[test]
fn likelihood_empty_and_unreachable_return_all_zero_no_nan() {
    let ground = flat_heightmap(2, 128.0, None);
    let wall: Vec<(usize, usize, f64)> = (0..128).map(|y| (64, y, 5.0)).collect();
    let dsm = dsm_from_cells(128, &wall);
    let grid = Arc::new(NavGrid::build(&ground, Some(&dsm), None, 8.0).expect("grid"));
    let forb = empty_forbidden(&grid);
    let foot = mover(MoverKind::Foot);

    // 0-objective field
    let empty_rev = run_search(&grid, &foot, &forb, &[], f64::INFINITY, true);
    let lf_empty = flow_likelihood(&empty_rev, &grid, &foot, &forb, &[src(20.0, 60.0)], 4.0)
        .expect("empty likelihood");
    assert_eq!(lf_empty.max_mass, 0.0);
    assert_eq!(lf_empty.total_injected, 0.0);
    assert_eq!(lf_empty.total_absorbed, 0.0);
    assert!(lf_empty.mass.iter().all(|&m| m.is_finite() && m == 0.0));

    // Unreachable source behind gapless wall
    let rev = run_search(&grid, &foot, &forb, &[src(108.0, 60.0)], f64::INFINITY, true);
    let lf_unreach = flow_likelihood(&rev, &grid, &foot, &forb, &[src(20.0, 60.0)], 4.0)
        .expect("unreachable likelihood");
    assert_eq!(lf_unreach.max_mass, 0.0);
    assert_eq!(lf_unreach.total_injected, 0.0);
    assert_eq!(lf_unreach.total_absorbed, 0.0);
    assert!(lf_unreach.mass.iter().all(|&m| m.is_finite() && m == 0.0));
}

#[test]
fn likelihood_any_asset_normalization_handles_zero_mass_class() {
    let ground = flat_heightmap(2, 128.0, None);
    let gap2: Vec<(usize, usize, f64)> = (0..128)
        .filter(|&y| !(62..64).contains(&y))
        .map(|y| (64, y, 5.0))
        .collect();
    let dsm = dsm_from_cells(128, &gap2);
    let grid = Arc::new(NavGrid::build(&ground, Some(&dsm), None, 4.0).expect("grid"));
    let forb = empty_forbidden(&grid);
    let foot = mover(MoverKind::Foot);
    let truck = mover(MoverKind::Truck);

    let obj = src(108.0, 62.0);
    let s = src(20.0, 62.0);
    let lf_foot = flow_likelihood(
        &run_search(&grid, &foot, &forb, &[obj], f64::INFINITY, true),
        &grid,
        &foot,
        &forb,
        &[s],
        4.0,
    )
    .expect("foot likelihood");
    let lf_truck = flow_likelihood(
        &run_search(&grid, &truck, &forb, &[obj], f64::INFINITY, true),
        &grid,
        &truck,
        &forb,
        &[s],
        4.0,
    )
    .expect("truck likelihood");

    assert!(lf_foot.max_mass > 0.0);
    assert_eq!(lf_truck.max_mass, 0.0);

    let classes = [&lf_foot, &lf_truck];
    for c in 0..lf_foot.mass.len() {
        let mut combined = 0.0_f32;
        for lf in classes {
            if lf.max_mass > 0.0 {
                combined = combined.max((lf.mass[c] / lf.max_mass).clamp(0.0, 1.0));
            }
        }
        let expected_foot_only = (lf_foot.mass[c] / lf_foot.max_mass).clamp(0.0, 1.0);
        assert!(combined.is_finite() && (0.0..=1.0).contains(&combined));
        assert!((combined - expected_foot_only).abs() <= 1e-6);
    }
}

#[test]
fn likelihood_cursor_masking_zeroes_beyond_cursor() {
    let ground = flat_heightmap(2, 256.0, None);
    let grid = Arc::new(NavGrid::build(&ground, None, None, 8.0).expect("grid"));
    let forb = empty_forbidden(&grid);
    let jeep = mover(MoverKind::Jeep);
    let s = src(20.0, 124.0);
    let obj = src(236.0, 124.0);

    let fwd = run_search(&grid, &jeep, &forb, &[s], 900.0, false);
    let rev = run_search(&grid, &jeep, &forb, &[obj], f64::INFINITY, true);
    let lf = flow_likelihood(&rev, &grid, &jeep, &forb, &[s], 4.0).expect("likelihood");

    let cursor_s = 5.0_f32;
    let mut masked_pos = 0usize;
    let mut masked_zero = 0usize;
    for i in 0..lf.mass.len() {
        let shown = if fwd.time_s[i].is_finite() && fwd.time_s[i] <= cursor_s {
            lf.mass[i]
        } else {
            0.0
        };
        if fwd.time_s[i] > cursor_s {
            assert_eq!(shown, 0.0);
            if lf.mass[i] > 0.0 {
                masked_zero += 1;
            }
        } else if shown > 0.0 {
            masked_pos += 1;
        }
    }
    assert!(masked_pos > 0 && masked_zero > 0);
}

// ---------------------------------------------------------------------------
// 17. Invalid-input & scale boundary tests
// ---------------------------------------------------------------------------

#[test]
fn invalid_inputs_and_scale_boundaries() {
    let ground = flat_heightmap(2, 128.0, None);
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(
            NavGrid::build(&ground, None, None, bad).unwrap_err(),
            RoutingError::InvalidCellSize,
            "cell_m={bad}"
        );
    }

    // Large cell_m = 32.0 and non-integer cell_m = 7.98 with DSM obstacles.
    let wall: Vec<(usize, usize, f64)> = (0..128).map(|y| (64, y, 5.0)).collect();
    let wall_dsm = dsm_from_cells(128, &wall);
    let gap2: Vec<(usize, usize, f64)> = (0..128)
        .filter(|&y| !(62..64).contains(&y))
        .map(|y| (64, y, 5.0))
        .collect();
    let gap2_dsm = dsm_from_cells(128, &gap2);
    let foot = mover(MoverKind::Foot);
    let truck = mover(MoverKind::Truck);
    for cell_m in [32.0, 7.98] {
        assert_eq!(
            route_between(
                &ground,
                Some(&wall_dsm),
                None,
                cell_m,
                &foot,
                Vec2::new(16.0, 62.0),
                Vec2::new(112.0, 62.0),
            ),
            Err(RouteFailure::NoPath),
            "gapless wall at cell_m={cell_m}"
        );
        assert!(
            route_between(
                &ground,
                Some(&gap2_dsm),
                None,
                cell_m,
                &foot,
                Vec2::new(16.0, 62.0),
                Vec2::new(112.0, 62.0),
            )
            .is_ok(),
            "foot must pass 2m gap at cell_m={cell_m}"
        );
        assert_eq!(
            route_between(
                &ground,
                Some(&gap2_dsm),
                None,
                cell_m,
                &truck,
                Vec2::new(16.0, 62.0),
                Vec2::new(112.0, 62.0),
            ),
            Err(RouteFailure::NoPath),
            "truck must be blocked by 2m gap at cell_m={cell_m}"
        );
    }

    let grid = Arc::new(NavGrid::build(&ground, None, None, 8.0).expect("grid"));
    let forb = empty_forbidden(&grid);

    // Mismatched forbidden.len().
    let bad_forb = Arc::new(vec![false; forb.len() - 1]);
    assert!(matches!(
        FieldSearch::new(Arc::clone(&grid), foot.clone(), bad_forb, &[], 100.0, false),
        Err(RoutingError::DimensionMismatch)
    ));

    // Invalid horizon values.
    for h in [f64::NAN, 0.0, -1.0] {
        assert!(matches!(
            FieldSearch::new(Arc::clone(&grid), foot.clone(), Arc::clone(&forb), &[], h, false),
            Err(RoutingError::InvalidHorizon)
        ));
        assert!(matches!(
            FieldSearch::new(Arc::clone(&grid), foot.clone(), Arc::clone(&forb), &[], h, true),
            Err(RoutingError::InvalidHorizon)
        ));
    }
    assert!(matches!(
        FieldSearch::new(Arc::clone(&grid), foot.clone(), Arc::clone(&forb), &[], f64::INFINITY, false),
        Err(RoutingError::InvalidHorizon)
    ));
    assert!(FieldSearch::new(Arc::clone(&grid), foot.clone(), Arc::clone(&forb), &[], f64::INFINITY, true).is_ok());

    // Invalid sources ignored safely.
    let bad_srcs = [
        Source { at: Vec2::new(f64::NAN, 20.0), radius_m: 0.0, start_s: 0.0, weight: 1.0 },
        Source { at: Vec2::new(20.0, 20.0), radius_m: 0.0, start_s: f64::NAN, weight: 1.0 },
        Source { at: Vec2::new(20.0, 20.0), radius_m: 0.0, start_s: -1.0, weight: 1.0 },
        Source { at: Vec2::new(20.0, 20.0), radius_m: 0.0, start_s: 0.0, weight: 0.0 },
        Source { at: Vec2::new(20.0, 20.0), radius_m: 0.0, start_s: 0.0, weight: -2.0 },
        Source { at: Vec2::new(20.0, 20.0), radius_m: 0.0, start_s: 0.0, weight: f64::NAN },
        Source { at: Vec2::new(20.0, 20.0), radius_m: f64::NAN, start_s: 0.0, weight: 1.0 },
    ];
    let ignored_field = run_search(&grid, &foot, &forb, &bad_srcs, 100.0, false);
    assert_eq!(ignored_field.seeded_sources, 0);
    assert_eq!(ignored_field.unseeded_sources, 0);
    assert_eq!(ignored_field.snapped_sources, 0);

    // Exponent validation & clamping.
    let rev = run_search(&grid, &foot, &forb, &[src(108.0, 108.0)], f64::INFINITY, true);
    for bad_exp in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            flow_likelihood(&rev, &grid, &foot, &forb, &[src(20.0, 20.0)], bad_exp).unwrap_err(),
            RoutingError::InvalidExponent
        );
    }
    let lf_neg = flow_likelihood(&rev, &grid, &foot, &forb, &[src(20.0, 20.0)], -5.0).expect("clamped low");
    let lf_huge = flow_likelihood(&rev, &grid, &foot, &forb, &[src(20.0, 20.0)], 1e6).expect("clamped high");
    assert!(lf_neg.mass.iter().all(|m| m.is_finite()) && (lf_neg.total_absorbed - 1.0).abs() <= 1e-4);
    assert!(lf_huge.mass.iter().all(|m| m.is_finite()) && (lf_huge.total_absorbed - 1.0).abs() <= 1e-4);

    // Mismatched forbidden.len() in flow_likelihood.
    let bad_forb_lf = vec![false; forb.len() + 1];
    assert_eq!(
        flow_likelihood(&rev, &grid, &foot, &bad_forb_lf, &[], 4.0).unwrap_err(),
        RoutingError::DimensionMismatch
    );
}

// ---------------------------------------------------------------------------
// 18. parity_4m_vs_8m (AC-13)
// ---------------------------------------------------------------------------

#[test]
fn parity_4m_vs_8m() {
    let map_size = 512.0;
    let ground = flat_heightmap(2, map_size, None);

    // Wide urban road grid: 16 m wide paved avenues every 128 m, solid buildings in interior blocks.
    let mut road_cells = Vec::new();
    let mut dsm_cells = Vec::new();
    let is_avenue = |v: usize| -> bool {
        (56..72).contains(&v)
            || (184..200).contains(&v)
            || (312..328).contains(&v)
            || (440..456).contains(&v)
    };
    for y in 0..512usize {
        for x in 0..512usize {
            if is_avenue(x) || is_avenue(y) {
                road_cells.push((x, y, RoadClass::Paved));
            } else if ((x % 128) >= 88 && (x % 128) < 168)
                || ((y % 128) >= 88 && (y % 128) < 168)
            {
                dsm_cells.push((x, y, 8.0));
            }
        }
    }
    // Add compact centered city blocks inside each quadrant leaving >= 24 m street clearance.
    for by in [88usize, 216, 344] {
        for bx in [88usize, 216, 344] {
            for y in by..(by + 80) {
                for x in bx..(bx + 80) {
                    dsm_cells.push((x, y, 10.0));
                }
            }
        }
    }
    let roads = roads_from_cells(512, 1.0, &road_cells);
    let dsm = dsm_from_cells(512, &dsm_cells);

    let start = Vec2::new(64.0, 64.0);
    let goal = Vec2::new(448.0, 448.0);
    for kind in [MoverKind::Foot, MoverKind::Jeep, MoverKind::Truck, MoverKind::Tank] {
        let prof = mover(kind);
        let r4 = route_between(&ground, Some(&dsm), Some(&roads), 4.0, &prof, start, goal)
            .unwrap_or_else(|e| panic!("{kind:?} 4m route failed: {e:?}"));
        let r8 = route_between(&ground, Some(&dsm), Some(&roads), 8.0, &prof, start, goal)
            .unwrap_or_else(|e| panic!("{kind:?} 8m route failed: {e:?}"));
        let rel_delta = (r4.eta_s - r8.eta_s).abs() / r4.eta_s;
        assert!(
            rel_delta <= 0.03,
            "{kind:?} 4m vs 8m ETA delta {:.2}% > 3%: eta4={:.2}s, eta8={:.2}s",
            rel_delta * 100.0,
            r4.eta_s,
            r8.eta_s
        );
    }
}

// ---------------------------------------------------------------------------
// 19. Round 1 review regression tests (B1-001 / M1-001 / S1-002 & B1-002)
// ---------------------------------------------------------------------------

#[test]
fn route_to_fails_closed_on_mismatched_dsm() {
    let flat = flat_heightmap(2, 128.0, None);
    let foot = mover(MoverKind::Foot);
    let grid = Arc::new(NavGrid::build(&flat, None, None, 4.0).expect("valid grid"));
    let forbidden = Arc::new(vec![false; grid.dim() * grid.dim()]);
    let src = [Source {
        at: Vec2::new(18.0, 62.0),
        radius_m: 0.0,
        start_s: 0.0,
        weight: 1.0,
    }];
    let mut search =
        FieldSearch::new(Arc::clone(&grid), foot.clone(), Arc::clone(&forbidden), &src, 900.0, false)
            .expect("search");
    search.step(usize::MAX);
    let field = search.finish();

    // Non-1.0 m DSM cell size must fail closed instead of collapsing to [start].
    let bad_cell_dsm = DsmGrid::new(64, 2.0, 0.5, vec![]).expect("2m dsm");
    assert_eq!(
        field.route_to(Vec2::new(110.0, 62.0), &grid, &foot, &forbidden, Some(&bad_cell_dsm)),
        Err(RouteFailure::NoPath)
    );

    // Wrong map extent must also fail closed.
    let bad_extent_dsm = DsmGrid::new(64, 1.0, 0.5, vec![]).expect("64m dsm");
    assert_eq!(
        field.route_to(Vec2::new(110.0, 62.0), &grid, &foot, &forbidden, Some(&bad_extent_dsm)),
        Err(RouteFailure::NoPath)
    );
}

fn assert_chord_clears_cell_strict(route: &Route, cell: (usize, usize), min_width_m: f64) {
    let req_r = min_width_m * 0.5;
    for seg in route.polyline.windows(2) {
        let len = (seg[1].x - seg[0].x).hypot(seg[1].y - seg[0].y);
        let steps = (len / 0.1).ceil().max(1.0) as usize;
        for i in 0..=steps {
            let t = i as f64 / steps as f64;
            let p = Vec2::new(
                seg[0].x + (seg[1].x - seg[0].x) * t,
                seg[0].y + (seg[1].y - seg[0].y) * t,
            );
            let d = point_to_unit_square_dist(p, cell.0, cell.1);
            assert!(
                d >= req_r - 1e-3,
                "strict clearance failed: d={d:.4}m < req_r={req_r:.4}m for cell {cell:?} at {p:?}"
            );
        }
    }
}

#[test]
fn bypass_all_segments_clear_dsm_for_foot_and_bike_corner_cases() {
    let flat = flat_heightmap(2, 128.0, None);

    // Foot diagonal corner case (B1-002): 1 m pillar at (64, 62) with tight offset chord.
    let foot = mover(MoverKind::Foot);
    let dsm = dsm_from_cells(128, &[(64, 62, 5.0)]);
    let foot_route = route_between(
        &flat,
        Some(&dsm),
        None,
        4.0,
        &foot,
        Vec2::new(18.0, 62.0),
        Vec2::new(110.0, 62.0),
    )
    .expect("foot bypasses pillar");
    assert_chord_clears_cell_strict(&foot_route, (64, 62), foot.min_width_m);
    let last_f = *foot_route.polyline.last().expect("non-empty polyline");
    assert!((last_f.x - 110.0).hypot(last_f.y - 62.0) <= 1e-6);

    // Bike pillar offset so adjacent step triggers bypass where raw_pts[0] is clear from `a`.
    let bike = mover(MoverKind::Bike);
    let bike_dsm = dsm_from_cells(128, &[(63, 62, 5.0), (63, 63, 5.0)]);
    let bike_route = route_between(
        &flat,
        Some(&bike_dsm),
        None,
        4.0,
        &bike,
        Vec2::new(18.0, 62.0),
        Vec2::new(110.0, 62.0),
    )
    .expect("bike bypasses offset pillar pair");
    assert_chord_clears_cell_strict(&bike_route, (63, 62), bike.min_width_m);
    assert_chord_clears_cell_strict(&bike_route, (63, 63), bike.min_width_m);
    let last_b = *bike_route.polyline.last().expect("non-empty polyline");
    assert!((last_b.x - 110.0).hypot(last_b.y - 62.0) <= 1e-6);
}

#[test]
fn bypass_multi_pocket_cell_reaches_goal_without_dropping_edge() {
    // B-01 regression: 8 m cell (8, 8) spans x=[64,72), y=[64,72) (center (68, 68)).
    // Dead-end pocket x=[64,69), y=[65,71) wraps right around cell_center(8,8)=(68,68),
    // strictly closer than the continuous 2 m road along x=[70,72).
    // Wall x=69 + caps y=64, x=64..70 and y=71, x=64..70 isolate the pocket completely.
    // Stepping mid-route (i > 0) from (8, 7) (a=(68, 60)) to (8, 8) clips [69,70)x[64,65)
    // on a direct chord a -> (70.5, 64), so `run_local(&[s], in_v)` MUST succeed.
    let flat = flat_heightmap(2, 128.0, None);
    let foot = mover(MoverKind::Foot);
    let mut road_cells = Vec::new();
    for y in 0..128usize {
        for x in 70..72usize {
            road_cells.push((x, y, RoadClass::Paved));
        }
    }
    let mut wall_cells = Vec::new();
    for y in 64..=71usize {
        wall_cells.push((64, y, 5.0));
        wall_cells.push((69, y, 5.0));
    }
    for x in 64..=69usize {
        wall_cells.push((x, 64, 5.0));
        wall_cells.push((x, 71, 5.0));
    }
    let roads = roads_from_cells(128, 1.0, &road_cells);
    let dsm = dsm_from_cells(128, &wall_cells);

    // Mid-route case (i > 0): start north in (8, 5), pass through (8, 7) -> (8, 8) -> (8, 12).
    let start = Vec2::new(68.0, 44.0);
    let goal = Vec2::new(68.0, 100.0);
    let route = route_between(
        &flat,
        Some(&dsm),
        Some(&roads),
        8.0,
        &foot,
        start,
        goal,
    )
    .expect("mid-route multi-pocket bypass must succeed via run_local(&[s], in_v)");
    let last = *route.polyline.last().expect("non-empty polyline");
    assert!(
        (last.x - goal.x).hypot(last.y - goal.y) <= 1e-6,
        "multi-pocket bypass dropped edge before goal: {last:?}"
    );
    for &(wx, wy, _) in &wall_cells {
        assert_chord_clears_cell_strict(&route, (wx, wy), foot.min_width_m);
    }

    // Start-inside-pocket case (i == 0): cell (8, 8)'s raw center (68, 68) lies inside the
    // dead-end pocket while its canonical road anchor is on x=[70,72) -> exercises multi-source fallback.
    let start_in_pocket = Vec2::new(68.0, 68.0);
    let route_i0 = route_between(
        &flat,
        Some(&dsm),
        Some(&roads),
        8.0,
        &foot,
        start_in_pocket,
        goal,
    )
    .expect("i == 0 multi-pocket start must relocate cleanly onto road anchor");
    let last_i0 = *route_i0.polyline.last().expect("non-empty polyline");
    assert!((last_i0.x - goal.x).hypot(last_i0.y - goal.y) <= 1e-6);
    for &(wx, wy, _) in &wall_cells {
        assert_chord_clears_cell_strict(&route_i0, (wx, wy), foot.min_width_m);
    }
}

#[test]
fn bypass_recovers_across_consecutive_split_pocket_cells_and_dead_end_pulls() {
    // Regression for kashan_desert 4 m Foot NW_to_Center:
    // A continuous E-W wall at y=66 (x=54..=71) bisects multiple consecutive 4 m cells
    // in row y=[64,68), leaving a North pocket (y<=65.5) and a South road pocket (y>=67.5).
    // Entering cell (14, 16) from the North at (13, 15) steps into the North pocket near
    // cell_center(14,16)=(58,66) and walks east to (15, 16) before hitting the wall when
    // exiting south into (16, 17). Local pocket-escape recovery must roll back to (13, 15)
    // and route cleanly around the west end (x=52..53) onto the South road.
    let flat = flat_heightmap(2, 128.0, None);
    let foot = mover(MoverKind::Foot);

    let mut road_cells = Vec::new();
    for y in 66..=69usize {
        for x in 48..=80usize {
            road_cells.push((x, y, RoadClass::Paved));
        }
    }
    let mut wall_cells = Vec::new();
    wall_cells.push((54, 65, 5.0));
    for x in 54..=71usize {
        wall_cells.push((x, 66, 5.0));
    }
    wall_cells.push((71, 65, 5.0));
    wall_cells.push((71, 64, 5.0));

    let roads = roads_from_cells(128, 1.0, &road_cells);
    let dsm = dsm_from_cells(128, &wall_cells);

    let start = Vec2::new(50.0, 58.0);
    let goal = Vec2::new(66.0, 74.0);
    let route = route_between(&flat, Some(&dsm), Some(&roads), 4.0, &foot, start, goal)
        .expect("consecutive split-pocket cells must recover around wall end");
    let last = *route.polyline.last().expect("non-empty polyline");
    assert!(
        (last.x - goal.x).hypot(last.y - goal.y) <= 1e-6,
        "recovered route did not reach goal: {last:?}"
    );
    for &(wx, wy, _) in &wall_cells {
        assert_chord_clears_cell_strict(&route, (wx, wy), foot.min_width_m);
    }

    // String-pull dead-end pocket regression:
    // U-shaped wall open to the West around (86, 66) lets an early chord pull straight into
    // cell_center(21, 16) = (86, 66) inside the pocket while the forward cell chain exits East
    // around the outside of the U. Recovery must reject the dead-end chord and clear all walls.
    let mut u_walls = Vec::new();
    for x in 84..=89usize {
        u_walls.push((x, 63, 5.0));
        u_walls.push((x, 68, 5.0));
    }
    for y in 63..=68usize {
        u_walls.push((89, y, 5.0));
    }
    let u_dsm = dsm_from_cells(128, &u_walls);
    let u_start = Vec2::new(14.0, 66.0);
    let u_goal = Vec2::new(102.0, 66.0);
    let u_route = route_between(&flat, Some(&u_dsm), None, 4.0, &foot, u_start, u_goal)
        .expect("dead-end string-pull chord must be rejected via recovery");
    let u_last = *u_route.polyline.last().expect("non-empty polyline");
    assert!(
        (u_last.x - u_goal.x).hypot(u_last.y - u_goal.y) <= 1e-6,
        "U-pocket recovery did not reach goal: {u_last:?}"
    );
    for &(wx, wy, _) in &u_walls {
        assert_chord_clears_cell_strict(&u_route, (wx, wy), foot.min_width_m);
    }
}

// ---------------------------------------------------------------------------
// 20. Phase 2: Sea, Amphibious, Boat -> Foot, WinnerSlot, and AirField
// ---------------------------------------------------------------------------

fn run_search_mode(
    grid: &Arc<NavGrid>,
    profile: &MoverProfile,
    forbidden: &Arc<Vec<bool>>,
    sources: &[Source],
    horizon_s: f64,
    reverse: bool,
    mode: DomainMode,
) -> CostField {
    let mut search = FieldSearch::new_with_mode(
        Arc::clone(grid),
        profile.clone(),
        Arc::clone(forbidden),
        sources,
        horizon_s,
        reverse,
        mode,
    )
    .expect("valid FieldSearch");
    assert_eq!(search.step(usize::MAX), SearchStatus::Done);
    search.finish()
}

fn heightmap_from_col_fn(
    res: usize,
    map_size: f64,
    height_scale: f64,
    water_level: Option<f64>,
    elev_at_x: impl Fn(f64) -> f64,
) -> Heightmap {
    let mut data = vec![0u16; res * res];
    for iy in 0..res {
        for ix in 0..res {
            let x = (ix as f64 / (res - 1) as f64) * map_size;
            let h = elev_at_x(x).clamp(0.0, height_scale);
            data[iy * res + ix] = ((h / height_scale) * 65535.0).round() as u16;
        }
    }
    Heightmap::new(res, map_size, height_scale, data)
        .expect("valid column heightmap")
        .with_water_level(water_level)
}

fn bridge_dsm_and_roads(
    map_size_m: u16,
    x_start_m: usize,
    x_end_m: usize,
    y_start_m: usize,
    y_end_m: usize,
    agl_m: f64,
) -> (DsmGrid, RoadGrid) {
    let mut dsm_cells = Vec::new();
    let mut road_cells = Vec::new();
    for y in y_start_m..y_end_m {
        for x in x_start_m..x_end_m {
            dsm_cells.push((x, y, agl_m));
            if x % 2 == 0 && y % 2 == 0 {
                road_cells.push((x / 2, y / 2, RoadClass::Bridge));
            }
        }
    }
    let dsm = dsm_from_cells(map_size_m, &dsm_cells);
    let roads = roads_from_cells(map_size_m / 2, 2.0, &road_cells);
    (dsm, roads)
}

fn assert_two_leg_boat_foot_contiguous(route: &Route) {
    assert_eq!(route.legs.len(), 2, "expected 2 legs (Sea + Ground)");
    assert_eq!(route.legs[0].kind, RouteLegKind::Sea);
    assert_eq!(route.legs[1].kind, RouteLegKind::Ground);
    assert!(!route.amphibious);
    let transition = route.transition.expect("expected beach transition point");
    let sea_end = *route.legs[0]
        .points
        .last()
        .expect("sea leg must have points");
    let ground_start = *route.legs[1]
        .points
        .first()
        .expect("ground leg must have points");
    assert!(
        (sea_end.x - transition.x).hypot(sea_end.y - transition.y) <= 1e-6,
        "sea leg end {sea_end:?} != transition {transition:?}"
    );
    assert!(
        (ground_start.x - transition.x).hypot(ground_start.y - transition.y) <= 1e-6,
        "ground leg start {ground_start:?} != transition {transition:?}"
    );
    let poly_start = *route.polyline.first().expect("non-empty polyline");
    let poly_end = *route.polyline.last().expect("non-empty polyline");
    let sea_start = *route.legs[0].points.first().unwrap();
    let ground_end = *route.legs[1].points.last().unwrap();
    assert!((poly_start.x - sea_start.x).hypot(poly_start.y - sea_start.y) <= 1e-6);
    assert!((poly_end.x - ground_end.x).hypot(poly_end.y - ground_end.y) <= 1e-6);
    assert!(
        (route.distance_m - (route.legs[0].distance_m + route.legs[1].distance_m)).abs() <= 1e-6
    );
    assert!(
        (route.eta_s - (route.legs[0].duration_s + route.legs[1].duration_s)).abs() <= 1e-4
    );
}

#[test]
fn shallow_025m_coastal_shelf_moat_traversed_by_amphibious_and_boat_foot() {
    // West deep water (x <= 96 m, depth = 10 m) -> 16 m wide 0.25 m shallow shelf
    // (x = 100..=116 m, raw = 9.75 m, depth = 0.25 m < 0.5 m) -> dry land (x >= 120 m, raw = 12 m).
    let hm = heightmap_from_col_fn(65, 256.0, 20.0, Some(10.0), |x| {
        if x <= 96.0 {
            0.0
        } else if x <= 116.0 {
            9.75
        } else {
            12.0
        }
    });
    let grid = Arc::new(NavGrid::build(&hm, None, None, 4.0).expect("grid"));
    let forb = empty_forbidden(&grid);
    let boat = mover(MoverKind::Boat);
    let foot = mover(MoverKind::Foot);
    let apc = mover(MoverKind::ApcTracked);

    let shelf_idx = grid
        .world_to_cell(Vec2::new(110.0, 128.0))
        .map(|(ix, iy)| iy * grid.dim() + ix)
        .unwrap();
    assert!(
        (grid.water_depth_m[shelf_idx] - 0.25).abs() <= 0.02,
        "expected ~0.25 m shallow shelf depth, got {}",
        grid.water_depth_m[shelf_idx]
    );
    assert!(grid.is_shallow_water(shelf_idx, boat.min_depth_m));
    assert!(!grid.is_navigable_water(shelf_idx, boat.min_depth_m, boat.min_bridge_clearance_m));

    // Boat cannot navigate directly onto the 0.25 m shelf, but Boat -> Foot wades across it.
    let boat_field = run_search_mode(
        &grid,
        &boat,
        &forb,
        &[Source {
            at: Vec2::new(22.0, 126.0),
            radius_m: 0.0,
            start_s: boat.boarding_delay_s,
            weight: 1.0,
        }],
        600.0,
        false,
        DomainMode::Sea,
    );
    assert_eq!(boat_field.time_at(Vec2::new(110.0, 126.0)), None);

    let shoreline = extract_shoreline_dismount_sources(&grid, &boat_field, &foot, &boat, &forb);
    assert!(
        !shoreline.sources.is_empty(),
        "0.25 m shallow shelf must produce shoreline dismount sources"
    );
    assert!(
        shoreline.wade_chains.iter().any(|c| !c.is_empty()),
        "expected non-empty wade chain across the 0.25 m shallow shelf"
    );
    let foot_field = run_search_mode(
        &grid,
        &foot,
        &forb,
        &shoreline.sources,
        600.0,
        false,
        DomainMode::Ground,
    );
    let bf_route = route_boat_to_land(
        &grid,
        &boat_field,
        &foot_field,
        &shoreline,
        &boat,
        &foot,
        None,
        &forb,
        Vec2::new(202.0, 126.0),
    )
    .expect("Boat -> Foot must traverse 0.25 m coastal shelf onto dry land");
    assert_two_leg_boat_foot_contiguous(&bf_route);

    // Amphibious crosses deep water -> 0.25 m shelf -> dry land seamlessly.
    let amphib_field = run_search_mode(
        &grid,
        &apc,
        &forb,
        &[Source {
            at: Vec2::new(22.0, 126.0),
            radius_m: 0.0,
            start_s: apc.boarding_delay_s,
            weight: 1.0,
        }],
        600.0,
        false,
        DomainMode::Amphibious,
    );
    let amphib_route = amphib_field
        .route_to_with_mode(
            Vec2::new(202.0, 126.0),
            &grid,
            &apc,
            &forb,
            None,
            DomainMode::Amphibious,
        )
        .expect("Amphibious must traverse 0.25 m coastal shelf onto dry land");
    assert!(amphib_route.amphibious);
    assert_eq!(amphib_route.legs.len(), 1);
    assert_eq!(amphib_route.legs[0].kind, RouteLegKind::Ground);
}

#[test]
fn bridges_clearance_matrix_and_zero_vertical_teleport() {
    let hm = flat_heightmap(2, 128.0, Some(10.0));
    let boat = mover(MoverKind::Boat);
    let apc = mover(MoverKind::ApcTracked);
    let west = Vec2::new(22.0, 62.0);
    let east = Vec2::new(106.0, 62.0);
    let bridge_cell_pt = Vec2::new(62.0, 62.0);

    // 1) 9 m high bridge, 2) dsm = None, 3) 0-tile DsmGrid: all passable underneath.
    let (high_dsm, bridge_roads) = bridge_dsm_and_roads(128, 60, 68, 0, 128, 9.0);
    let empty_dsm = DsmGrid::new(128, 1.0, 0.5, vec![]).expect("0-tile DSM");

    for (label, dsm_opt) in [
        ("9m high bridge", Some(&high_dsm)),
        ("dsm = None", None),
        ("0-tile DsmGrid", Some(&empty_dsm)),
    ] {
        let grid = Arc::new(
            NavGrid::build(&hm, dsm_opt, Some(&bridge_roads), 4.0).expect("valid bridge grid"),
        );
        let forb = empty_forbidden(&grid);

        let sea_field = run_search_mode(
            &grid,
            &boat,
            &forb,
            &[src(west.x, west.y)],
            300.0,
            false,
            DomainMode::Sea,
        );
        let sea_route = sea_field
            .route_to_with_mode(east, &grid, &boat, &forb, dsm_opt, DomainMode::Sea)
            .unwrap_or_else(|e| panic!("{label}: Boat should pass under bridge: {e:?}"));
        assert_eq!(sea_route.legs[0].kind, RouteLegKind::Sea);

        let amphib_field = run_search_mode(
            &grid,
            &apc,
            &forb,
            &[src(west.x, west.y)],
            300.0,
            false,
            DomainMode::Amphibious,
        );
        let amphib_route = amphib_field
            .route_to_with_mode(east, &grid, &apc, &forb, dsm_opt, DomainMode::Amphibious)
            .unwrap_or_else(|e| panic!("{label}: Amphibious should swim under bridge: {e:?}"));
        assert!(amphib_route.amphibious);

        // Zero vertical teleport from water up onto the bridge deck.
        assert_eq!(
            amphib_field.time_at(bridge_cell_pt),
            None,
            "{label}: Amphibious must not climb vertically from water onto bridge deck"
        );
        assert_eq!(
            amphib_field.route_to_with_mode(
                bridge_cell_pt,
                &grid,
                &apc,
                &forb,
                dsm_opt,
                DomainMode::Amphibious
            ),
            Err(RouteFailure::NoPath)
        );
    }

    // 4) Zero vertical teleport from bridge deck down into surrounding water.
    let (_dsm_span, span_roads) = bridge_dsm_and_roads(128, 60, 68, 32, 96, 9.0);
    let span_grid = Arc::new(
        NavGrid::build(&hm, Some(&high_dsm), Some(&span_roads), 4.0).expect("span grid"),
    );
    let span_forb = empty_forbidden(&span_grid);
    let deck_field = run_search_mode(
        &span_grid,
        &apc,
        &span_forb,
        &[src(bridge_cell_pt.x, bridge_cell_pt.y)],
        300.0,
        false,
        DomainMode::Amphibious,
    );
    assert!(deck_field.time_at(Vec2::new(62.0, 42.0)).is_some());
    assert_eq!(deck_field.time_at(west), None);
    assert_eq!(deck_field.time_at(east), None);

    // 5) 2 m low bridge blocks both Boat and Amphibious underneath.
    let (low_dsm, low_roads) = bridge_dsm_and_roads(128, 60, 68, 0, 128, 2.0);
    let low_grid = Arc::new(
        NavGrid::build(&hm, Some(&low_dsm), Some(&low_roads), 4.0).expect("low bridge grid"),
    );
    let low_forb = empty_forbidden(&low_grid);

    let low_sea = run_search_mode(
        &low_grid,
        &boat,
        &low_forb,
        &[src(west.x, west.y)],
        300.0,
        false,
        DomainMode::Sea,
    );
    assert_eq!(low_sea.time_at(east), None);
    assert_eq!(
        low_sea.route_to_with_mode(east, &low_grid, &boat, &low_forb, Some(&low_dsm), DomainMode::Sea),
        Err(RouteFailure::NoPath)
    );

    let low_amphib = run_search_mode(
        &low_grid,
        &apc,
        &low_forb,
        &[src(west.x, west.y)],
        300.0,
        false,
        DomainMode::Amphibious,
    );
    assert_eq!(low_amphib.time_at(east), None);
    assert_eq!(
        low_amphib.route_to_with_mode(
            east,
            &low_grid,
            &apc,
            &low_forb,
            Some(&low_dsm),
            DomainMode::Amphibious
        ),
        Err(RouteFailure::NoPath)
    );
}

#[test]
fn carrier_well_docks_escape_and_dry_land_wall_never_tunnels() {
    let water_hm = flat_heightmap(2, 256.0, Some(10.0));
    let boat = mover(MoverKind::Boat);
    let apc = mover(MoverKind::ApcTracked);
    let foot = mover(MoverKind::Foot);

    // Carrier well-dock roof over deep water: x=16..48, y=112..144 (both 6 m LPD and 20 m LHD).
    for roof_m in [6.0, 20.0] {
        let mut cells = Vec::new();
        for y in 112..144usize {
            for x in 16..48usize {
                cells.push((x, y, roof_m));
            }
        }
        let dsm = dsm_from_cells(256, &cells);
        let grid = Arc::new(NavGrid::build(&water_hm, Some(&dsm), None, 4.0).expect("dock grid"));
        let forb = empty_forbidden(&grid);
        let dock_idx = grid
            .world_to_cell(Vec2::new(26.0, 126.0))
            .map(|(ix, iy)| iy * grid.dim() + ix)
            .unwrap();
        assert!(grid.is_water_with_dsm_roof(dock_idx, boat.min_depth_m));
        assert!(!grid.is_navigable_water(dock_idx, boat.min_depth_m, boat.min_bridge_clearance_m));

        for (mode, prof) in [(DomainMode::Sea, &boat), (DomainMode::Amphibious, &apc)] {
            let field = run_search_mode(
                &grid,
                prof,
                &forb,
                &[src(26.0, 126.0)],
                300.0,
                false,
                mode,
            );
            assert_eq!(field.seeded_sources, 1, "roof={roof_m}m mode={mode:?}");
            let route = field
                .route_to_with_mode(
                    Vec2::new(202.0, 126.0),
                    &grid,
                    prof,
                    &forb,
                    Some(&dsm),
                    mode,
                )
                .unwrap_or_else(|e| {
                    panic!("roof={roof_m}m mode={mode:?} should escape well-dock: {e:?}")
                });
            assert!(route.eta_s.is_finite());
        }

        // Sealing the dock perimeter with forbidden cells must block escape (!forbidden BFS bound).
        let mut sealed_forb = vec![false; grid.dim() * grid.dim()];
        for iy in 27..=36usize {
            for ix in 3..=12usize {
                if iy == 27 || iy == 36 || ix == 3 || ix == 12 {
                    sealed_forb[iy * grid.dim() + ix] = true;
                }
            }
        }
        let sealed_forb = Arc::new(sealed_forb);
        let sealed_sea = run_search_mode(
            &grid,
            &boat,
            &sealed_forb,
            &[src(26.0, 126.0)],
            300.0,
            false,
            DomainMode::Sea,
        );
        assert_eq!(sealed_sea.seeded_sources, 0);
        assert_eq!(sealed_sea.time_at(Vec2::new(202.0, 126.0)), None);
    }

    // Over-water roof extending > 150 m in all directions exceeds WELL_DOCK_ESCAPE_RADIUS_M.
    let big_water = flat_heightmap(2, 512.0, Some(10.0));
    let mut big_roof_cells = Vec::new();
    for y in 96..416usize {
        for x in 96..416usize {
            big_roof_cells.push((x, y, 20.0));
        }
    }
    let big_dsm = dsm_from_cells(512, &big_roof_cells);
    let big_grid =
        Arc::new(NavGrid::build(&big_water, Some(&big_dsm), None, 8.0).expect("big dock grid"));
    let big_forb = empty_forbidden(&big_grid);
    let too_far = run_search_mode(
        &big_grid,
        &boat,
        &big_forb,
        &[src(256.0, 256.0)],
        300.0,
        false,
        DomainMode::Sea,
    );
    assert_eq!(too_far.seeded_sources, 0);

    // Dry-land 20 m building wall must NOT tunnel (neither via well-dock BFS nor traversal).
    let dry_hm = flat_heightmap(2, 256.0, None);
    let mut dry_wall = Vec::new();
    for y in 0..256usize {
        for x in 120..144usize {
            dry_wall.push((x, y, 20.0));
        }
    }
    let dry_dsm = dsm_from_cells(256, &dry_wall);
    let dry_grid = Arc::new(NavGrid::build(&dry_hm, Some(&dry_dsm), None, 4.0).expect("dry grid"));
    let dry_forb = empty_forbidden(&dry_grid);

    for (mode, prof) in [(DomainMode::Ground, &foot), (DomainMode::Amphibious, &apc)] {
        let wall_field = run_search_mode(
            &dry_grid,
            prof,
            &dry_forb,
            &[src(42.0, 126.0)],
            300.0,
            false,
            mode,
        );
        assert_eq!(
            wall_field.route_to_with_mode(
                Vec2::new(210.0, 126.0),
                &dry_grid,
                prof,
                &dry_forb,
                Some(&dry_dsm),
                mode,
            ),
            Err(RouteFailure::NoPath),
            "dry-land wall must not be tunneled under {mode:?}"
        );

        // Even starting inside the dry-land building roof does not trigger water well-dock escape.
        let inside_field = run_search_mode(
            &dry_grid,
            prof,
            &dry_forb,
            &[src(132.0, 126.0)],
            300.0,
            false,
            mode,
        );
        assert_eq!(inside_field.seeded_sources, 0);
    }
}

#[test]
fn sea_oob_boat_projection_masirah_style_and_no_double_boarding_delay() {
    let map_size = 1024.0;
    let hm = flat_heightmap(2, map_size, Some(10.0));
    let grid = Arc::new(NavGrid::build(&hm, None, None, 8.0).expect("masirah grid"));
    let forb = empty_forbidden(&grid);
    let boat = mover(MoverKind::Boat); // water_mps = 15.0, boarding_delay_s = 10.0

    // Spawn at x = map_size + 500.0 (within 4.0 * half_map = 2048.0).
    let oob_x = map_size + 500.0;
    let oob_y = 508.0;
    assert!((oob_x - map_size * 0.5).abs() <= AIR_SEA_OOB_HALF_MAP_MULT * (map_size * 0.5));
    let oob_src = Source {
        at: Vec2::new(oob_x, oob_y),
        radius_m: 0.0,
        start_s: boat.boarding_delay_s,
        weight: 1.0,
    };
    let field = run_search_mode(
        &grid,
        &boat,
        &forb,
        &[oob_src],
        600.0,
        false,
        DomainMode::Sea,
    );
    assert_eq!(field.seeded_sources, 1);
    assert_eq!(field.snapped_sources, 1);

    let goal = Vec2::new(204.0, 508.0);
    let route = field
        .route_to_with_mode(goal, &grid, &boat, &forb, None, DomainMode::Sea)
        .expect("OOB Masirah-style boat spawn must route onto map");
    assert_eq!(route.legs.len(), 1);
    assert_eq!(route.legs[0].kind, RouteLegKind::Sea);

    // Entry cell center is (1020.0, 508.0); expected ETA uses start_s once (no double boarding_delay_s).
    let entry = Vec2::new(1020.0, 508.0);
    let expected_eta =
        boat.boarding_delay_s + ((oob_x - entry.x).hypot(oob_y - entry.y) + (entry.x - goal.x)) / boat.water_mps;
    assert!(
        (route.eta_s - expected_eta).abs() <= 0.5,
        "expected ETA {expected_eta:.2}s (no double boarding_delay_s), got {:.2}s",
        route.eta_s
    );

    // Spawn beyond 4.0 * half_map is outside the OOB cap and ignored.
    let far_oob = Source {
        at: Vec2::new(map_size + 3000.0, 508.0),
        radius_m: 0.0,
        start_s: boat.boarding_delay_s,
        weight: 1.0,
    };
    let far_field = run_search_mode(&grid, &boat, &forb, &[far_oob], 600.0, false, DomainMode::Sea);
    assert_eq!(far_field.seeded_sources, 0);
}

#[test]
fn boat_to_foot_cliff_rejection_and_two_leg_continuity() {
    let boat = mover(MoverKind::Boat);
    let foot = mover(MoverKind::Foot);

    // Steep coastal cliff: west half deep water (0 m < wl 10 m), east half sheer 60 m cliff (~83 deg > 45 deg).
    let cliff_hm = heightmap_from_col_fn(65, 256.0, 80.0, Some(10.0), |x| {
        if x < 126.0 {
            0.0
        } else {
            60.0
        }
    });
    let cliff_grid = Arc::new(NavGrid::build(&cliff_hm, None, None, 4.0).expect("cliff grid"));
    let cliff_forb = empty_forbidden(&cliff_grid);
    let cliff_boat = run_search_mode(
        &cliff_grid,
        &boat,
        &cliff_forb,
        &[Source {
            at: Vec2::new(22.0, 126.0),
            radius_m: 0.0,
            start_s: boat.boarding_delay_s,
            weight: 1.0,
        }],
        600.0,
        false,
        DomainMode::Sea,
    );
    let cliff_seeds =
        extract_shoreline_dismount_sources(&cliff_grid, &cliff_boat, &foot, &boat, &cliff_forb);
    assert!(
        cliff_seeds.sources.is_empty(),
        "steep coastal cliff must NOT be seeded as a beach dismount"
    );

    // Valid gentle shore (elev 10.5 m at x >= 128 m) -> contiguous 2-leg Sea + Ground route.
    let beach_hm = heightmap_from_col_fn(65, 256.0, 20.0, Some(10.0), |x| {
        if x < 126.0 {
            0.0
        } else {
            10.5
        }
    });
    let beach_grid = Arc::new(NavGrid::build(&beach_hm, None, None, 4.0).expect("beach grid"));
    let beach_forb = empty_forbidden(&beach_grid);
    let beach_boat = run_search_mode(
        &beach_grid,
        &boat,
        &beach_forb,
        &[Source {
            at: Vec2::new(22.0, 126.0),
            radius_m: 0.0,
            start_s: boat.boarding_delay_s,
            weight: 1.0,
        }],
        600.0,
        false,
        DomainMode::Sea,
    );
    let beach_seeds =
        extract_shoreline_dismount_sources(&beach_grid, &beach_boat, &foot, &boat, &beach_forb);
    assert!(!beach_seeds.sources.is_empty());

    let beach_foot = run_search_mode(
        &beach_grid,
        &foot,
        &beach_forb,
        &beach_seeds.sources,
        600.0,
        false,
        DomainMode::Ground,
    );
    let route = route_boat_to_land(
        &beach_grid,
        &beach_boat,
        &beach_foot,
        &beach_seeds,
        &boat,
        &foot,
        None,
        &beach_forb,
        Vec2::new(210.0, 126.0),
    )
    .expect("valid shore must yield 2-leg Boat -> Foot route");
    assert_two_leg_boat_foot_contiguous(&route);
}

#[test]
fn mixed_amphibious_isolation_m2a2_vs_aavp7a1() {
    // Two shores (x < 96 and x > 160) separated by deep water (x = 96..=160).
    let hm = heightmap_from_col_fn(65, 256.0, 20.0, Some(10.0), |x| {
        if (96.0..=160.0).contains(&x) {
            0.0
        } else {
            12.0
        }
    });
    let grid = Arc::new(NavGrid::build(&hm, None, None, 4.0).expect("channel grid"));
    let forb = empty_forbidden(&grid);

    // Same team & MoverKind::ApcTracked: M2A2 (Ground, earlier start_s) vs AAVP-7A1 (Amphibious).
    let mut m2a2 = mover(MoverKind::ApcTracked);
    m2a2.water_mps = 0.0;
    let aavp = mover(MoverKind::ApcTracked);
    let origin = Vec2::new(34.0, 126.0);
    let shore_pt = Vec2::new(62.0, 126.0);
    let water_pt = Vec2::new(126.0, 126.0);
    let far_island_pt = Vec2::new(210.0, 126.0);

    let m2a2_field = run_search_mode(
        &grid,
        &m2a2,
        &forb,
        &[Source {
            at: origin,
            radius_m: 0.0,
            start_s: 10.0,
            weight: 1.0,
        }],
        600.0,
        false,
        DomainMode::Ground,
    );
    let aavp_field = run_search_mode(
        &grid,
        &aavp,
        &forb,
        &[Source {
            at: origin,
            radius_m: 0.0,
            start_s: 20.0,
            weight: 1.0,
        }],
        600.0,
        false,
        DomainMode::Amphibious,
    );

    assert_eq!(m2a2_field.time_at(water_pt), None);
    assert_eq!(m2a2_field.time_at(far_island_pt), None);
    assert_eq!(
        m2a2_field.route_to_with_mode(
            far_island_pt,
            &grid,
            &m2a2,
            &forb,
            None,
            DomainMode::Ground
        ),
        Err(RouteFailure::NoPath)
    );

    let mut merged = MergedField::empty(grid.dim(), grid.cell_m());
    merged.merge_slot(&m2a2_field, WinnerSlot::Ground(MoverKind::ApcTracked));
    merged.merge_slot(&aavp_field, WinnerSlot::Amphib(MoverKind::ApcTracked));

    // Origin shore won by faster Ground M2A2; water and far island won by Amphibious AAVP-7A1.
    assert_eq!(
        merged.winner_slot_at(shore_pt),
        WinnerSlot::Ground(MoverKind::ApcTracked)
    );
    assert_eq!(
        merged.winner_slot_at(water_pt),
        WinnerSlot::Amphib(MoverKind::ApcTracked)
    );
    assert_eq!(
        merged.winner_slot_at(far_island_pt),
        WinnerSlot::Amphib(MoverKind::ApcTracked)
    );
    assert_eq!(merged.winner_at(far_island_pt), Some(MoverKind::ApcTracked));

    let ground_route = m2a2_field
        .route_to_with_mode(shore_pt, &grid, &m2a2, &forb, None, DomainMode::Ground)
        .expect("M2A2 shore route");
    assert!(!ground_route.amphibious);

    let amphib_route = aavp_field
        .route_to_with_mode(
            far_island_pt,
            &grid,
            &aavp,
            &forb,
            None,
            DomainMode::Amphibious,
        )
        .expect("AAVP-7A1 cross-water route");
    assert!(amphib_route.amphibious);
}

#[test]
fn air_field_oob_exact_euclidean_dod_shadow_detour_lz_and_start_blocked() {
    let map_size = 512.0;
    let hm = flat_heightmap(2, map_size, None);
    let dsm = dsm_from_cells(512, &[(400, 400, 6.0)]);
    let grid = Arc::new(NavGrid::build(&hm, Some(&dsm), None, 8.0).expect("air grid"));
    let dim = grid.dim();
    let heli = mover(MoverKind::Heli); // air_mps = 50.0, disembark_s = 15.0
    let lz_mask = grid.compute_lz_mask(Some(&dsm), heli.lz_radius_m, heli.lz_max_grade_deg);

    // 1) OOB airbase exact Euclidean ETA (off-axis target, no octagonal grid inflation).
    let empty_forb = vec![false; dim * dim];
    let oob_src = Source {
        at: Vec2::new(-300.0, 100.0),
        radius_m: 0.0,
        start_s: heli.boarding_delay_s,
        weight: 1.0,
    };
    let air_oob = solve_air_field(&grid, &heli, &[oob_src], &empty_forb, &lz_mask, 300.0);
    let target = Vec2::new(308.0, 260.0); // cell center (38*8+4, 32*8+4)
    let oob_route = air_oob.route_to(target).expect("OOB Euclidean air route");
    let expected_eta =
        heli.boarding_delay_s + (target.x - oob_src.at.x).hypot(target.y - oob_src.at.y) / heli.air_mps + heli.disembark_s;
    assert!(
        (oob_route.eta_s - expected_eta).abs() <= 1e-3,
        "expected exact Euclidean ETA {expected_eta:.4}s, got {:.4}s",
        oob_route.eta_s
    );
    assert_eq!(oob_route.legs.len(), 1);
    assert_eq!(oob_route.legs[0].kind, RouteLegKind::Air);
    assert!(oob_route.transition.is_none());
    assert!(!oob_route.amphibious);

    // 2) Enemy forbidden DOD shadow detour: block central strip x=240..272, y=128..384.
    let mut forb = vec![false; dim * dim];
    for iy in 16..48usize {
        for ix in 30..34usize {
            forb[iy * dim + ix] = true;
        }
    }
    let in_src = Source {
        at: Vec2::new(100.0, 252.0),
        radius_m: 0.0,
        start_s: heli.boarding_delay_s,
        weight: 1.0,
    };
    let air_detour = solve_air_field(&grid, &heli, &[in_src], &forb, &lz_mask, 300.0);
    let shadow_goal = Vec2::new(340.0, 252.0);
    let shadow_cell = grid.world_to_cell(shadow_goal).unwrap();
    let shadow_idx = shadow_cell.1 * dim + shadow_cell.0;
    assert!(air_detour.blocked_shadow[shadow_idx]);
    let detour_route = air_detour
        .route_to(shadow_goal)
        .expect("AirField must detour around forbidden DOD shadow");
    let direct_eta = heli.boarding_delay_s
        + (shadow_goal.x - in_src.at.x).hypot(shadow_goal.y - in_src.at.y) / heli.air_mps
        + heli.disembark_s;
    assert!(detour_route.eta_s > direct_eta + 0.5);
    assert!(detour_route.polyline.len() >= 3);
    for p in &detour_route.polyline {
        if let Some((ix, iy)) = grid.world_to_cell(*p) {
            assert!(!forb[iy * dim + ix], "detour vertex {p:?} inside forbidden");
        }
    }

    // 3) !lz_clear cell (near DSM obstacle at (400, 400)) returns GoalBlocked.
    let bad_lz = Vec2::new(404.0, 404.0);
    let bad_cell = grid.world_to_cell(bad_lz).unwrap();
    assert!(!lz_mask[bad_cell.1 * dim + bad_cell.0]);
    assert_eq!(air_detour.route_to(bad_lz), Err(RouteFailure::GoalBlocked));
    assert_eq!(
        air_detour.route_to(Vec2::new(map_size + 5.0, 100.0)),
        Err(RouteFailure::OutOfBounds)
    );

    // 4) All sources inside forbidden returns StartBlocked; empty sources returns NoPath.
    let blocked_src = Source {
        at: Vec2::new(252.0, 252.0), // inside forbidden strip
        radius_m: 0.0,
        start_s: heli.boarding_delay_s,
        weight: 1.0,
    };
    let air_blocked = solve_air_field(&grid, &heli, &[blocked_src], &forb, &lz_mask, 300.0);
    assert!(air_blocked.all_starts_blocked);
    assert_eq!(
        air_blocked.route_to(Vec2::new(100.0, 100.0)),
        Err(RouteFailure::StartBlocked)
    );

    let air_empty = solve_air_field(&grid, &heli, &[], &forb, &lz_mask, 300.0);
    assert_eq!(
        air_empty.route_to(Vec2::new(100.0, 100.0)),
        Err(RouteFailure::NoPath)
    );
}

#[test]
fn phase2_negative_invalid_inputs_and_slice_mismatches_fail_closed() {
    // 1) Non-finite water_level sanitized to None cleanly.
    for bad_wl in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let hm = flat_heightmap(2, 128.0, Some(bad_wl));
        let grid = NavGrid::build(&hm, None, None, 4.0).expect("sanitized NavGrid");
        assert_eq!(grid.water_level, None);
        assert!(grid.water_depth_m.iter().all(|&d| d == 0.0));
        assert!(!grid.is_navigable_water(0, 0.0, 0.0));
    }

    // 2) compute_lz_mask rejects non-finite / non-positive arguments.
    let dry_hm = flat_heightmap(2, 128.0, None);
    let grid = Arc::new(NavGrid::build(&dry_hm, None, None, 8.0).expect("grid"));
    let dim = grid.dim();
    let n = dim * dim;
    for (r, deg) in [
        (0.0, 12.0),
        (-5.0, 12.0),
        (f64::NAN, 12.0),
        (f64::INFINITY, 12.0),
        (10.0, 0.0),
        (10.0, -1.0),
        (10.0, f64::NAN),
        (10.0, f64::INFINITY),
        (10.0, 90.0),
    ] {
        assert!(
            grid.compute_lz_mask(None, r, deg).iter().all(|&v| !v),
            "compute_lz_mask({r}, {deg}) must return all false"
        );
    }

    let water_hm = flat_heightmap(2, 128.0, Some(10.0));
    let water_grid = Arc::new(NavGrid::build(&water_hm, None, None, 8.0).expect("water grid"));
    let water_n = water_grid.dim() * water_grid.dim();
    let forb = Arc::new(vec![false; water_n]);
    let bad_forb = Arc::new(vec![false; water_n - 1]);
    let boat = mover(MoverKind::Boat);
    let foot = mover(MoverKind::Foot);
    let heli = mover(MoverKind::Heli);

    // 3) FieldSearch::new_with_mode rejects mismatched forbidden and fails closed on bad water_mps.
    for mode in [DomainMode::Ground, DomainMode::Sea, DomainMode::Amphibious] {
        assert!(matches!(
            FieldSearch::new_with_mode(
                Arc::clone(&water_grid),
                boat.clone(),
                Arc::clone(&bad_forb),
                &[],
                100.0,
                false,
                mode
            ),
            Err(RoutingError::DimensionMismatch)
        ));
    }
    for bad_wmps in [f64::NAN, 0.0, -3.0] {
        let mut bad_boat = boat.clone();
        bad_boat.water_mps = bad_wmps;
        let sea_field = run_search_mode(
            &water_grid,
            &bad_boat,
            &forb,
            &[src(20.0, 20.0)],
            100.0,
            false,
            DomainMode::Sea,
        );
        assert_eq!(sea_field.seeded_sources, 0);

        let mut bad_apc = mover(MoverKind::ApcTracked);
        bad_apc.water_mps = bad_wmps;
        let amphib_field = run_search_mode(
            &water_grid,
            &bad_apc,
            &forb,
            &[src(20.0, 20.0)],
            100.0,
            false,
            DomainMode::Amphibious,
        );
        assert_eq!(amphib_field.seeded_sources, 0);

        // extract_shoreline_dismount_sources with invalid water_mps fails closed.
        let valid_sea = run_search_mode(
            &water_grid,
            &boat,
            &forb,
            &[src(20.0, 20.0)],
            100.0,
            false,
            DomainMode::Sea,
        );
        let seeds =
            extract_shoreline_dismount_sources(&water_grid, &valid_sea, &foot, &bad_boat, &forb);
        assert!(seeds.sources.is_empty());
    }

    // 4) Mismatched forbidden / boat_field.dim / ShorelineSeeds / OOB indices fail closed.
    let valid_sea = run_search_mode(
        &water_grid,
        &boat,
        &forb,
        &[src(20.0, 20.0)],
        100.0,
        false,
        DomainMode::Sea,
    );
    assert!(extract_shoreline_dismount_sources(&water_grid, &valid_sea, &foot, &boat, &bad_forb)
        .sources
        .is_empty());

    let fine_grid = Arc::new(NavGrid::build(&water_hm, None, None, 4.0).expect("4m grid"));
    let fine_forb = Arc::new(vec![false; fine_grid.dim() * fine_grid.dim()]);
    let fine_sea = run_search_mode(
        &fine_grid,
        &boat,
        &fine_forb,
        &[src(20.0, 20.0)],
        100.0,
        false,
        DomainMode::Sea,
    );
    assert!(extract_shoreline_dismount_sources(&water_grid, &fine_sea, &foot, &boat, &forb)
        .sources
        .is_empty());

    // route_boat_to_land on a sloped shore: mismatched slices and OOB indices.
    let shore_hm = heightmap_from_col_fn(33, 128.0, 20.0, Some(10.0), |x| {
        if x < 64.0 {
            0.0
        } else {
            11.0
        }
    });
    let shore_grid = Arc::new(NavGrid::build(&shore_hm, None, None, 4.0).expect("shore grid"));
    let shore_n = shore_grid.dim() * shore_grid.dim();
    let shore_forb = Arc::new(vec![false; shore_n]);
    let shore_boat = run_search_mode(
        &shore_grid,
        &boat,
        &shore_forb,
        &[src(18.0, 62.0)],
        300.0,
        false,
        DomainMode::Sea,
    );
    let shoreline =
        extract_shoreline_dismount_sources(&shore_grid, &shore_boat, &foot, &boat, &shore_forb);
    assert!(!shoreline.sources.is_empty());
    let shore_foot = run_search_mode(
        &shore_grid,
        &foot,
        &shore_forb,
        &shoreline.sources,
        300.0,
        false,
        DomainMode::Ground,
    );
    let shore_goal = Vec2::new(110.0, 62.0);

    // Mismatched forbidden.len()
    assert_eq!(
        route_boat_to_land(
            &shore_grid,
            &shore_boat,
            &shore_foot,
            &shoreline,
            &boat,
            &foot,
            None,
            &vec![false; shore_n - 1],
            shore_goal,
        ),
        Err(RouteFailure::NoPath)
    );
    // Mismatched boat_field.dim / foot_field.dim
    assert_eq!(
        route_boat_to_land(
            &shore_grid,
            &valid_sea,
            &shore_foot,
            &shoreline,
            &boat,
            &foot,
            None,
            &shore_forb,
            shore_goal,
        ),
        Err(RouteFailure::NoPath)
    );
    assert_eq!(
        route_boat_to_land(
            &shore_grid,
            &shore_boat,
            &valid_sea,
            &shoreline,
            &boat,
            &foot,
            None,
            &shore_forb,
            shore_goal,
        ),
        Err(RouteFailure::NoPath)
    );
    // Empty / truncated ShorelineSeeds
    assert_eq!(
        route_boat_to_land(
            &shore_grid,
            &shore_boat,
            &shore_foot,
            &ShorelineSeeds::default(),
            &boat,
            &foot,
            None,
            &shore_forb,
            shore_goal,
        ),
        Err(RouteFailure::NoPath)
    );
    let mut trunc_cells = shoreline.clone();
    trunc_cells.boat_water_cells.clear();
    assert_eq!(
        route_boat_to_land(
            &shore_grid,
            &shore_boat,
            &shore_foot,
            &trunc_cells,
            &boat,
            &foot,
            None,
            &shore_forb,
            shore_goal,
        ),
        Err(RouteFailure::NoPath)
    );
    // OOB boat_water_cell and OOB wade_chain index
    let mut oob_water_cell = shoreline.clone();
    oob_water_cell.boat_water_cells.fill(shore_n);
    assert_eq!(
        route_boat_to_land(
            &shore_grid,
            &shore_boat,
            &shore_foot,
            &oob_water_cell,
            &boat,
            &foot,
            None,
            &shore_forb,
            shore_goal,
        ),
        Err(RouteFailure::NoPath)
    );
    let mut oob_wade = shoreline.clone();
    for chain in &mut oob_wade.wade_chains {
        chain.push(shore_n + 3);
    }
    assert_eq!(
        route_boat_to_land(
            &shore_grid,
            &shore_boat,
            &shore_foot,
            &oob_wade,
            &boat,
            &foot,
            None,
            &shore_forb,
            shore_goal,
        ),
        Err(RouteFailure::NoPath)
    );

    // 5) solve_air_field rejects mismatched slices and non-finite / <= 0 air_mps.
    let lz_ok = vec![true; n];
    let air_forb = vec![false; n];
    let air_src = [src(20.0, 20.0)];
    let bad_air_forb = solve_air_field(&grid, &heli, &air_src, &vec![false; n - 1], &lz_ok, 300.0);
    assert!(bad_air_forb.sources.is_empty());
    assert_eq!(bad_air_forb.route_to(Vec2::new(60.0, 60.0)), Err(RouteFailure::NoPath));

    let bad_air_lz = solve_air_field(&grid, &heli, &air_src, &air_forb, &vec![true; n - 1], 300.0);
    assert!(bad_air_lz.sources.is_empty());
    assert_eq!(bad_air_lz.route_to(Vec2::new(60.0, 60.0)), Err(RouteFailure::NoPath));

    for bad_amps in [f64::NAN, 0.0, -10.0, f64::INFINITY] {
        let mut bad_heli = heli.clone();
        bad_heli.air_mps = bad_amps;
        let bad_air = solve_air_field(&grid, &bad_heli, &air_src, &air_forb, &lz_ok, 300.0);
        assert!(bad_air.sources.is_empty());
        assert_eq!(bad_air.route_to(Vec2::new(60.0, 60.0)), Err(RouteFailure::NoPath));
    }
}

fn test_air_profile(
    template: &str,
    label: &str,
    cruise_mps: f64,
    accel_mps2: f64,
    decel_mps2: f64,
    climb_mps: f64,
) -> AirFlightProfile {
    AirFlightProfile {
        template: Some(template.to_owned()),
        label: Some(label.to_owned()),
        cruise_mps,
        accel_mps2,
        decel_mps2,
        climb_mps,
        spool_s: 0.0,
        disembark_s: 15.0,
    }
}

#[test]
fn flight_time_1d_triangular_trapezoidal_monotonic_and_legacy_infinity() {
    assert_eq!(flight_time_1d(0.0, 60.0, 10.0, 15.0), 0.0);
    assert_eq!(flight_time_1d(-25.0, 60.0, 10.0, 15.0), 0.0);

    // v = 60, a = 10, d = 15 => d_accel = 180, d_decel = 120 => threshold = 300 m.
    let tri_d = 150.0_f64;
    let v_peak = (2.0 * tri_d * 10.0 * 15.0 / (10.0 + 15.0)).sqrt();
    let expected_tri = v_peak / 10.0 + v_peak / 15.0;
    assert!((flight_time_1d(tri_d, 60.0, 10.0, 15.0) - expected_tri).abs() < 1e-12);

    let boundary = flight_time_1d(300.0, 60.0, 10.0, 15.0);
    assert!((boundary - (60.0 / 10.0 + 60.0 / 15.0)).abs() < 1e-12);

    let trap = flight_time_1d(900.0, 60.0, 10.0, 15.0);
    let expected_trap = 6.0 + (900.0 - 300.0) / 60.0 + 4.0;
    assert!((trap - expected_trap).abs() < 1e-12);

    // Legacy constant-speed guard: INFINITY accel/decel must not yield NaN.
    let legacy = flight_time_1d(500.0, 50.0, f64::INFINITY, f64::INFINITY);
    assert_eq!(legacy, 10.0);

    let mut prev = 0.0;
    for d in (10..=2000).step_by(10) {
        let t = flight_time_1d(d as f64, 60.0, 10.0, 15.0);
        assert!(t.is_finite() && t > prev, "non-monotonic at d={d}: {t} <= {prev}");
        prev = t;
    }
}

#[test]
fn air_climb_s_on_sloped_terrain_and_oob_spawn_clamp() {
    let map_size = 512.0;
    // Ramp rising steadily Eastwards: 0 m at x=0 -> 100 m at x=512.
    let hm = ramp_heightmap(65, map_size, 100.0, 100.0 / 512.0);
    let grid = NavGrid::build(&hm, None, None, 8.0).expect("ramp grid");
    let dim = grid.dim();
    let forb = vec![false; dim * dim];
    let lz_mask = vec![true; dim * dim];

    let west_oob = Vec2::new(-200.0, 256.0);
    let east_oob = Vec2::new(700.0, 256.0);
    assert!(
        (grid.elev_at_clamped(west_oob) - f64::from(grid.elev_at_cell(32 * dim))).abs() < 1e-6
    );
    assert!(
        (grid.elev_at_clamped(east_oob) - f64::from(grid.elev_at_cell(32 * dim + (dim - 1))))
            .abs()
            < 1e-6
    );

    let prof = test_air_profile("climber", "Climber", 50.0, 10.0, 10.0, 10.0);
    let air_up = solve_air_field_per_source(
        &grid,
        &[AirSource {
            source: Source {
                at: west_oob,
                radius_m: 0.0,
                start_s: 0.0,
                weight: 1.0,
            },
            profile: prof.clone(),
        }],
        &forb,
        &lz_mask,
        600.0,
    );
    let goal = Vec2::new(404.0, 260.0); // cell center (50*8+4, 32*8+4)
    let (gx, gy) = grid.world_to_cell(goal).unwrap();
    let target_elev = f64::from(grid.elev_at_cell(gy * dim + gx));
    let start_elev = grid.elev_at_clamped(west_oob);
    let dist = (goal.x - west_oob.x).hypot(goal.y - west_oob.y);
    let expected_up =
        air_flight_time_s(dist, start_elev, target_elev, &prof) + prof.disembark_s;
    let route_up = air_up.route_to(goal).expect("uphill air route");
    assert!(
        (route_up.eta_s - expected_up).abs() < 1e-3,
        "expected climb-penalized ETA {expected_up:.3}, got {:.3}",
        route_up.eta_s
    );
    assert!(target_elev > start_elev + 50.0);

    // Downhill from high east OOB adds 0.0 s climb penalty.
    let air_down = solve_air_field_per_source(
        &grid,
        &[AirSource {
            source: Source {
                at: east_oob,
                radius_m: 0.0,
                start_s: 0.0,
                weight: 1.0,
            },
            profile: prof.clone(),
        }],
        &forb,
        &lz_mask,
        600.0,
    );
    let low_goal = Vec2::new(100.0, 260.0);
    let (lx, ly) = grid.world_to_cell(low_goal).unwrap();
    let low_elev = f64::from(grid.elev_at_cell(ly * dim + lx));
    let high_start_elev = grid.elev_at_clamped(east_oob);
    assert!(high_start_elev > low_elev + 50.0);
    let dist_down = (low_goal.x - east_oob.x).hypot(low_goal.y - east_oob.y);
    let expected_down =
        flight_time_1d(dist_down, prof.cruise_mps, prof.accel_mps2, prof.decel_mps2)
            + prof.disembark_s;
    let route_down = air_down.route_to(low_goal).expect("downhill air route");
    assert!((route_down.eta_s - expected_down).abs() < 1e-3);
}

#[test]
fn per_source_pass2_dod_corner_race_preserves_shadow_parent_chains() {
    // 64x64 grid (512 m, 8 m cells) with an impenetrable vertical DOD wall at ix=30..34, iy=12..64.
    // Corner opening is at iy=11 (y = 92 m).
    let map_size = 512.0;
    let hm = flat_heightmap(2, map_size, None);
    let grid = NavGrid::build(&hm, None, None, 8.0).expect("flat grid");
    let dim = grid.dim();
    let mut forb = vec![false; dim * dim];
    for iy in 12..dim {
        for ix in 30..34 {
            forb[iy * dim + ix] = true;
        }
    }
    let lz_mask = vec![true; dim * dim];

    // src_0: slow (20 m/s), early (start_s = 0), near the corner (x=196, y=92).
    // src_1: fast (80 m/s), delayed (start_s = 8), slightly west (x=140, y=92).
    // At the corner (x=284, y=92): src_0 wins easily (~4.4 s + 15 + decel vs src_1's 8 s delay).
    // Downstream deep in the DOD shadow at (x=460, y=380): src_1 overtakes src_0 cleanly!
    let slow_prof = test_air_profile("slow_heli", "Slow", 20.0, 20.0, 20.0, 20.0);
    let fast_prof = test_air_profile("fast_heli", "Fast", 80.0, 20.0, 20.0, 20.0);
    let slow_src = AirSource {
        source: Source {
            at: Vec2::new(196.0, 92.0),
            radius_m: 0.0,
            start_s: 0.0,
            weight: 1.0,
        },
        profile: slow_prof,
    };
    let fast_src = AirSource {
        source: Source {
            at: Vec2::new(140.0, 92.0),
            radius_m: 0.0,
            start_s: 8.0,
            weight: 1.0,
        },
        profile: fast_prof,
    };

    let air = solve_air_field_per_source(
        &grid,
        &[slow_src, fast_src],
        &forb,
        &lz_mask,
        600.0,
    );

    let corner_goal = Vec2::new(284.0, 92.0);
    let corner_route = air.route_to(corner_goal).expect("corner route");
    assert_eq!(corner_route.source_index, Some(0));
    assert_eq!(corner_route.airframe_label.as_deref(), Some("Slow"));

    let shadow_goal = Vec2::new(460.0, 380.0);
    let (sx, sy) = grid.world_to_cell(shadow_goal).unwrap();
    assert!(air.blocked_shadow[sy * dim + sx]);
    let shadow_route = air.route_to(shadow_goal).expect("downstream shadow route");
    assert_eq!(shadow_route.source_index, Some(1));
    assert_eq!(shadow_route.airframe_label.as_deref(), Some("Fast"));
    assert!(shadow_route.polyline.len() >= 3);
    assert!(
        (shadow_route.polyline[0].x - 140.0).abs() < 1e-6
            && (shadow_route.polyline[0].y - 92.0).abs() < 1e-6,
        "fast route must originate at fast_src without splicing onto slow_src: {:?}",
        shadow_route.polyline[0]
    );
    for p in &shadow_route.polyline {
        if let Some((ix, iy)) = grid.world_to_cell(*p) {
            assert!(!forb[iy * dim + ix], "detour vertex {p:?} entered forbidden");
        }
    }
}

#[test]
fn per_source_short_range_dod_detour_same_cell_dedup_and_blocked_shadow() {
    let map_size = 512.0;
    let hm = flat_heightmap(2, map_size, None);
    let grid = NavGrid::build(&hm, None, None, 8.0).expect("flat grid");
    let dim = grid.dim();
    let lz_mask = vec![true; dim * dim];

    // 1) No forbidden cells: out-of-horizon cells must NEVER set blocked_shadow = true.
    let empty_forb = vec![false; dim * dim];
    let short_prof = test_air_profile("short_heli", "Short", 50.0, 5.0, 5.0, 10.0);
    let short_air = solve_air_field_per_source(
        &grid,
        &[AirSource {
            source: Source {
                at: Vec2::new(60.0, 60.0),
                radius_m: 0.0,
                start_s: 0.0,
                weight: 1.0,
            },
            profile: short_prof.clone(),
        }],
        &empty_forb,
        &lz_mask,
        20.0, // max_dist_m = (20 - 15) * 50 = 250 m -> far corner (500, 500) out of horizon
    );
    assert!(
        short_air.blocked_shadow.iter().all(|&b| !b),
        "blocked_shadow must be all false when no forbidden cells exist"
    );

    // 2) Short-range DOD detour entirely within d_accel + d_decel (triangular regime).
    // v = 50, a = 5, d = 5 => d_accel + d_decel = 250 + 250 = 500 m.
    let mut forb = vec![false; dim * dim];
    for iy in 6..10usize {
        forb[iy * dim + 10] = true; // x=80..88, y=48..80
    }
    let tri_src = AirSource {
        source: Source {
            at: Vec2::new(60.0, 60.0),
            radius_m: 0.0,
            start_s: 0.0,
            weight: 1.0,
        },
        profile: short_prof,
    };
    let tri_air = solve_air_field_per_source(&grid, &[tri_src], &forb, &lz_mask, 300.0);
    for (idx, &is_forb) in forb.iter().enumerate() {
        if is_forb {
            assert!(!tri_air.blocked_shadow[idx], "forbidden cell must not be blocked_shadow");
        }
    }
    let behind_bar = Vec2::new(100.0, 60.0);
    let tri_route = tri_air.route_to(behind_bar).expect("short-range DOD detour");
    assert!(tri_route.distance_m < 500.0);
    let expected_tri_eta = flight_time_1d(tri_route.distance_m, 50.0, 5.0, 5.0) + 15.0;
    assert!(
        (tri_route.eta_s - expected_tri_eta).abs() < 0.25,
        "expected triangular ETA ~{expected_tri_eta:.3}, got {:.3}",
        tri_route.eta_s
    );

    // 3) Same-cell multi-airframe dedup: different templates on same cell are BOTH kept;
    // duplicate identical template+profile on same cell keeps earliest start_s.
    let p_slow = test_air_profile("tpl_slow", "Slow", 30.0, 5.0, 5.0, 10.0);
    let p_fast = test_air_profile("tpl_fast", "Fast", 80.0, 10.0, 10.0, 15.0);
    let s1_slow_early = AirSource {
        source: Source {
            at: Vec2::new(60.0, 60.0),
            radius_m: 0.0,
            start_s: 5.0,
            weight: 1.0,
        },
        profile: p_slow.clone(),
    };
    let s2_slow_late = AirSource {
        source: Source {
            at: Vec2::new(60.0, 60.0),
            radius_m: 0.0,
            start_s: 40.0,
            weight: 1.0,
        },
        profile: p_slow,
    };
    let s3_fast = AirSource {
        source: Source {
            at: Vec2::new(60.0, 60.0),
            radius_m: 0.0,
            start_s: 10.0,
            weight: 1.0,
        },
        profile: p_fast,
    };
    let dedup_air = solve_air_field_per_source(
        &grid,
        &[s1_slow_early, s2_slow_late, s3_fast],
        &empty_forb,
        &lz_mask,
        300.0,
    );
    assert_eq!(dedup_air.sources.len(), 2);
    assert_eq!(dedup_air.sources[0].start_s, 5.0);
    assert_eq!(dedup_air.sources[1].start_s, 10.0);
    assert_eq!(
        dedup_air.source_labels,
        vec![Some("Slow".to_owned()), Some("Fast".to_owned())]
    );
}
