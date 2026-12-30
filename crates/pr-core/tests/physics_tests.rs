//! Physics, grid, data and terrain tests. Reference numbers come from the
//! game's own files (see docs/GAME_DATA.md), not from this crate.

use std::time::Instant;

use pr_core::{
    bf2_to_map, check_direct_los_with_dsm, check_near_obstacle, grid_to_xy, parse_grid_ref,
    point_in_polygon, pr_grid_offset, pr_grid_scale, range_envelope, sight_setting, signed_area2,
    solve_firing_solution, solve_with_terrain, solve_with_terrain_and_dsm, triangulate_polygon,
    xy_to_grid, ArcMode, CollisionKind, DsmGrid, DsmTile, GridRef, Heightmap, MapCatalog,
    NearObstacle, SolutionError, SolveOptions, Trajectory, Vec2, Vec3, WeaponProfile,
    WeaponsConfig, DSM_TILE_CELLS, DSM_TILE_DIM, GRID_COLUMNS, PR_GAME_GRAVITY,
};

const MILS_PER_RADIAN: f64 = 6400.0 / std::f64::consts::TAU;

/// (range m, target height m, mils) from `common_server.zip tr_scripts/m252`.
const M252_TABLE: [(f64, f64, f64); 40] = [
    (80.0, -200.0, 1575.0), (80.0, 0.0, 1574.0), (80.0, 100.0, 1573.0), (200.0, -50.0, 1534.0),
    (200.0, 0.0, 1533.0), (200.0, 100.0, 1530.0), (300.0, -200.0, 1505.0), (300.0, 0.0, 1498.0),
    (300.0, 30.0, 1497.0), (450.0, -50.0, 1448.0), (450.0, 0.0, 1446.0), (450.0, 100.0, 1440.0),
    (600.0, -200.0, 1405.0), (600.0, 0.0, 1391.0), (600.0, 30.0, 1389.0), (750.0, -50.0, 1339.0),
    (750.0, 0.0, 1334.0), (750.0, 100.0, 1323.0), (900.0, -200.0, 1297.0), (900.0, 0.0, 1273.0),
    (900.0, 30.0, 1269.0), (1000.0, -50.0, 1238.0), (1000.0, 0.0, 1229.0), (1000.0, 100.0, 1210.0),
    (1100.0, -200.0, 1217.0), (1100.0, 0.0, 1182.0), (1100.0, 30.0, 1175.0), (1200.0, -50.0, 1142.0),
    (1200.0, 0.0, 1129.0), (1200.0, 100.0, 1095.0), (1300.0, -200.0, 1125.0), (1300.0, 0.0, 1067.0),
    (1300.0, 30.0, 1054.0), (1300.0, 100.0, 1016.0), (1400.0, -50.0, 1016.0), (1400.0, 0.0, 988.0),
    (1400.0, 30.0, 966.0), (1490.0, -200.0, 1014.0), (1490.0, -50.0, 930.0), (1490.0, 0.0, 860.0),
];

/// (sight setting m, barrel pitch deg) from the game's M79 aiming animations.
const M79_SIGHT: [(f64, f64); 13] = [
    (50.0, 2.259), (100.0, 4.579), (125.0, 5.808), (150.0, 7.178), (175.0, 8.580),
    (200.0, 10.120), (225.0, 11.740), (250.0, 13.538), (275.0, 15.487), (300.0, 17.717),
    (325.0, 20.260), (350.0, 23.398), (375.0, 27.648),
];

fn armory() -> WeaponsConfig {
    WeaponsConfig::load_default().expect("data/weapons.toml")
}

fn weapon(id: &str) -> WeaponProfile {
    armory().by_id(id).unwrap_or_else(|| panic!("{id} missing")).clone()
}

fn options(arc: ArcMode) -> SolveOptions {
    SolveOptions {
        arc,
        ..Default::default()
    }
}

#[test]
fn bundled_data_is_consistent() {
    let armory = armory();
    let catalog = MapCatalog::load_default().expect("data/maps.toml");
    assert_eq!(armory.gravity, PR_GAME_GRAVITY);
    for id in ["mortar_m252", "rocket_technical_ub_32_57_mm", "bmp_2m_ag_30", "hmmwv_mk_19", "gl_m79"] {
        assert!(armory.by_id(id).is_some(), "{id} missing");
    }
    for weapon in &armory.weapons {
        assert!(!weapon.id.contains("smoke"), "{} fires no explosive", weapon.id);
        assert!(!weapon.factions.is_empty(), "{} belongs to nobody", weapon.id);
        for faction in &weapon.factions {
            assert!(armory.factions.contains_key(faction), "{}: {faction}", weapon.id);
        }
    }
    // Owners are paired per game-mode layer: technicals are not a US or IDF asset.
    let technical = weapon("rocket_technical_ub_32_57_mm");
    assert!(!technical.factions.iter().any(|f| f == "us" || f == "idf"));
    for (name, map) in &catalog.maps {
        assert!(map.size > 0.0 && map.resolution > 1, "{name}");
        for faction in &map.factions {
            assert!(
                armory.factions.contains_key(faction),
                "{name} lists unknown faction {faction}"
            );
        }
        for id in &map.vehicle_weapons {
            assert!(armory.by_id(id).is_some(), "{name} lists unknown weapon {id}");
        }
    }
    assert_eq!(catalog.get("fallujah_west").unwrap().size, 1024.0);
    assert_eq!(catalog.get("kashan_desert").unwrap().size, 4096.0);
    assert_eq!(catalog.get("muttrah_city_2").unwrap().water_level, Some(26.8));
}

#[test]
fn mortar_angles_match_the_games_own_firing_table() {
    let trajectory = weapon("mortar_m252").trajectory(PR_GAME_GRAVITY);
    for (range, height, table_mils) in M252_TABLE {
        let angle = trajectory.angle_to(range, height, ArcMode::High).expect("in range");
        // The game's table sits about 0.9 mil above the exact angle.
        let difference = table_mils - angle * MILS_PER_RADIAN;
        assert!((0.3..=1.5).contains(&difference), "{range} m / {height} m: {difference:.2} mil");
    }
}

#[test]
fn drag_matches_the_m79_range_sight() {
    let trajectory = weapon("gl_m79").trajectory(PR_GAME_GRAVITY);
    let mut squared = 0.0;
    for (range, sight_deg) in M79_SIGHT {
        let angle = trajectory.angle_to(range, 0.0, ArcMode::Low).unwrap().to_degrees();
        // The art is loosest at 50 m (0.08 degrees); everything else is within 0.04.
        assert!((angle - sight_deg).abs() < 0.09, "{range} m: {angle:.3} vs {sight_deg}");
        squared += (angle - sight_deg).powi(2);
    }
    let rms = (squared / M79_SIGHT.len() as f64).sqrt();
    assert!(rms < 0.03, "rms {rms:.4} degrees");
}

#[test]
fn drag_law_also_matches_the_rpg7_sight() {
    // A second projectile (different drag and mass), so the law is not fitted to one gun.
    let pg7v = Trajectory {
        velocity: 255.0,
        gravity: PR_GAME_GRAVITY * 0.6667,
        drag: 3.75 / 32.0,
        motor: None,
    };
    for (range, sight_deg) in [(200.0, 0.89), (300.0, 1.4), (400.0, 1.96), (500.0, 2.58)] {
        let angle = pg7v.angle_to(range, 0.0, ArcMode::Low).unwrap().to_degrees();
        assert!((angle - sight_deg).abs() < 0.05, "{range} m: {angle:.3} vs {sight_deg}");
    }
}

/// Midpoint integration of `dv/dt = -k v - g`, independent of the closed form.
fn integrate_to(t: &Trajectory, angle: f64, distance: f64) -> (f64, f64) {
    const DT: f64 = 1e-4;
    let (mut x, mut y, mut time) = (0.0, 0.0, 0.0);
    let (mut vx, mut vy) = (t.velocity * angle.cos(), t.velocity * angle.sin());
    loop {
        let mid_vx = vx - 0.5 * DT * t.drag * vx;
        let mid_vy = vy - 0.5 * DT * (t.drag * vy + t.gravity);
        let (next_x, next_y) = (x + DT * mid_vx, y + DT * mid_vy);
        if next_x >= distance {
            let part = (distance - x) / (next_x - x);
            return (y + part * (next_y - y), time + part * DT);
        }
        vx -= DT * t.drag * mid_vx;
        vy -= DT * (t.drag * mid_vy + t.gravity);
        (x, y, time) = (next_x, next_y, time + DT);
        assert!(time < 120.0, "shell never got there");
    }
}

#[test]
fn closed_form_drag_agrees_with_numerical_integration() {
    let trajectory = weapon("bmp_2m_ag_30").trajectory(PR_GAME_GRAVITY);
    for (distance, height, arc) in [
        (300.0, 0.0, ArcMode::Low),
        (600.0, 25.0, ArcMode::Low),
        (500.0, -40.0, ArcMode::High),
    ] {
        let angle = trajectory.angle_to(distance, height, arc).unwrap();
        let (reached, seconds) = integrate_to(&trajectory, angle, distance);
        assert!((reached - height).abs() < 0.05, "{distance} m: arrived at {reached:.3}");
        assert!((seconds - trajectory.time_to(angle, distance)).abs() < 0.01);
    }
}

#[test]
fn grid_origin_is_one_keypad_in_from_the_top_left() {
    // Measured on the game's 1, 2 and 4 km minimaps: first grid line at 50 px of 2048.
    assert_eq!(pr_grid_offset(2048.0), 50.0);
    assert_eq!(pr_grid_scale(2048.0), 150.0);
    let first = grid_to_xy(parse_grid_ref("A1-7").unwrap(), 2048.0).unwrap();
    assert!((first.x - 75.0).abs() < 1e-9 && (first.y - 75.0).abs() < 1e-9);
    assert_eq!(xy_to_grid(50.0, 50.0, 2048.0).unwrap().to_string(), "A1-7");
    for (x, y) in [(25.0, 500.0), (500.0, 25.0), (2010.0, 500.0), (500.0, 2010.0)] {
        assert!(
            matches!(xy_to_grid(x, y, 2048.0), Err(SolutionError::InvalidCoordinate(_))),
            "({x}, {y}) is in the unlabelled margin"
        );
    }
    for column in GRID_COLUMNS {
        for row in 1..=13 {
            for keypad in 1..=9 {
                let reference = GridRef::new(column, row, keypad).unwrap();
                let at = grid_to_xy(reference, 2048.0).unwrap();
                assert_eq!(xy_to_grid(at.x, at.y, 2048.0).unwrap(), reference);
            }
        }
    }
}

#[test]
fn sub_keypads_narrow_a_reference() {
    let coarse = grid_to_xy(parse_grid_ref("D6-7").unwrap(), 4096.0).unwrap();
    let fine = grid_to_xy(parse_grid_ref("D6-7-3").unwrap(), 4096.0).unwrap();
    // On a 4 km map a keypad is 100 m; its sub-keypad 3 is a third south-east of centre.
    assert!((fine.x - coarse.x - 100.0 / 3.0).abs() < 1e-9);
    assert!((fine.y - coarse.y - 100.0 / 3.0).abs() < 1e-9);
    assert_eq!(parse_grid_ref("Delta 6-7-3").unwrap().to_string(), "D6-7-3");
    assert_eq!(parse_grid_ref("d6 kp7 3").unwrap().to_string(), "D6-7-3");
    for bad in ["D6-7-0", "D6-7-33", "D6-73"] {
        assert!(parse_grid_ref(bad).is_err(), "{bad}");
    }
}

#[test]
fn water_surface_is_the_ground_where_terrain_is_below_it() {
    let flat = Heightmap::new(2, 100.0, 100.0, vec![0; 4]).unwrap();
    assert_eq!(flat.elevation_at(50.0, 50.0), 0.0);
    assert_eq!(flat.with_water_level(Some(26.8)).elevation_at(50.0, 50.0), 26.8);
}

#[test]
fn vehicle_slope_changes_what_the_mount_can_reach() {
    let technical = weapon("rocket_technical_ub_32_57_mm");
    let launcher = Vec3::new(100.0, 100.0, 20.0);
    let target = Vec3::new(1050.0, 100.0, 20.0);
    let at_pitch = |pitch| {
        solve_firing_solution(
            &technical,
            launcher,
            target,
            SolveOptions {
                chassis_pitch_deg: pitch,
                ..options(ArcMode::Low)
            },
        )
    };
    // 950 m needs about 34 degrees; the pod stops at 30.
    assert!(matches!(at_pitch(0.0), Err(SolutionError::AngleTooHigh { .. })));
    let sloped = at_pitch(12.0).expect("nose up by 12 degrees");
    assert!(sloped.elevation_degrees > 30.0 && sloped.sight_elevation_degrees <= 30.0);
    assert!((sloped.elevation_degrees - sloped.sight_elevation_degrees - 12.0).abs() < 1e-9);
    assert!(sloped.dispersion.semi_major_m > 20.0);

    // The pod cannot depress below 3 degrees.
    let downhill = solve_firing_solution(
        &technical,
        Vec3::new(100.0, 100.0, 80.0),
        Vec3::new(220.0, 100.0, 20.0),
        options(ArcMode::Low),
    );
    assert!(matches!(downhill, Err(SolutionError::AngleTooLow { .. })), "{downhill:?}");
}

#[test]
fn a_ridge_blocks_the_low_arc_and_the_high_arc_clears_it() {
    // 400 m square, 10 m plain, 70 m wall from x = 190 to 210.
    let (side, size, scale) = (101usize, 400.0, 200.0);
    let data = (0..side * side)
        .map(|i| {
            let x = (i % side) as f64 / (side - 1) as f64 * size;
            let metres: f64 = if (x - 200.0).abs() <= 10.0 { 70.0 } else { 10.0 };
            (metres / scale * 65535.0).round() as u16
        })
        .collect();
    let terrain = Heightmap::new(side, size, scale, data).unwrap();
    let m79 = weapon("gl_m79");
    let at = |x: f64| Vec3::new(x, 200.0, terrain.elevation_at(x, 200.0));
    let (launcher, target) = (at(50.0), at(350.0));

    let low = solve_with_terrain(&m79, &terrain, launcher, target, options(ArcMode::Low)).unwrap();
    let hit = low.collision.expect("low arc hits the wall");
    assert!((hit.distance_m - 140.0).abs() < 10.0, "hit at {:.0} m", hit.distance_m);

    let high = solve_with_terrain(&m79, &terrain, launcher, target, options(ArcMode::High)).unwrap();
    assert!(high.collision.is_none());
    assert!(high.apex_height_m > 100.0 && high.time_of_flight <= m79.ttl_s);
    assert!(!high.profile.is_empty());
}

#[test]
fn a_grenade_that_outlives_its_fuse_is_out_of_range() {
    let m79 = weapon("gl_m79");
    // Lobbing 150 m downhill keeps the grenade airborne past its 15 s lifetime.
    let shot = solve_firing_solution(
        &m79,
        Vec3::new(0.0, 0.0, 160.0),
        Vec3::new(120.0, 0.0, 10.0),
        options(ArcMode::High),
    );
    assert!(matches!(shot, Err(SolutionError::OutOfRangeMax { .. })), "{shot:?}");
}

#[test]
fn sight_setting_says_which_mark_to_use() {
    let m79 = weapon("gl_m79");
    let solve = |weapon: &WeaponProfile, distance: f64, height: f64, arc| {
        let target = Vec3::new(distance, 0.0, height);
        solve_firing_solution(weapon, Vec3::new(0.0, 0.0, 0.0), target, options(arc)).unwrap()
    };
    let flat = sight_setting(&m79, PR_GAME_GRAVITY, &solve(&m79, 200.0, 0.0, ArcMode::Low)).unwrap();
    assert!((flat.equivalent_range_m - 200.0).abs() < 0.5);
    assert_eq!((flat.lower, flat.upper), (Some(200), Some(200)));

    // Uphill: the barrel must end up at the solved angle once the sight is aimed at the target.
    let shot = solve(&m79, 200.0, 30.0, ArcMode::Low);
    let uphill = sight_setting(&m79, PR_GAME_GRAVITY, &shot).unwrap();
    let holdover = m79
        .trajectory(PR_GAME_GRAVITY)
        .angle_to(uphill.equivalent_range_m, 0.0, ArcMode::Low)
        .unwrap();
    assert!((30.0f64.atan2(200.0) + holdover - shot.elevation_radians).abs() < 1e-6);
    assert!(uphill.lower < uphill.upper);

    // No sight picture for a mortar-style lob.
    assert!(sight_setting(&m79, PR_GAME_GRAVITY, &solve(&m79, 200.0, 0.0, ArcMode::High)).is_none());

    // The Dutch AG36 fires slower than its borrowed sight assumes, so it must be set long.
    let dutch = weapon("gl_c7nld_ag36");
    let shot = solve(&dutch, 200.0, 0.0, ArcMode::Low);
    assert!(sight_setting(&dutch, PR_GAME_GRAVITY, &shot).unwrap().equivalent_range_m > 210.0);
}

#[test]
fn range_envelope_gives_the_rings_drawn_on_the_map() {
    // Mortar: 1500 m at 45 degrees; the 88.4 degree stop sets the dead zone.
    let (near, far) = range_envelope(&weapon("mortar_m252"), PR_GAME_GRAVITY).unwrap();
    assert!((far - 1500.0).abs() < 1.0, "far {far}");
    assert!((near - 83.8).abs() < 1.0, "near {near}");
    // Technical: the pod only spans 3 to 30 degrees.
    let technical = weapon("rocket_technical_ub_32_57_mm");
    let (near, far) = range_envelope(&technical, PR_GAME_GRAVITY).unwrap();
    assert!((near - 107.5).abs() < 1.0 && (far - 890.8).abs() < 1.0, "{near} {far}");
}

#[test]
fn solving_is_fast_enough_to_redraw_while_dragging() {
    // The numerical integrator this replaced needed 8 ms for one dragged shot.
    let bmp = weapon("bmp_2m_ag_30");
    let start = Instant::now();
    for step in 0..200 {
        let target = Vec3::new(200.0 + f64::from(step) * 4.0, 0.0, 0.0);
        solve_firing_solution(&bmp, Vec3::new(0.0, 0.0, 0.0), target, options(ArcMode::Low)).unwrap();
    }
    let budget = if cfg!(debug_assertions) { 1.0 } else { 0.1 };
    let seconds = start.elapsed().as_secs_f64();
    assert!(seconds < budget, "200 solves took {seconds:.3} s");
}

#[test]
fn near_obstacle_clearance_distinguishes_blocked_low_arc_from_high_arc() {
    let wall = NearObstacle {
        distance_m: 20.0,
        height_m: 12.0,
    };
    let gl = weapon("gl_m16a4");
    let low = solve_firing_solution(
        &gl,
        Vec3::new(0.0, 0.0, 1.5),
        Vec3::new(200.0, 0.0, 0.0),
        options(ArcMode::Low),
    )
    .unwrap();
    let check_low = check_near_obstacle(&low, 1.5, wall).expect("in front of target");
    assert!(!check_low.clears && check_low.arc_height_m < 12.0, "{check_low:?}");

    let high = solve_firing_solution(
        &gl,
        Vec3::new(0.0, 0.0, 1.5),
        Vec3::new(200.0, 0.0, 0.0),
        options(ArcMode::High),
    )
    .unwrap();
    let check_high = check_near_obstacle(&high, 1.5, wall).expect("in front of target");
    assert!(check_high.clears && check_high.clearance_m > 10.0, "{check_high:?}");

    // Obstacle beyond the target is irrelevant.
    let behind = NearObstacle {
        distance_m: 250.0,
        height_m: 12.0,
    };
    assert!(check_near_obstacle(&low, 1.5, behind).is_none());
}

#[test]
fn bf2_coordinates_map_to_top_left_origin_matching_adak_bases() {
    // Adak is 4096 m wide: BF2 origin (0, 0) maps to (2048, 2048); +Z North maps to -Y.
    assert_eq!(bf2_to_map(0.0, 0.0, 4096.0), Vec2::new(2048.0, 2048.0));
    assert_eq!(bf2_to_map(-2048.0, 2048.0, 4096.0), Vec2::new(0.0, 0.0));
    assert_eq!(bf2_to_map(2048.0, -2048.0, 4096.0), Vec2::new(4096.0, 4096.0));

    // Adak gpm_cq/128 US Main (North G1) and PLA Main (East L7).
    let us_main = bf2_to_map(67.532, 1769.240, 4096.0);
    let ch_main = bf2_to_map(1576.905, -131.317, 4096.0);
    let us_grid = xy_to_grid(us_main.x, us_main.y, 4096.0).unwrap();
    let ch_grid = xy_to_grid(ch_main.x, ch_main.y, 4096.0).unwrap();
    assert_eq!((us_grid.column, us_grid.row), ('G', 1), "{us_grid}");
    assert_eq!((ch_grid.column, ch_grid.row), ('L', 7), "{ch_grid}");
}

#[test]
fn concave_polygon_containment_and_ear_clipping_match_exact_area() {
    // Concave U-shaped polygon: outer 100x100 with a 60x60 notch cut from the top center.
    let u_shape = vec![
        Vec2::new(0.0, 0.0),
        Vec2::new(20.0, 0.0),
        Vec2::new(20.0, 60.0),
        Vec2::new(80.0, 60.0),
        Vec2::new(80.0, 0.0),
        Vec2::new(100.0, 0.0),
        Vec2::new(100.0, 100.0),
        Vec2::new(0.0, 100.0),
    ];
    assert!(point_in_polygon(Vec2::new(10.0, 30.0), &u_shape));
    assert!(point_in_polygon(Vec2::new(90.0, 30.0), &u_shape));
    assert!(point_in_polygon(Vec2::new(50.0, 80.0), &u_shape));
    // Inside the concave notch must be OUTSIDE!
    assert!(!point_in_polygon(Vec2::new(50.0, 30.0), &u_shape));
    assert!(!point_in_polygon(Vec2::new(-10.0, 50.0), &u_shape));

    let tris = triangulate_polygon(&u_shape);
    assert_eq!(tris.len(), u_shape.len() - 2);
    let tri_area: f64 = tris
        .iter()
        .map(|&[a, b, c]| {
            let (pa, pb, pc) = (u_shape[a], u_shape[b], u_shape[c]);
            0.5 * ((pb.x - pa.x) * (pc.y - pa.y) - (pb.y - pa.y) * (pc.x - pa.x)).abs()
        })
        .sum();
    let expected = 0.5 * signed_area2(&u_shape).abs(); // 100*100 - 60*60 = 6400
    assert!((expected - 6400.0).abs() < 1e-6);
    assert!((tri_area - expected).abs() < 1e-6, "{tri_area} vs {expected}");
}

#[test]
fn terrain_range_envelope_extends_downhill_shrinks_uphill_and_respects_ttl() {
    use pr_core::terrain_range_envelope;

    // 4096 m ramp rising linearly East (+X): 0 m at west edge -> 400 m at east edge.
    let res = 65;
    let ramp_data: Vec<u16> = (0..res * res)
        .map(|i| {
            let x = i % res;
            ((x as f64 / (res - 1) as f64) * 65535.0).round() as u16
        })
        .collect();
    let ramp = Heightmap::new(res, 4096.0, 400.0, ramp_data).unwrap();
    let centre = Vec2::new(2048.0, 2048.0); // sitting at z = 200 m

    let mortar = weapon("mortar_m252");
    let (_, flat_far) = range_envelope(&mortar, PR_GAME_GRAVITY).unwrap();
    let ring = terrain_range_envelope(&mortar, &ramp, centre, 0.0, PR_GAME_GRAVITY, 0.0, 72)
        .expect("mortar envelope");
    assert_eq!(ring.len(), 72);

    // Ray 0 = North (0° flat along ridge), Ray 18 = East (90° uphill), Ray 54 = West (270° downhill).
    let dist = |idx: usize| (ring[idx].x - centre.x).hypot(ring[idx].y - centre.y);
    let flat_ray = dist(0);
    let uphill_ray = dist(18);
    let downhill_ray = dist(54);

    assert!(
        (flat_ray - flat_far).abs() < 2.0,
        "contour-parallel ray {flat_ray:.1} m should match flat {flat_far:.1} m"
    );
    assert!(
        downhill_ray > flat_ray + 120.0,
        "downhill reach {downhill_ray:.1} m should gain > 120 m over flat {flat_ray:.1} m"
    );
    assert!(
        uphill_ray < flat_ray - 120.0,
        "uphill reach {uphill_ray:.1} m should lose > 120 m vs flat {flat_ray:.1} m"
    );

    // Rocket technical with a tight TTL must truncate at the TTL distance even downhill.
    let mut short_ttl_rocket = weapon("rocket_technical_ub_32_57_mm");
    short_ttl_rocket.ttl_s = 5.0; // max possible horizontal travel = 100 m/s * 5 s = 500 m
    let ttl_ring = terrain_range_envelope(
        &short_ttl_rocket,
        &ramp,
        centre,
        2.0,
        PR_GAME_GRAVITY,
        0.0,
        36,
    )
    .expect("ttl rocket envelope");
    for p in &ttl_ring {
        let d = (p.x - centre.x).hypot(p.y - centre.y);
        assert!(d <= 500.5, "rocket ray {d:.1} m exceeded 5 s TTL ceiling");
    }
}

#[test]
fn direct_los_detects_reverse_slope_defilade_while_high_arc_mortar_clears() {
    use pr_core::check_direct_los;

    // 2048 m map: flat at 0 m with a 40 m ridge running North-South at x = 600 m.
    let res = 129;
    let ridge_u16 = ((40.0_f64 / 200.0) * 65535.0).round() as u16;
    let data: Vec<u16> = (0..res * res)
        .map(|i| {
            let x_m = (i % res) as f64 / (res - 1) as f64 * 2048.0;
            if (x_m - 600.0).abs() <= 40.0 {
                ridge_u16
            } else {
                0
            }
        })
        .collect();
    let terrain = Heightmap::new(res, 2048.0, 200.0, data).unwrap();

    // Shooter tucked behind the reverse slope at x = 400 m; enemy target beyond the ridge at x = 1200 m.
    let launcher = Vec2::new(400.0, 1024.0);
    let target = Vec2::new(1200.0, 1024.0);
    let los = check_direct_los(&terrain, launcher, 1.8, target, 2.0);
    assert!(!los.exposed, "40 m ridge must shield shooter from direct enemy LOS");
    assert!(los.crest_distance_m.is_some_and(|d| (150.0..=250.0).contains(&d)));

    // Meanwhile an 81 mm mortar high-arc shot sails cleanly over the 40 m ridge.
    let mortar = weapon("mortar_m252");
    let shot = solve_with_terrain(
        &mortar,
        &terrain,
        Vec3::new(launcher.x, launcher.y, terrain.elevation_at(launcher.x, launcher.y)),
        Vec3::new(target.x, target.y, terrain.elevation_at(target.x, target.y)),
        options(ArcMode::High),
    )
    .expect("mortar solves");
    assert!(shot.collision.is_none(), "high-arc mortar should clear 40 m ridge");

    // Firing North-South parallel to the ridge (no terrain between) is exposed direct LOS.
    let open_target = Vec2::new(400.0, 1600.0);
    let exposed_los = check_direct_los(&terrain, launcher, 1.8, open_target, 2.0);
    assert!(exposed_los.exposed, "open valley must report EXPOSED LOS");
    assert!(exposed_los.crest_distance_m.is_none());
}

#[test]
fn guided_atgm_direct_los_solver_matches_tweak_range_pitch_and_ridge_blocking() {
    let tow = weapon("atgm_tow");
    assert!(tow.is_guided());
    // BGM-71 TOW: v0=75, acc=100, vmax=296, ttl=10s -> boost 2.21s (409.955m) + cruise 7.79s (2305.84m) = 2715.795m
    let max_r = tow.guided_max_range();
    assert!((max_r - 2715.795).abs() < 0.05, "unexpected TOW max range {max_r}");

    // Clear downhill fog shot: 1200 m East, target 25 m lower -> pitch = atan2(-25, 1200) = -1.193 deg
    let flat_100 = Heightmap::new(3, 4096.0, 200.0, vec![32_768; 9]).unwrap();
    let sol = solve_with_terrain(
        &tow,
        &flat_100,
        Vec3::new(500.0, 500.0, 125.0),
        Vec3::new(1700.0, 500.0, 100.0),
        options(ArcMode::Low),
    )
    .expect("in range");
    assert!((sol.azimuth_deg - 90.0).abs() < 0.01);
    assert!((sol.elevation_degrees - (-25.0_f64).atan2(1200.0).to_degrees()).abs() < 0.01);
    // 1200.26 m slant -> 2.21 + (1200.26 - 409.955) / 296 = 4.88 s
    assert!((sol.time_of_flight - 4.88).abs() < 0.03, "tof={}", sol.time_of_flight);
    assert!(sol.collision.is_none(), "clear flat sightline must not be blocked");

    // Beyond 10 s TTL cutoff (2800 m > 2715.8 m) must fail OutOfRangeMax.
    let too_far = solve_firing_solution(
        &tow,
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(2800.0, 0.0, 0.0),
        options(ArcMode::Low),
    );
    assert!(matches!(too_far, Err(SolutionError::OutOfRangeMax { .. })));

    // Ridge blocking straight LOS through fog must report exact collision distance.
    let res = 129;
    let ridge_u16 = ((30.0_f64 / 200.0) * 65535.0).round() as u16;
    let data: Vec<u16> = (0..res * res)
        .map(|i| {
            let x_m = (i % res) as f64 / (res - 1) as f64 * 4096.0;
            if (x_m - 1100.0).abs() <= 40.0 { ridge_u16 } else { 0 }
        })
        .collect();
    let ridge_map = Heightmap::new(res, 4096.0, 200.0, data).unwrap();
    let blocked = solve_with_terrain(
        &tow,
        &ridge_map,
        Vec3::new(500.0, 2048.0, 1.8),
        Vec3::new(1700.0, 2048.0, 2.0),
        options(ArcMode::Low),
    )
    .expect("solves with collision");
    let hit = blocked.collision.expect("30 m ridge must block straight TOW sightline");
    assert!((550.0..=650.0).contains(&hit.distance_m), "hit={hit:?}");
}

#[test]
fn zero_aim_and_ub32_pod_timed_math_match_in_game_sights() {
    use pr_core::{check_direct_los, solve_pod_timed, solve_zero_aim, SightMode};

    // 1. RHIB Mk 19 flat water shot at exact 700 m zero step -> aim_above_horizon ~ 0 deg, +4 clicks from 300 m.
    let rhib = weapon("rib_boat_mk_19");
    assert_eq!(rhib.sight_mode, SightMode::LadderZero);
    assert_eq!(rhib.zero_default_m, Some(300));
    let flat = Heightmap::new(3, 4096.0, 200.0, vec![0; 9]).unwrap();
    let sol_700 = solve_with_terrain(
        &rhib,
        &flat,
        Vec3::new(500.0, 500.0, 2.2),
        Vec3::new(1200.0, 500.0, 0.0),
        options(ArcMode::Low),
    )
    .expect("700 m RHIB shot");
    let los_clear = check_direct_los(&flat, Vec2::new(500.0, 500.0), 2.2, Vec2::new(1200.0, 500.0), 2.0);
    let auto_700 = solve_zero_aim(&rhib, PR_GAME_GRAVITY, &sol_700, los_clear, None);
    assert_eq!(auto_700.zero_m, Some(700));
    assert_eq!(auto_700.clicks_from_default, Some(4));
    assert!(auto_700.aim_above_target_deg.abs() < 0.05, "{auto_700:?}");
    assert!(auto_700.aim_above_horizon_deg.abs() < 0.25, "{auto_700:?}");

    // Locking manual RANGE: 0300 on the 700 m shot must yield positive hold-over (~2.45° horizon / ~2.63° target).
    let manual_300 = solve_zero_aim(&rhib, PR_GAME_GRAVITY, &sol_700, los_clear, Some(300));
    assert_eq!(manual_300.zero_m, Some(300));
    assert!(!manual_300.is_auto);
    assert!(manual_300.aim_above_horizon_deg > 2.0, "{manual_300:?}");
    assert!(manual_300.aim_above_target_deg > 2.5, "{manual_300:?}");

    // 2. UB-32 Rocket Technical: 5.0 deg/s across 3..30 deg = 5.40 s total travel; sideways slope trips roll_warning.
    let techie = weapon("rocket_technical_ub_32_57_mm");
    assert_eq!(techie.sight_mode, SightMode::PodTimed);
    assert_eq!(techie.pitch_deg_per_sec, Some(5.0));
    // Ramp rising North->South (+Y) by 10% grade (~5.71 deg): firing East (+X) puts truck on ~5.71 deg sideways roll!
    let res = 33;
    let side_slope: Vec<u16> = (0..res * res)
        .map(|i| {
            let y = i / res;
            ((y as f64 / (res - 1) as f64) * 65535.0).round() as u16
        })
        .collect();
    let roll_map = Heightmap::new(res, 1000.0, 100.0, side_slope).unwrap();
    let sol_pod = solve_with_terrain(
        &techie,
        &roll_map,
        Vec3::new(200.0, 500.0, 52.0),
        Vec3::new(800.0, 500.0, 50.0),
        options(ArcMode::Low),
    )
    .expect("600 m rocket shot");
    let cue = solve_pod_timed(&techie, &roll_map, Vec2::new(200.0, 500.0), &sol_pod);
    assert!(((cue.hold_down_from_top_s + cue.hold_up_from_bottom_s) - 5.4).abs() < 0.02, "{cue:?}");
    assert!(cue.roll_warning && cue.roll_deg.abs() > 5.0, "{cue:?}");
}

#[test]
fn fire_from_ring_matches_flat_range_terrain_relief_blocks_dods_ttl_and_driver_delta() {
    use pr_core::{
        compute_fire_from_ring, default_locked_elev_deg, parking_delta_for_shooter,
        zero_locked_elev_deg, DodLayer, DodTeam, DodZone, FireFromOptions, ParkStatus,
    };

    let techie = weapon("rocket_technical_ub_32_57_mm");
    let max_elev = default_locked_elev_deg(&techie, PR_GAME_GRAVITY);
    assert!(
        (max_elev - 30.0).abs() < 0.25,
        "UB-32 mechanical top stop should be 30°, got {max_elev}"
    );

    // 1. Flat terrain: circular ring matches exact forward max range (~890.8 m with 0 m muzzle).
    let flat = Heightmap::new(3, 4096.0, 200.0, vec![0; 9]).unwrap();
    let target = Vec2::new(2048.0, 2048.0);
    let expected_flat = techie
        .trajectory(PR_GAME_GRAVITY)
        .range_to_height(max_elev.to_radians(), 0.0)
        .expect("flat range");
    let flat_opts = FireFromOptions {
        base_gravity: PR_GAME_GRAVITY,
        muzzle_above_ground_m: 0.0,
        target_offset_m: 0.0,
        locked_elev_deg: max_elev,
        include_terrain_slope: false,
        dod_layer: None,
        rays: 72,
    };
    let ring = compute_fire_from_ring(&flat, target, &techie, flat_opts).expect("flat ring");
    assert_eq!(ring.samples.len(), 72);
    for s in &ring.samples {
        assert!(s.point.is_some(), "bearing {} should solve on flat ground", s.bearing_deg);
        assert_eq!(s.status, ParkStatus::Clear);
        assert!(
            (s.distance_m - expected_flat).abs() < 1.0,
            "bearing {}: {:.2} m vs expected {:.2} m",
            s.bearing_deg,
            s.distance_m,
            expected_flat
        );
    }

    // 2. High ground East (+X) pushes the parking ring FARTHER away; low ground West (-X) pulls it CLOSER.
    // East plateau = 100 m ASL, center target = 50 m ASL, West valley = 10 m ASL.
    let res = 129;
    let map_size = 4096.0;
    let height_scale = 200.0;
    let to_u16 = |m: f64| ((m / height_scale) * 65535.0).round() as u16;
    let relief_data: Vec<u16> = (0..res * res)
        .map(|i| {
            let x_m = (i % res) as f64 / (res - 1) as f64 * map_size;
            if x_m > 2450.0 {
                to_u16(100.0)
            } else if x_m < 1650.0 {
                to_u16(10.0)
            } else {
                to_u16(50.0)
            }
        })
        .collect();
    let relief_map = Heightmap::new(res, map_size, height_scale, relief_data).unwrap();
    let relief_ring =
        compute_fire_from_ring(&relief_map, target, &techie, flat_opts).expect("relief ring");
    let east = relief_ring
        .samples
        .iter()
        .find(|s| (s.bearing_deg - 90.0).abs() < 1.0)
        .expect("east ray");
    let west = relief_ring
        .samples
        .iter()
        .find(|s| (s.bearing_deg - 270.0).abs() < 1.0)
        .expect("west ray");
    assert!(
        east.distance_m > expected_flat + 50.0,
        "high ground East should stretch ring farther: {:.1} vs {:.1}",
        east.distance_m,
        expected_flat
    );
    assert!(
        west.distance_m < expected_flat - 40.0,
        "low ground West should pull ring closer: {:.1} vs {:.1}",
        west.distance_m,
        expected_flat
    );

    // 3. Intervening hill (North) & DOD polygon (South) classify as BlockedOrDod.
    let mut ridge_data = vec![to_u16(20.0); res * res];
    for row in 0..res {
        let y_m = (1.0 - row as f64 / (res - 1) as f64) * map_size;
        if (y_m - (target.y - 450.0)).abs() <= 40.0 {
            for col in 0..res {
                let x_m = col as f64 / (res - 1) as f64 * map_size;
                if (x_m - target.x).abs() <= 200.0 {
                    ridge_data[row * res + col] = to_u16(195.0);
                }
            }
        }
    }
    let ridge_map = Heightmap::new(res, map_size, height_scale, ridge_data).unwrap();
    // DOD covering South parking zone around (2048, 2940) -> BF2 centered X=0, Z=-892.
    let dod_layer = DodLayer {
        id: "gpm_cq/64".to_owned(),
        label: "AAS 64".to_owned(),
        team1: Some("mec".to_owned()),
        team2: Some("usa".to_owned()),
        zones: vec![DodZone {
            team: DodTeam::Team1,
            bf2_points: vec![
                [-300.0, -700.0],
                [300.0, -700.0],
                [300.0, -1150.0],
                [-300.0, -1150.0],
            ],
        }],
        emplacements: Vec::new(),
        assets: Default::default(),
        spawns: Vec::new(),
        control_points: Vec::new(),
        transports: Vec::new(),
        unmodelled_helis: [0, 0],
        unmodelled_boats: [0, 0],
    };
    let hazard_opts = FireFromOptions {
        dod_layer: Some(&dod_layer),
        ..flat_opts
    };
    let hazard_ring =
        compute_fire_from_ring(&ridge_map, target, &techie, hazard_opts).expect("hazard ring");
    let north = hazard_ring
        .samples
        .iter()
        .find(|s| s.bearing_deg.abs() < 1.0)
        .expect("north ray");
    let south = hazard_ring
        .samples
        .iter()
        .find(|s| (s.bearing_deg - 180.0).abs() < 1.0)
        .expect("south ray");
    let east_clear = hazard_ring
        .samples
        .iter()
        .find(|s| (s.bearing_deg - 90.0).abs() < 1.0)
        .expect("east ray");
    assert_eq!(north.status, ParkStatus::BlockedOrDod, "195 m ridge blocks North shot");
    assert_eq!(south.status, ParkStatus::BlockedOrDod, "DOD zone flags South parking spot");
    assert_eq!(east_clear.status, ParkStatus::Clear, "flat unobstructed East stays Clear");

    // 4. Projectile TTL limit caps the ring accurately without false overshoots.
    let mut short_ttl_techie = techie.clone();
    short_ttl_techie.ttl_s = 6.0; // flight time at 30° is 10.29 s -> airbursts before hitting ground!
    let ttl_ring =
        compute_fire_from_ring(&flat, target, &short_ttl_techie, flat_opts).expect("ttl ring");
    assert!(
        ttl_ring.samples.iter().all(|s| s.point.is_none()),
        "6 s TTL must prevent any false ground hit past airburst cutoff"
    );

    // 5. Discrete RANGE zero lock (RHIB Mk 19 @ 700 m zero) matches 700 m flat circle.
    let rhib = weapon("rib_boat_mk_19");
    let z700 = zero_locked_elev_deg(&rhib, PR_GAME_GRAVITY, 700).expect("700 m zero angle");
    let rhib_ring = compute_fire_from_ring(
        &flat,
        target,
        &rhib,
        FireFromOptions {
            locked_elev_deg: z700,
            ..flat_opts
        },
    )
    .expect("rhib 700 m ring");
    assert!((rhib_ring.samples[0].distance_m - 700.0).abs() < 1.0);

    // 6. parking_delta_for_shooter returns ~0 m on the ring, +40 m outside (DRIVE FWD), -35 m inside (REVERSE).
    let on_ring = Vec2::new(target.x + expected_flat, target.y);
    let too_far = Vec2::new(target.x + expected_flat + 40.0, target.y);
    let too_close = Vec2::new(target.x + expected_flat - 35.0, target.y);

    let d_on = parking_delta_for_shooter(&flat, on_ring, target, &techie, flat_opts).unwrap();
    let d_far = parking_delta_for_shooter(&flat, too_far, target, &techie, flat_opts).unwrap();
    let d_near = parking_delta_for_shooter(&flat, too_close, target, &techie, flat_opts).unwrap();
    assert!(d_on.drive_forward_m.abs() < 1.0, "on ring delta: {d_on:?}");
    assert!((d_far.drive_forward_m - 40.0).abs() < 1.0, "too far delta: {d_far:?}");
    assert!((d_near.drive_forward_m + 35.0).abs() < 1.0, "too close delta: {d_near:?}");

    // 7. Guided ATGMs cleanly return None for ballistic Fire-From Ring.
    let tow = weapon("atgm_tow");
    assert!(compute_fire_from_ring(&flat, target, &tow, flat_opts).is_none());
}

#[test]
fn static_emplacements_drag_gravity_rk4_parity_and_ttl_cutoff() {
    use pr_core::WeaponCategory;

    /// Independent RK4 integrator for dv_x/dt = -k v_x, dv_y/dt = -g - k v_y.
    fn rk4_end(v0: f64, elev_rad: f64, g: f64, k: f64, t_total: f64) -> (f64, f64) {
        let steps = ((t_total / 0.001).ceil() as usize).max(1);
        let dt = t_total / steps as f64;
        let (mut x, mut y) = (0.0, 0.0);
        let (mut vx, mut vy) = (v0 * elev_rad.cos(), v0 * elev_rad.sin());
        let deriv = |vx: f64, vy: f64| -> (f64, f64, f64, f64) { (vx, vy, -k * vx, -g - k * vy) };
        for _ in 0..steps {
            let (dx1, dy1, dvx1, dvy1) = deriv(vx, vy);
            let (dx2, dy2, dvx2, dvy2) = deriv(vx + 0.5 * dt * dvx1, vy + 0.5 * dt * dvy1);
            let (dx3, dy3, dvx3, dvy3) = deriv(vx + 0.5 * dt * dvx2, vy + 0.5 * dt * dvy2);
            let (dx4, dy4, dvx4, dvy4) = deriv(vx + dt * dvx3, vy + dt * dvy3);
            x += dt / 6.0 * (dx1 + 2.0 * dx2 + 2.0 * dx3 + dx4);
            y += dt / 6.0 * (dy1 + 2.0 * dy2 + 2.0 * dy3 + dy4);
            vx += dt / 6.0 * (dvx1 + 2.0 * dvx2 + 2.0 * dvx3 + dvx4);
            vy += dt / 6.0 * (dvy1 + 2.0 * dvy2 + 2.0 * dvy3 + dvy4);
        }
        (x, y)
    }

    // 1. ZiS-3 HE (v=680, g_mod=0.675, k=0.179688, ttl=10s) & ZPU-4 (v=1000, g_mod=0.95, k=0.3125, ttl=4s)
    //    & SPG-9 FRAG (v=316, g_mod=1.55, k=0, ttl=7.5s) match RK4 within < 0.05 m!
    for (id, dist_m, dz_m) in [
        ("static_zis3_he", 1800.0, 15.0),
        ("static_zpu4", 1500.0, -10.0),
        ("static_spg9_frag", 1200.0, 20.0),
    ] {
        let w = weapon(id);
        assert_eq!(w.category, WeaponCategory::Emplacement);
        let sol = solve_firing_solution(
            &w,
            Vec3::new(0.0, 0.0, 50.0),
            Vec3::new(dist_m, 0.0, 50.0 + dz_m),
            options(ArcMode::Low),
        )
        .unwrap_or_else(|e| panic!("{id} at {dist_m} m failed: {e}"));
        let g_eff = PR_GAME_GRAVITY * w.gravity_modifier;
        let (rx, ry) = rk4_end(w.velocity, sol.elevation_radians, g_eff, w.drag, sol.time_of_flight);
        assert!(
            (rx - dist_m).abs() < 0.05 && (ry - dz_m).abs() < 0.05,
            "{id}: analytical ({dist_m}, {dz_m}) vs RK4 ({rx:.4}, {ry:.4}) at tof={:.3}s",
            sol.time_of_flight
        );
        assert!(sol.time_of_flight <= w.ttl_s + 1e-6);
    }

    // 2. TTL cutoff: ZPU-4 (4s TTL, max ~2276 m) rejects 2500 m; ZiS-3 HE (10s TTL) hits 2800 m and rejects 3500 m.
    let zpu4 = weapon("static_zpu4");
    assert!(
        solve_firing_solution(&zpu4, Vec3::new(0.0, 0.0, 0.0), Vec3::new(2500.0, 0.0, 0.0), options(ArcMode::Low)).is_err(),
        "ZPU-4 4s TTL must cut off before 2500 m"
    );
    let zis3 = weapon("static_zis3_he");
    let zis3_far = solve_firing_solution(
        &zis3,
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(2800.0, 0.0, 0.0),
        options(ArcMode::Low),
    )
    .expect("ZiS-3 HE reaches 2800 m inside 10s TTL");
    assert!(zis3_far.time_of_flight < 10.0);
    assert!(
        solve_firing_solution(&zis3, Vec3::new(0.0, 0.0, 0.0), Vec3::new(3500.0, 0.0, 0.0), options(ArcMode::Low)).is_err(),
        "ZiS-3 HE 10s TTL must cut off before 3500 m"
    );

    // 3. Traverse metadata check.
    assert!(!zis3.has_limited_traverse());
    assert!(!zpu4.has_limited_traverse());
    let zu_mounted = weapon("static_zu232_mounted");
    assert!(zu_mounted.has_limited_traverse());
    assert_eq!(zu_mounted.yaw_min_deg, Some(-140.0));
    assert_eq!(zu_mounted.yaw_max_deg, Some(140.0));
    let mg42 = weapon("static_mg42_bunker");
    assert!(mg42.has_limited_traverse());
    assert_eq!(mg42.yaw_min_deg, Some(-50.0));
    assert_eq!(mg42.yaw_max_deg, Some(50.0));
}

#[test]
fn horizontal_traverse_cone_wrap_around_and_limits() {
    use pr_core::{check_traverse, is_within_traverse, shortest_angle_diff_deg};

    // 350° -> 10° wraps cleanly to +20° right (never -340°).
    assert!((shortest_angle_diff_deg(350.0, 10.0) - 20.0).abs() < 1e-9);
    assert!((shortest_angle_diff_deg(10.0, 350.0) + 20.0).abs() < 1e-9);

    assert!(is_within_traverse(350.0, 10.0, -50.0, 50.0));
    assert!(is_within_traverse(10.0, 350.0, -50.0, 50.0));

    // Outside ±15° to the right (+20° -> exceeds by +5° R).
    let right_out = check_traverse(350.0, 10.0, -15.0, 15.0);
    assert!(!right_out.within_arc);
    assert!((right_out.relative_deg - 20.0).abs() < 1e-9);
    assert!((right_out.outside_deg - 5.0).abs() < 1e-9);

    // Outside ±15° to the left (-20° -> exceeds by -5° L).
    let left_out = check_traverse(10.0, 350.0, -15.0, 15.0);
    assert!(!left_out.within_arc);
    assert!((left_out.relative_deg + 20.0).abs() < 1e-9);
    assert!((left_out.outside_deg + 5.0).abs() < 1e-9);

    // ZU-23-2 Mounted (±140°) facing 266.5° (West): target due East (86.5°, 180° behind) exceeds by 40°.
    let behind = check_traverse(266.5, 86.5, -140.0, 140.0);
    assert!(!behind.within_arc);
    assert!((behind.outside_deg.abs() - 40.0).abs() < 1e-6);

    // 360° mount (`-180..+180`) is always inside arc.
    assert!(is_within_traverse(0.0, 180.0, -180.0, 180.0));
}

#[test]
fn park_ring_detects_thin_ridge_on_4km_map_and_low_angle_hmg_zero() {
    use pr_core::{compute_fire_from_ring, FireFromOptions, ParkStatus};

    // S1-001: 4 km map with a 1-cell tall wall near the midpoint of a ~2000 m shot.
    // A 256-step cap (~7.8–15.6 m) could step right over a 4 m ridge.
    let res = 1025usize;
    let map_size = 4096.0;
    let height_scale = 200.0;
    let mut data = vec![0u16; res * res];
    // Fill a thin vertical wall along x = 512 (world x = 2048 m, 1 cell wide).
    for row in 0..res {
        data[row * res + 512] = 65535;
    }
    let hm = Heightmap::new(res, map_size, height_scale, data).unwrap();
    let dshk = weapon("static_dshk");
    // S1-002: static_dshk zeroed at 300 m must report flat_range_m near 300 m, not ~1000+ m from a 0.5° floor.
    let ring = compute_fire_from_ring(
        &hm,
        Vec2::new(2600.0, 2048.0),
        &dshk,
        FireFromOptions {
            locked_elev_deg: 0.1,
            rays: 8,
            muzzle_above_ground_m: 1.5,
            target_offset_m: 0.0,
            include_terrain_slope: false,
            base_gravity: PR_GAME_GRAVITY,
            dod_layer: None,
        },
    )
    .expect("dshk ring");
    assert!(
        ring.flat_range_m > 50.0 && ring.flat_range_m < 600.0,
        "expected low-angle HMG flat_range_m under 600 m, got {}",
        ring.flat_range_m
    );

    // Also test a wall between target and western mortar firing position on 4 km map.
    let mortar = weapon("mortar_m252");
    let low_wall_ring = compute_fire_from_ring(
        &hm,
        Vec2::new(2100.0, 2048.0),
        &mortar,
        FireFromOptions {
            locked_elev_deg: 46.0,
            rays: 36,
            muzzle_above_ground_m: 1.0,
            target_offset_m: 0.0,
            include_terrain_slope: false,
            base_gravity: PR_GAME_GRAVITY,
            dod_layer: None,
        },
    )
    .expect("mortar ring");
    // Bearing 270° (West) crosses the 200 m tall wall at x = 2048 m near the target.
    let west = low_wall_ring
        .samples
        .iter()
        .find(|s| (s.bearing_deg - 270.0).abs() < 1e-6)
        .expect("west sample");
    assert_eq!(west.status, ParkStatus::BlockedOrDod);
}

#[test]
fn core_guards_reject_nan_non_positive_gravity_and_resolution_overflow() {
    use pr_core::Trajectory;

    let bad_traj = Trajectory {
        velocity: 100.0,
        gravity: 0.0,
        drag: 0.0,
        motor: None,
    };
    assert_eq!(bad_traj.range_to_height(0.5, 0.0), None);
    assert_eq!(bad_traj.angle_to(100.0, 0.0, ArcMode::Low), None);

    let mortar = weapon("mortar_m252");
    let nan_res = solve_firing_solution(
        &mortar,
        Vec3::new(f64::NAN, 0.0, 0.0),
        Vec3::new(500.0, 0.0, 0.0),
        SolveOptions::default(),
    );
    assert!(matches!(nan_res, Err(SolutionError::InvalidCoordinate(_))));

    let zero_g_res = solve_firing_solution(
        &mortar,
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(500.0, 0.0, 0.0),
        SolveOptions {
            base_gravity: 0.0,
            ..Default::default()
        },
    );
    assert!(matches!(zero_g_res, Err(SolutionError::InvalidCoordinate(_))));

    assert!(matches!(
        Heightmap::new(usize::MAX, 1024.0, 100.0, vec![]),
        Err(SolutionError::InvalidCoordinate(_))
    ));
    let hm = Heightmap::new(2, 100.0, 50.0, vec![0, 0, 0, 0])
        .unwrap()
        .with_water_level(Some(12.5));
    assert_eq!(hm.elevation_at(f64::NAN, 10.0), 12.5);

    // R1-M-005: NaN z at distance < 1.0 must return InvalidCoordinate, not OutOfRangeMin.
    let close_nan = solve_firing_solution(
        &mortar,
        Vec3::new(0.0, 0.0, f64::NAN),
        Vec3::new(0.2, 0.0, 0.0),
        SolveOptions::default(),
    );
    assert!(matches!(close_nan, Err(SolutionError::InvalidCoordinate(_))));

    // R1-B-004/R1-M-005: locked_elev_deg <= 0.0 with include_terrain_slope must still scan sloped ground.
    use pr_core::{compute_fire_from_ring, FireFromOptions};
    let sloped = Heightmap::new(2, 2048.0, 150.0, vec![0, 0, 65535, 65535]).unwrap();
    let ring = compute_fire_from_ring(
        &sloped,
        Vec2::new(1024.0, 1024.0),
        &weapon("gl_m16a4"),
        FireFromOptions {
            locked_elev_deg: 0.0,
            rays: 8,
            muzzle_above_ground_m: 1.5,
            target_offset_m: 0.0,
            include_terrain_slope: true,
            base_gravity: PR_GAME_GRAVITY,
            dod_layer: None,
        },
    )
    .expect("sloped zero-angle ring");
    assert_eq!(ring.flat_range_m, 0.0);
    assert!(
        ring.samples.iter().any(|s| s.point.is_some() && s.distance_m > 30.0),
        "expected a sloped zero-angle ring hit > 30 m, got {:?}",
        ring.samples
    );
}

#[test]
fn drag_trajectory_and_ballistics_reject_nan_and_bad_weapon_params() {
    use pr_core::{check_near_obstacle, parking_delta_for_shooter, terrain_range_envelope, FireFromOptions, NearObstacle, Trajectory};

    let drag_traj = Trajectory {
        velocity: 76.0,
        gravity: PR_GAME_GRAVITY,
        drag: 0.05,
        motor: None,
    };
    assert!(drag_traj.angle_to(f64::NAN, 0.0, ArcMode::Low).is_none());
    assert!(drag_traj.angle_to(100.0, f64::NAN, ArcMode::Low).is_none());
    assert!(drag_traj.angle_to(100.0, f64::NAN, ArcMode::High).is_none());
    let bad_g = Trajectory { gravity: 0.0, ..drag_traj };
    assert!(bad_g.angle_to(100.0, 0.0, ArcMode::Low).is_none());
    let bad_v = Trajectory { velocity: -10.0, ..drag_traj };
    assert!(bad_v.angle_to(100.0, 0.0, ArcMode::Low).is_none());

    let mut bad_weapon = weapon("mortar_m252");
    bad_weapon.min_elev_deg = f64::NAN;
    assert!(matches!(
        solve_firing_solution(&bad_weapon, Vec3::new(0.0, 0.0, 0.0), Vec3::new(500.0, 0.0, 0.0), SolveOptions::default()),
        Err(SolutionError::InvalidCoordinate(_))
    ));

    let mortar = weapon("mortar_m252");
    let sol = solve_firing_solution(&mortar, Vec3::new(0.0, 0.0, 0.0), Vec3::new(500.0, 0.0, 0.0), SolveOptions::default()).unwrap();
    assert!(check_near_obstacle(&sol, 0.0, NearObstacle { distance_m: f64::NAN, height_m: 10.0 }).is_none());
    assert!(check_near_obstacle(&sol, 0.0, NearObstacle { distance_m: 10.0, height_m: f64::INFINITY }).is_none());

    let flat = Heightmap::new(3, 4096.0, 100.0, vec![0; 9]).unwrap();
    let empty = terrain_range_envelope(&mortar, &flat, Vec2::new(f64::NAN, 100.0), 0.0, PR_GAME_GRAVITY, 0.0, 16).unwrap();
    assert!(empty.is_empty());
    let pd = parking_delta_for_shooter(
        &flat,
        Vec2::new(f64::NAN, 100.0),
        Vec2::new(500.0, 500.0),
        &mortar,
        FireFromOptions {
            locked_elev_deg: 45.0,
            rays: 8,
            muzzle_above_ground_m: 0.0,
            target_offset_m: 0.0,
            include_terrain_slope: false,
            base_gravity: PR_GAME_GRAVITY,
            dod_layer: None,
        },
    );
    assert!(pd.is_none());
}

#[test]
fn powered_sam_ballistics_match_refractor2_30hz_physics_and_ttl() {
    use pr_core::{
        compute_fire_from_ring, terrain_range_envelope, FireFromOptions,
    };

    // 1. SA-3 Goa (operation_soul_rebel Cuba ATC): v0=0, a=220, vmax=1100, perp=20@0.3s, ttl=12s.
    let sa3 = weapon("static_sa3_goa");
    assert!(sa3.is_powered_ballistic());
    assert!(!sa3.is_guided());
    let (sa3_near, sa3_far) = range_envelope(&sa3, PR_GAME_GRAVITY).expect("sa3 envelope");
    assert!(
        sa3_near < 50.0 && sa3_far > 9_500.0 && sa3_far < 10_600.0,
        "sa3 ({sa3_near}, {sa3_far})"
    );

    // SA-3 #4 (-84, 1555) -> Alva (-5.6, -2): distance ~1559 m, flat shot ~10.3 deg, TOF ~3.8 s.
    let alva = solve_firing_solution(
        &sa3,
        Vec3::new(0.0, 0.0, 14.5),
        Vec3::new(1559.0, 0.0, 14.5),
        options(ArcMode::Low),
    )
    .expect("SA-3 reaches Alva");
    assert!(
        (9.5..=11.0).contains(&alva.elevation_degrees),
        "SA-3 Alva elev {:.2} deg",
        alva.elevation_degrees
    );
    assert!(
        (3.4..=4.3).contains(&alva.time_of_flight),
        "SA-3 Alva TOF {:.2} s",
        alva.time_of_flight
    );
    let apex = alva.trajectory.apex_height(alva.elevation_radians);
    assert!((15.0..=50.0).contains(&apex), "SA-3 Alva apex {apex:.1} m");

    // Beyond 12 s TTL self-destruct (~9.7 km): must return OutOfRangeMax.
    let too_far = solve_firing_solution(
        &sa3,
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(11_000.0, 0.0, 0.0),
        options(ArcMode::Low),
    );
    assert!(matches!(too_far, Err(SolutionError::OutOfRangeMax { .. })), "{too_far:?}");

    // 2. HMS Illustrious RIM-7 Sea Sparrow (v0=0, motor_delay=0.15s, vmax=600, ttl=10s) & Phalanx CIWS.
    let seasparrow = weapon("static_seasparrow");
    assert!(seasparrow.is_powered_ballistic());
    let (_, ss_far) = range_envelope(&seasparrow, PR_GAME_GRAVITY).expect("seasparrow envelope");
    assert!((4_500.0..=5_200.0).contains(&ss_far), "seasparrow max {ss_far:.0} m");
    // Carrier deck (+11.5 m) -> Kingston (~1728 m)
    let kingston = solve_firing_solution(
        &seasparrow,
        Vec3::new(0.0, 0.0, 32.3),
        Vec3::new(1728.0, 0.0, 20.8),
        options(ArcMode::Low),
    )
    .expect("Sea Sparrow reaches Kingston");
    assert!(kingston.elevation_degrees > 10.0 && kingston.elevation_degrees < 18.0);
    assert!(kingston.time_of_flight > 3.5 && kingston.time_of_flight < 6.0);

    let ciws = weapon("static_phalanx_ciws");
    assert!(!ciws.is_powered_ballistic());
    assert!(solve_firing_solution(
        &ciws,
        Vec3::new(0.0, 0.0, 32.3),
        Vec3::new(1500.0, 0.0, 20.8),
        options(ArcMode::Low),
    )
    .is_ok());
    assert!(matches!(
        solve_firing_solution(
            &ciws,
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(2600.0, 0.0, 0.0),
            options(ArcMode::Low),
        ),
        Err(SolutionError::OutOfRangeMax { .. })
    ));

    // 3. Static Igla Djigit, Stinger AA, and guided Spike LR.
    for (id, min_far, max_far) in [
        ("static_igla_djigit", 4_600.0, 5_400.0),
        ("static_stinger", 5_100.0, 5_900.0),
    ] {
        let w = weapon(id);
        assert!(w.is_powered_ballistic(), "{id}");
        let (_, far) = range_envelope(&w, PR_GAME_GRAVITY).expect(id);
        assert!(
            (min_far..=max_far).contains(&far),
            "{id}: expected max range in {min_far}..={max_far}, got {far:.0} m"
        );
    }
    let spike = weapon("atgm_spike");
    assert!(spike.is_guided());
    assert!((2_350.0..=2_480.0).contains(&spike.guided_max_range()));

    // 4. Performance guard: powered terrain envelope + Fire-From Ring finish fast on 4 km map.
    let flat4k = Heightmap::new(3, 4096.0, 100.0, vec![0; 9]).unwrap();
    let t0 = Instant::now();
    let ring = terrain_range_envelope(
        &seasparrow,
        &flat4k,
        Vec2::new(2048.0, 2048.0),
        11.5,
        PR_GAME_GRAVITY,
        0.0,
        144,
    )
    .expect("seasparrow terrain ring");
    assert_eq!(ring.len(), 144);
    let park = compute_fire_from_ring(
        &flat4k,
        Vec2::new(2048.0, 2048.0),
        &seasparrow,
        FireFromOptions {
            locked_elev_deg: 15.0,
            rays: 72,
            muzzle_above_ground_m: 11.5,
            target_offset_m: 0.0,
            include_terrain_slope: false,
            base_gravity: PR_GAME_GRAVITY,
            dod_layer: None,
        },
    )
    .expect("seasparrow park ring");
    assert!(park.samples.iter().any(|s| s.point.is_some()));
    assert!(
        t0.elapsed().as_millis() < 250,
        "powered terrain + park ring took {:?}",
        t0.elapsed()
    );
}

fn dsm_from_cells(grid_size: u16, cells: &[(usize, usize, f64)]) -> DsmGrid {
    use std::collections::BTreeMap;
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

#[test]
fn dsm_detects_1m_wall_on_4km_map_without_tunneling_and_hits_near_entry_face() {
    // 4096 m map with 1025x1025 terrain (4 m cell spacing) — a naive terrain sampler would jump a 1 m wall.
    let flat4k = Heightmap::new(1025, 4096.0, 100.0, vec![0; 1025 * 1025]).expect("flat 4k");
    let mortar = weapon("mortar_m252");

    // 1) 1000 m mortar shot (~69° descent, tan ~ 2.6): 10 m before target arc_z ~ 26 m,
    // so a 1 m thick, 30 m tall wall at x=1990 cleanly blocks it without tunneling.
    let wall_30m = dsm_from_cells(4096, &[(1990, 2000, 30.0)]);
    let sol_30 = solve_with_terrain_and_dsm(
        &mortar,
        &flat4k,
        Some(&wall_30m),
        Vec3::new(1000.0, 2000.5, 0.0),
        Vec3::new(2000.0, 2000.5, 0.0),
        options(ArcMode::High),
    )
    .expect("1000 m mortar solution");
    let hit_30 = sol_30.collision.expect("1 m wall must block descending mortar");
    assert_eq!(hit_30.kind, CollisionKind::Building);
    assert!((hit_30.surface_z - 30.0).abs() < 1e-6);
    assert!((hit_30.ground_z - 0.0).abs() < 1e-6);
    assert!(
        (hit_30.distance_m - 990.0).abs() < 1e-6,
        "descending 1 m wall strike must hit near entry face a=990.0, got {}",
        hit_30.distance_m
    );

    // 2) Steep >80° mortar shot (300 m, ~84.3°): 10 m before target arc_z ~ 100 m;
    // a 120 m tall 1 m wall at x=1990 must hit exact near entry face a=290.0 (not exit face 291.0).
    let wall_120m = dsm_from_cells(4096, &[(1990, 2000, 120.0)]);
    let sol_steep = solve_with_terrain_and_dsm(
        &mortar,
        &flat4k,
        Some(&wall_120m),
        Vec3::new(1700.0, 2000.5, 0.0),
        Vec3::new(2000.0, 2000.5, 0.0),
        options(ArcMode::High),
    )
    .expect("steep mortar solution");
    assert!(
        sol_steep.elevation_degrees > 80.0,
        "expected >80° steep arc, got {}",
        sol_steep.elevation_degrees
    );
    let hit_steep = sol_steep.collision.expect("steep >80° wall hit");
    assert_eq!(hit_steep.kind, CollisionKind::Building);
    assert!(
        (hit_steep.distance_m - 290.0).abs() < 1e-6,
        "descending >80° wall strike must report near entry face a=290.0, got {}",
        hit_steep.distance_m
    );
    // Thin 1 m wall must also survive max-pooling into the profile.
    assert!(
        sol_steep.profile.iter().any(|p| p.building_agl >= 120.0),
        "1 m wall must appear in profile building_agl"
    );
}

#[test]
fn dsm_earliest_strike_arbitrates_between_building_and_terrain_ridge() {
    // 1024 m map with a 40 m tall terrain ridge at x = 600 m (100 m east of x=500).
    let res = 513usize;
    let mut data = vec![0u16; res * res];
    for row in 0..res {
        for col in 0..res {
            let x = col as f64 * (1024.0 / (res - 1) as f64);
            if (x - 600.0).abs() <= 10.0 {
                data[row * res + col] = (40.0 / 100.0 * 65535.0) as u16;
            }
        }
    }
    let ridge_map = Heightmap::new(res, 1024.0, 100.0, data).expect("ridge map");
    let tow = weapon("atgm_tow");
    let launcher = Vec3::new(400.0, 500.5, 1.8);
    let target = Vec3::new(800.0, 500.5, 2.0);

    // Case 1: 30 m building at x=500 (distance 100 m) is closer than ridge at x=600 (distance 200 m).
    let near_bldg = dsm_from_cells(1024, &[(500, 500, 30.0)]);
    let sol1 = solve_with_terrain_and_dsm(&tow, &ridge_map, Some(&near_bldg), launcher, target, options(ArcMode::Low))
        .expect("tow sol1");
    let hit1 = sol1.collision.expect("hit1");
    assert_eq!(hit1.kind, CollisionKind::Building);
    assert!((hit1.distance_m - 100.0).abs() < 1.0);

    let los1 = check_direct_los_with_dsm(
        &ridge_map,
        Some(&near_bldg),
        Vec2::new(400.0, 500.5),
        1.8,
        Vec2::new(800.0, 500.5),
        2.0,
    );
    assert!(!los1.exposed);
    assert_eq!(los1.crest_kind, Some(CollisionKind::Building));
    assert!((los1.crest_z.expect("crest_z") - 30.0).abs() < 1e-3);

    // Case 2: 30 m building at x=700 (distance 300 m) is behind ridge at x=600 (distance 200 m).
    let far_bldg = dsm_from_cells(1024, &[(700, 500, 30.0)]);
    let sol2 = solve_with_terrain_and_dsm(&tow, &ridge_map, Some(&far_bldg), launcher, target, options(ArcMode::Low))
        .expect("tow sol2");
    let hit2 = sol2.collision.expect("hit2");
    assert_eq!(hit2.kind, CollisionKind::Terrain);
    assert!(hit2.distance_m < 210.0);

    let los2 = check_direct_los_with_dsm(
        &ridge_map,
        Some(&far_bldg),
        Vec2::new(400.0, 500.5),
        1.8,
        Vec2::new(800.0, 500.5),
        2.0,
    );
    assert!(!los2.exposed);
    assert_eq!(los2.crest_kind, Some(CollisionKind::Terrain));
}

#[test]
fn dsm_rooftop_shots_avoid_self_collision_while_preserving_profile_roof_height() {
    let flat = Heightmap::new(513, 1024.0, 100.0, vec![0; 513 * 513]).expect("flat");
    // Two 12.0 m flat-roofed buildings: one under launcher (x=200..220, y=500..520), one under target (x=600..620, y=500..520).
    let mut cells = Vec::new();
    for x in 200..220 {
        for y in 500..520 {
            cells.push((x, y, 12.0));
        }
    }
    for x in 600..620 {
        for y in 500..520 {
            cells.push((x, y, 12.0));
        }
    }
    let dsm = dsm_from_cells(1024, &cells);

    // Bare terrain slope must remain completely unaffected (0.0°).
    assert_eq!(flat.slope_along_azimuth_deg(200.0, 510.0, 90.0, 2.5), 0.0);

    // Mortar on rooftop (muzzle_height = 0, launcher_offset = 12.0) firing to rooftop target (offset = 12.0).
    let mortar = weapon("mortar_m252");
    let mut opts = options(ArcMode::High);
    opts.target_height_offset_m = 12.0;
    let sol_mortar = solve_with_terrain_and_dsm(
        &mortar,
        &flat,
        Some(&dsm),
        Vec3::new(210.0, 510.0, 12.0),
        Vec3::new(610.0, 510.0, 0.0),
        opts,
    )
    .expect("rooftop mortar");
    assert!(
        sol_mortar.collision.is_none(),
        "rooftop-to-rooftop mortar must not self-collide: {:?}",
        sol_mortar.collision
    );
    assert!(
        sol_mortar.profile[0].building_agl >= 12.0,
        "profile[0] must keep rooftop building height (no 3 m notch)"
    );
    assert!(
        sol_mortar.profile.last().expect("last").building_agl >= 12.0,
        "profile.last() must keep target rooftop building height (no 3 m notch)"
    );

    // Flat-fire ATGM on rooftop (muzzle 1.8 m above 12 m roof -> z=13.8) firing to ground target (z=2.0).
    let tow = weapon("atgm_tow");
    let mut tow_opts = options(ArcMode::Low);
    tow_opts.target_height_offset_m = 2.0;
    let sol_tow = solve_with_terrain_and_dsm(
        &tow,
        &flat,
        Some(&dsm),
        Vec3::new(210.0, 510.0, 13.8),
        Vec3::new(400.0, 510.0, 0.0),
        tow_opts,
    )
    .expect("rooftop tow");
    assert!(
        sol_tow.collision.is_none(),
        "rooftop ATGM must clear its own flat roof: {:?}",
        sol_tow.collision
    );
    assert!(sol_tow.profile[0].building_agl >= 12.0);
}

#[test]
fn dsm_batched_powered_missile_clearance_is_fast_and_accurate() {
    let flat4k = Heightmap::new(1025, 4096.0, 100.0, vec![0; 1025 * 1025]).expect("flat 4k");
    // Place 500 m of dense buildings along the ray with a tall 45 m tower at x=1500.
    let mut cells = Vec::new();
    for x in 1100..1600 {
        let h = if x == 1500 { 45.0 } else { 10.0 };
        cells.push((x, 2000, h));
    }
    let dsm = dsm_from_cells(4096, &cells);
    let stinger = weapon("static_stinger");
    assert!(stinger.is_powered_ballistic());

    let t0 = Instant::now();
    let sol = solve_with_terrain_and_dsm(
        &stinger,
        &flat4k,
        Some(&dsm),
        Vec3::new(1000.0, 2000.5, 1.5),
        Vec3::new(2500.0, 2000.5, 0.0),
        options(ArcMode::Low),
    )
    .expect("powered SAM dsm solution");
    assert!(
        t0.elapsed().as_millis() < 50,
        "batched powered SAM DSM check took {:?}",
        t0.elapsed()
    );
    assert!(sol.profile.iter().any(|p| p.building_agl >= 45.0));
}

#[test]
fn dsm_corner_grazing_uses_cell_center_elevation_on_sloped_terrain() {
    // Sloped terrain rising +100 m along +X over 1024 m.
    let res = 513usize;
    let mut data = vec![0u16; res * res];
    for row in 0..res {
        for col in 0..res {
            data[row * res + col] = ((col as f64 / (res - 1) as f64) * 65535.0) as u16;
        }
    }
    let sloped = Heightmap::new(res, 1024.0, 100.0, data).expect("sloped");
    let dsm = dsm_from_cells(1024, &[(512, 512, 10.0)]);
    let los = check_direct_los_with_dsm(
        &sloped,
        Some(&dsm),
        Vec2::new(400.0, 400.0),
        1.8,
        Vec2::new(624.0, 624.0),
        1.8,
    );
    assert!(!los.exposed);
    assert_eq!(los.crest_kind, Some(CollisionKind::Building));
    let expected_center_z = sloped.elevation_at(512.5, 512.5) + 10.0;
    assert!(
        (los.crest_z.expect("crest_z") - expected_center_z).abs() < 1e-6,
        "expected cell-center surface_z {expected_center_z}, got {:?}",
        los.crest_z
    );
}
