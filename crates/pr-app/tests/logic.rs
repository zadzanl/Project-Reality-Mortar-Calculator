//! Everything in the app that is not drawing.

use eframe::egui::{pos2, vec2, Rect};
use pr_app::arsenal::offered;
use pr_app::cli;
use pr_app::contours::contour_image;
use pr_app::fire::{arc_for, radio_call, tilt_hint, MortarGravity, Setup};
use pr_app::library::load_map;
use pr_app::mission::{Mission, SalvoTracker, Target, TargetTag, MAX_TARGETS};
use pr_app::view::{MapView, MAX_ZOOM};
use pr_assets::MapPack;
use pr_core::{
    ArcMode, Heightmap, MapCatalog, MapInfo, NearObstacle, Vec2, WeaponCategory, WeaponProfile,
    WeaponsConfig, PROJECT_GRAVITY, PR_GAME_GRAVITY,
};

fn weapon(id: &str) -> WeaponProfile {
    WeaponsConfig::load_default()
        .expect("weapons")
        .by_id(id)
        .expect(id)
        .clone()
}

fn setup(weapon: &WeaponProfile) -> Setup<'_> {
    Setup {
        weapon,
        arc: weapon.default_arc(),
        mortar_gravity: MortarGravity::Project,
        pitch_offset_deg: 0.0,
        near_obstacle: None,
    }
}

/// 1 km square, 300 m height range, the same height everywhere (50 m).
fn flat() -> Heightmap {
    Heightmap::new(3, 1000.0, 300.0, vec![10_923; 9]).expect("flat")
}

/// 1 km square rising steadily eastwards from 0 to 100 m.
fn ramp() -> Heightmap {
    let data = (0..11 * 11).map(|i| (i % 11) as u16 * 6553).collect();
    Heightmap::new(11, 1000.0, 100.0, data).expect("ramp")
}

/// Flat at sea level with a 300 m wall down the middle.
fn wall() -> Heightmap {
    let data = (0..11 * 11)
        .map(|i| if i % 11 == 5 { u16::MAX } else { 0 })
        .collect();
    Heightmap::new(11, 1000.0, 300.0, data).expect("wall")
}

fn target(x: f64, y: f64) -> Target {
    Target {
        at: Vec2::new(x, y),
        offset_m: 0.0,
        tag: None,
    }
}

fn canvas() -> Rect {
    Rect::from_min_size(pos2(100.0, 50.0), vec2(800.0, 600.0))
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.01
}

#[test]
fn a_fitted_view_shows_the_whole_map_in_the_middle() {
    let view = MapView::fit(1000.0, canvas());
    let top_left = view.to_screen(canvas(), Vec2::new(0.0, 0.0));
    let bottom_right = view.to_screen(canvas(), Vec2::new(1000.0, 1000.0));
    assert_eq!(top_left, pos2(200.0, 50.0));
    assert_eq!(bottom_right, pos2(800.0, 650.0));
}

#[test]
fn zooming_keeps_the_ground_under_the_pointer() {
    let view = MapView::fit(1000.0, canvas());
    let anchor = pos2(300.0, 200.0);
    let before = view.to_world(canvas(), anchor);
    let after = view
        .zoomed(canvas(), anchor, 3.0, 1000.0)
        .to_world(canvas(), anchor);
    assert!(close(before.x, after.x) && close(before.y, after.y), "{after:?}");
}

#[test]
fn zoom_stops_at_sensible_limits() {
    let view = MapView::fit(1000.0, canvas());
    let centre = canvas().center();
    assert_eq!(view.zoomed(canvas(), centre, 1e6, 1000.0).zoom, MAX_ZOOM);
    assert!(close(view.zoomed(canvas(), centre, 1e-6, 1000.0).zoom, 0.3));
}

#[test]
fn panning_carries_the_map_with_the_pointer() {
    let view = MapView::fit(1000.0, canvas());
    let spot = Vec2::new(400.0, 400.0);
    let moved = view.panned(vec2(30.0, -12.0), 1000.0);
    let shift = moved.to_screen(canvas(), spot) - view.to_screen(canvas(), spot);
    assert!((shift - vec2(30.0, -12.0)).length() < 0.01, "{shift:?}");
}

#[test]
fn aiming_places_the_first_target_then_moves_the_active_one() {
    let mut mission = Mission::default();
    mission.aim_at(Vec2::new(1.0, 2.0));
    mission.aim_at(Vec2::new(3.0, 4.0));
    assert_eq!(mission.targets, vec![target(3.0, 4.0)]);
}

#[test]
fn added_targets_become_active_and_the_list_is_capped() {
    let mut mission = Mission::default();
    for n in 0..MAX_TARGETS + 2 {
        let added = mission.add_target(Vec2::new(n as f64, 0.0));
        assert_eq!(added, n < MAX_TARGETS);
    }
    assert_eq!(mission.targets.len(), MAX_TARGETS);
    assert_eq!(mission.active, MAX_TARGETS - 1);
}

#[test]
fn removing_a_target_keeps_the_same_one_selected() {
    let mut mission = Mission::default();
    for x in [10.0, 20.0, 30.0] {
        mission.add_target(Vec2::new(x, 0.0));
    }
    mission.remove(0);
    assert_eq!(mission.active_target(), Some(&target(30.0, 0.0)));
    mission.remove(mission.active);
    assert_eq!(mission.active_target(), Some(&target(20.0, 0.0)));
    mission.remove(5); // out of range is ignored
    mission.remove(0);
    assert_eq!(mission.active_target(), None);
}

#[test]
fn a_line_spreads_rounds_evenly_between_the_end_targets() {
    let mut mission = Mission::default();
    mission.add_target(Vec2::new(0.0, 100.0));
    mission.add_target(Vec2::new(400.0, 100.0));
    mission.line(5);
    let xs: Vec<f64> = mission.targets.iter().map(|t| t.at.x).collect();
    assert_eq!(xs, vec![0.0, 100.0, 200.0, 300.0, 400.0]);
    assert_eq!(mission.active, 0);
}

#[test]
fn offered_weapons_follow_the_maps_factions_and_vehicles() {
    let weapons = WeaponsConfig::load_default().expect("weapons");
    let maps = MapCatalog::load_default().expect("maps");
    let info = maps.get("fallujah_west").expect("map");
    let grenadiers = offered(&weapons.weapons, Some(info), WeaponCategory::Grenadier, false);
    assert!(!grenadiers.is_empty());
    assert!(grenadiers
        .iter()
        .all(|w| w.factions.iter().any(|f| info.factions.contains(f))));
    let vehicles = offered(&weapons.weapons, Some(info), WeaponCategory::Vehicle, false);
    assert!(vehicles.iter().all(|w| info.vehicle_weapons.contains(&w.id)));
    let every = offered(&weapons.weapons, Some(info), WeaponCategory::Grenadier, true);
    assert!(every.len() > grenadiers.len());
}

#[test]
fn only_mortars_follow_the_gravity_switch() {
    let mortar = weapon("mortar_m252");
    let rifle = weapon("gl_m16a4");
    assert_eq!(MortarGravity::default(), MortarGravity::Game);
    assert_eq!(setup(&mortar).base_gravity(), PROJECT_GRAVITY);
    let game = Setup {
        mortar_gravity: MortarGravity::default(),
        ..setup(&mortar)
    };
    assert_eq!(game.base_gravity(), PR_GAME_GRAVITY);
    assert_eq!(setup(&rifle).base_gravity(), PR_GAME_GRAVITY);
}

#[test]
fn a_shot_due_east_reads_ninety_degrees() {
    let mortar = weapon("mortar_m252");
    let shot = setup(&mortar).solve(&flat(), Vec2::new(100.0, 500.0), 0.0, &target(600.0, 500.0));
    let solution = shot.solution.as_ref().expect("in range");
    assert!(close(solution.azimuth_deg, 90.0) && close(solution.distance, 500.0));
    assert!(close(shot.ground_m, 50.0) && solution.collision.is_none());
    let call = radio_call(2, "F8-2", &mortar, &shot);
    assert!(call.starts_with("T2 [F8-2] | AZ 90.0° | EL "), "{call}");
    assert!(call.contains(" mil (") && call.contains("| D 500 m | TOF "), "{call}");
}

#[test]
fn a_ridge_in_the_way_is_called_out() {
    let rifle = weapon("gl_m16a4");
    let shot = setup(&rifle).solve(&wall(), Vec2::new(400.0, 500.0), 0.0, &target(600.0, 500.0));
    let call = radio_call(1, "F8-2", &rifle, &shot);
    assert!(call.contains("| BLOCKED at "), "{call}");
    assert!(call.contains("| SIGHT "), "{call}");
}

#[test]
fn standing_muzzle_height_clears_a_small_swell_on_flat_ground() {
    // 1000 m square with a 0.6 m gentle swell at x = 500 m (halfway along a 100 m shot).
    let swell_u16 = ((0.6 / 100.0) * 65535.0) as u16;
    let data = (0..101 * 101)
        .map(|i| if (49..=51).contains(&(i % 101)) { swell_u16 } else { 0 })
        .collect();
    let ground = Heightmap::new(101, 1000.0, 100.0, data).expect("swell");
    let rifle = weapon("gl_m16a4");
    let shot = setup(&rifle).solve(&ground, Vec2::new(450.0, 500.0), 0.0, &target(550.0, 500.0));
    let solution = shot.solution.expect("in range");
    assert!(
        solution.collision.is_none(),
        "1.5 m standing muzzle should clear a 0.6 m swell: {:?}",
        solution.collision
    );
}

#[test]
fn an_impossible_shot_says_why() {
    let rifle = weapon("gl_m16a4");
    let shot = setup(&rifle).solve(&flat(), Vec2::new(0.0, 0.0), 0.0, &target(900.0, 900.0));
    let call = radio_call(1, "M13-3", &rifle, &shot);
    assert!(call.contains("NO SOLUTION"), "{call}");
}

#[test]
fn vehicle_weapons_pick_up_the_slope_they_sit_on() {
    let hmmwv = weapon("hmmwv_mk_19");
    let tuned = Setup {
        pitch_offset_deg: 1.0,
        ..setup(&hmmwv)
    };
    let shot = tuned.solve(&ramp(), Vec2::new(300.0, 500.0), 0.0, &target(400.0, 500.0));
    let solution = shot.solution.expect("in range");
    // A 10 % grade is 5.71 degrees, plus the manual degree.
    assert!(close(solution.chassis_pitch_deg, 6.71), "{}", solution.chassis_pitch_deg);
}

#[test]
fn the_arc_choice_is_limited_to_what_the_weapon_allows() {
    let mortar = weapon("mortar_m252");
    let rifle = weapon("gl_m16a4");
    assert_eq!(arc_for(&mortar, Some(ArcMode::Low)), ArcMode::High);
    assert_eq!(arc_for(&rifle, Some(ArcMode::High)), ArcMode::High);
    assert_eq!(arc_for(&rifle, None), ArcMode::Low);
}

#[test]
fn a_tilted_truck_that_cannot_fire_says_the_ground_is_why() {
    let technical = weapon("rocket_technical_ub_32_57_mm");
    // Facing up a 10 % grade, the pods would have to point below their limit.
    let shot = setup(&technical).solve(&ramp(), Vec2::new(300.0, 500.0), 0.0, &target(390.0, 500.0));
    assert!(shot.solution.is_err());
    let hint = tilt_hint(&shot).expect("hint");
    assert!(hint.contains("tilts your vehicle +6°"), "{hint}");

    let level = setup(&technical).solve(&flat(), Vec2::new(300.0, 500.0), 0.0, &target(310.0, 500.0));
    assert!(level.solution.is_err());
    assert_eq!(tilt_hint(&level), None, "flat ground is not to blame");
}

#[test]
fn flat_ground_has_no_contour_lines() {
    let image = contour_image(&flat(), 64, false);
    assert!(image.pixels().iter().all(|p| p.a() == 0));
}

#[test]
fn contour_map_uses_v1_hypsometric_ramp_with_black_index_lines() {
    let image = contour_image(&ramp(), 200, true);
    let row = &image.pixels()[..200];
    let sample = |x: usize| {
        assert_ne!(row[x], eframe::egui::Color32::BLACK, "unexpected black line at x={x}");
        row[x]
    };
    let low = sample(2);
    let mid_low = sample(66);
    let mid_high = sample(132);
    let high = sample(197);

    assert!(low.b() > low.r() && low.b() > low.g(), "expected blue at low: {low:?}");
    assert!(
        mid_low.g() > mid_low.r() && mid_low.g() > mid_low.b(),
        "expected green at mid-low: {mid_low:?}"
    );
    assert!(
        mid_high.r() > 180 && mid_high.g() > 180 && mid_high.b() < 40,
        "expected yellow at mid-high: {mid_high:?}"
    );
    assert!(high.r() > high.g() && high.r() > high.b(), "expected red at high: {high:?}");
    assert!(row.contains(&eframe::egui::Color32::BLACK), "expected heavy black index lines");
}

#[test]
fn a_slope_gets_a_line_every_five_metres_and_a_heavy_one_every_fifteen() {
    let image = contour_image(&ramp(), 200, true);
    let row = &image.pixels()[..200];
    let is_line = |x: usize| {
        let px = row[x];
        if px == eframe::egui::Color32::BLACK {
            return true;
        }
        if x == 0 || x + 1 >= row.len() {
            return false;
        }
        let prev = row[x - 1];
        let next = row[x + 1];
        let dist = |c: fn(eframe::egui::Color32) -> u8| {
            let mid = (i32::from(c(prev)) + i32::from(c(next))) / 2;
            (i32::from(c(px)) - mid).abs()
        };
        dist(|p| p.r()) + dist(|p| p.g()) + dist(|p| p.b()) > 25
    };
    let count_runs = |pred: &dyn Fn(usize) -> bool| -> usize {
        let mut runs = 0;
        let mut inside = false;
        for x in 0..row.len() {
            let hit = pred(x);
            if hit && !inside {
                runs += 1;
            }
            inside = hit;
        }
        runs
    };
    let line_runs = count_runs(&is_line);
    let heavy_runs = count_runs(&|x| row[x] == eframe::egui::Color32::BLACK);
    assert!((18..=20).contains(&line_runs), "{line_runs}");
    assert_eq!(heavy_runs, 6, "lines at 15, 30, 45, 60, 75 and 90 m");
    assert!(contour_image(&flat(), 0, true).pixels().is_empty());
}

#[test]
fn a_scripted_shot_can_be_given_on_the_command_line() {
    let line = "--map fallujah_west --weapon gl_m79 --launcher D6-7 --target F8-2 --target G9-5";
    let args = cli::parse(line.split(' ').map(str::to_owned)).expect("parses");
    assert_eq!(args.map.as_deref(), Some("fallujah_west"));
    assert_eq!(args.weapon.as_deref(), Some("gl_m79"));
    assert_eq!(args.launcher.map(|g| g.to_string()).as_deref(), Some("D6-7"));
    assert_eq!(args.targets.len(), 2);
    assert!(!args.compact);
    let small = cli::parse(["--compact", "--map", "muttrah_city_2"].map(str::to_owned));
    let small = small.expect("parses");
    assert!(small.compact && small.map.as_deref() == Some("muttrah_city_2"));
    for bad in ["--launcher Z99-1", "--nonsense 1", "--map", "--size wide"] {
        assert!(cli::parse(bad.split(' ').map(str::to_owned)).is_err(), "{bad}");
    }
}

#[test]
fn a_packed_map_loads_with_its_image_and_terrain() {
    let mut webp = Vec::new();
    image_webp::WebPEncoder::new(&mut webp)
        .encode(&[90; 8 * 8 * 3], 8, 8, image_webp::ColorType::Rgb8)
        .expect("encodes");
    let pack = MapPack {
        resolution: 3,
        heights: vec![u16::MAX / 2; 9],
        minimap: webp,
    };
    let folder = std::env::temp_dir().join(format!("pr-app-test-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("folder");
    std::fs::write(folder.join("tiny.prmap"), pack.encode().expect("encode")).expect("write");
    let info = MapInfo {
        size: 1024.0,
        height_scale: 200.0,
        resolution: 3,
        water_level: Some(120.0),
        factions: Vec::new(),
        vehicle_weapons: Vec::new(),
    };
    let loaded = load_map(&folder, "tiny", &info);
    let missing = load_map(&folder, "absent", &info);
    std::fs::remove_dir_all(&folder).expect("cleanup");

    let loaded = loaded.expect("loads");
    assert_eq!(loaded.minimap.resolution(), [8, 8]);
    assert!(close(loaded.ground.elevation_at(512.0, 512.0), 120.0), "water level");
    assert!(missing.is_err());
}

#[test]
fn memory_provider_feeds_available_maps_and_async_loader() {
    use std::sync::Arc;
    use pr_app::library::{available_maps, Loader};
    use pr_assets::{MapProvider, MemoryMapProvider};

    let mut webp = Vec::new();
    image_webp::WebPEncoder::new(&mut webp)
        .encode(&[40; 8 * 8 * 3], 8, 8, image_webp::ColorType::Rgb8)
        .expect("encodes");
    let pack = MapPack {
        resolution: 3,
        heights: vec![10_000; 9],
        minimap: webp,
    };
    let mut mem = MemoryMapProvider::default();
    mem.insert("fallujah_west", pack.encode().expect("encode"));
    mem.insert("not_in_catalog", pack.encode().expect("encode"));

    let catalog = MapCatalog::load_default().expect("catalog");
    let provider: Arc<dyn MapProvider> = Arc::new(mem);
    assert_eq!(available_maps(provider.as_ref(), &catalog), vec!["fallujah_west"]);

    let ctx = eframe::egui::Context::default();
    let mut loader = Loader::default();
    let info = MapInfo {
        size: 1024.0,
        height_scale: 163.84,
        resolution: 3,
        water_level: None,
        factions: Vec::new(),
        vehicle_weapons: Vec::new(),
    };
    loader.start(&ctx, &provider, "fallujah_west".to_owned(), info);
    let loaded = loader.poll().expect("ready immediately").expect("decodes");
    assert_eq!(loaded.name, "fallujah_west");
    assert_eq!(loaded.minimap.resolution(), [8, 8]);
}

#[test]
fn grid_picker_walks_column_row_keypad_and_optional_sub() {
    use pr_app::keypad::{GridPicker, PickerStep, PickerTarget};

    let mut picker = GridPicker::default();
    assert!(!picker.open);
    picker.open_for(PickerTarget::Launcher, None);
    assert!(picker.open);
    assert_eq!(picker.target, PickerTarget::Launcher);
    assert_eq!(picker.step, PickerStep::Column);
    assert_eq!(picker.preview(), "__-_");

    // Invalid inputs are ignored without corrupting state.
    assert!(picker.pick_column('Z').is_none());
    assert_eq!(picker.step, PickerStep::Column);
    assert!(picker.pick_row(0).is_none());
    assert!(picker.pick_row(14).is_none());
    assert!(picker.pick_keypad(0).is_none());
    assert!(picker.pick_keypad(10).is_none());

    // Valid 3-tap sequence advances automatically and yields D6-7.
    assert!(picker.pick_column('d').is_none());
    assert_eq!(picker.column, Some('D'));
    assert_eq!(picker.step, PickerStep::Row);
    assert!(picker.pick_row(6).is_none());
    assert_eq!(picker.row, Some(6));
    assert_eq!(picker.step, PickerStep::Keypad);
    let grid = picker.pick_keypad(7).expect("D6-7");
    assert_eq!(grid.to_string(), "D6-7");
    assert_eq!(picker.preview(), "D6-7");

    // Optional sub-keypad refinement yields D6-7-3 and clears back to D6-7.
    picker.editing_sub = true;
    let refined = picker.pick_keypad(3).expect("D6-7-3");
    assert_eq!(refined.to_string(), "D6-7-3");
    assert!(!picker.editing_sub);
    assert_eq!(picker.clear_sub().expect("D6-7").to_string(), "D6-7");

    picker.close();
    assert!(!picker.open);
}

#[test]
fn spotter_correction_shifts_target_relative_to_firing_azimuth() {
    let mut mission = Mission {
        launcher: Some(Vec2::new(200.0, 500.0)),
        ..Mission::default()
    };
    // Shooting due East (+X): ADD pushes +X, RIGHT looking East pushes South (+Y).
    mission.add_target(Vec2::new(500.0, 500.0));
    assert!(mission.shift_active_relative(50.0, 25.0, 1000.0));
    let moved = mission.active_target().unwrap().at;
    assert!(close(moved.x, 550.0) && close(moved.y, 525.0), "{moved:?}");

    // Shooting due North (-Y): DROP pulls South (+Y), LEFT pushes West (-X).
    mission.targets[0].at = Vec2::new(200.0, 200.0);
    assert!(mission.shift_active_relative(-40.0, -30.0, 1000.0));
    let moved = mission.active_target().unwrap().at;
    assert!(close(moved.x, 170.0) && close(moved.y, 240.0), "{moved:?}");

    // Clamps cleanly to map bounds.
    assert!(mission.shift_active_relative(5000.0, 0.0, 1000.0));
    let clamped = mission.active_target().unwrap().at;
    assert!(clamped.x >= 0.0 && clamped.x <= 1000.0 && clamped.y >= 0.0 && clamped.y <= 1000.0);
}

#[test]
fn target_tags_and_splash_spaced_auto_sheaf() {
    let mut mission = Mission::default();
    mission.add_target(Vec2::new(100.0, 100.0));
    mission.toggle_active_tag(TargetTag::Fob);
    assert_eq!(mission.active_target().unwrap().code(1), "T1 FOB");
    // Toggling the same tag again clears it.
    mission.toggle_active_tag(TargetTag::Fob);
    assert_eq!(mission.active_target().unwrap().code(1), "T1");

    mission.toggle_active_tag(TargetTag::Roof);
    mission.add_target(Vec2::new(250.0, 100.0));
    mission.toggle_active_tag(TargetTag::Tow);
    // 150 m span at 30 m splash spacing -> 6 evenly spaced targets (0, 30, 60, 90, 120, 150).
    mission.line_by_spacing(30.0);
    assert_eq!(mission.targets.len(), 6);
    assert_eq!(mission.targets[0].tag, Some(TargetTag::Roof));
    assert_eq!(mission.targets[5].tag, Some(TargetTag::Tow));
    assert_eq!(mission.targets[2].tag, None);
    assert!(close(mission.targets[3].at.x, 190.0));
}

#[test]
fn salvo_tracker_handles_multiple_salvos_and_prunes_after_splash() {
    let mut tracker = SalvoTracker::default();
    tracker.fire(10.0, 18.5, "T1 FOB".to_owned());
    assert_eq!(tracker.active()[0].tof_s, 18.5);
    tracker.fire(12.0, 22.0, "T2".to_owned());
    assert_eq!(tracker.active().len(), 2);
    assert!(close(tracker.active()[0].remaining_s(20.0), 8.5));
    assert!(close(tracker.active()[1].remaining_s(20.0), 14.0));

    // At t = 29.5 s, T1 impacted 1 s ago (still within 2 s SPLASH hold).
    tracker.prune(29.5);
    assert_eq!(tracker.active().len(), 2);
    assert!(tracker.active()[0].remaining_s(29.5) < 0.0);

    // At t = 31.0 s, T1 is > 2 s past splash and pruned; T2 remains in flight.
    tracker.prune(31.0);
    assert_eq!(tracker.active().len(), 1);
    assert_eq!(tracker.active()[0].label, "T2");
}

#[test]
fn near_obstacle_blocks_low_arc_and_clears_high_arc_with_radio_warning() {
    let wall_20m = Some(NearObstacle {
        distance_m: 20.0,
        height_m: 12.0,
    });
    let rifle = weapon("gl_m16a4");
    let low_setup = Setup {
        near_obstacle: wall_20m,
        ..setup(&rifle)
    };
    let low_shot = low_setup.solve(&flat(), Vec2::new(100.0, 500.0), 0.0, &target(300.0, 500.0));
    let low_obs = low_shot.obstacle.expect("obstacle checked");
    assert!(!low_obs.clears && low_obs.clearance_m < 0.0, "{low_obs:?}");
    let call = radio_call(1, "FOB C6-4", &rifle, &low_shot);
    assert!(call.contains("| OBSTACLE at 20 m"), "{call}");

    let mortar = weapon("mortar_m252");
    let high_setup = Setup {
        near_obstacle: wall_20m,
        ..setup(&mortar)
    };
    let high_shot = high_setup.solve(&flat(), Vec2::new(100.0, 500.0), 0.0, &target(500.0, 500.0));
    let high_obs = high_shot.obstacle.expect("obstacle checked");
    assert!(high_obs.clears && high_obs.clearance_m > 30.0, "{high_obs:?}");
}

#[test]
fn offered_for_layer_filters_mortars_and_vehicles_by_selected_layer() {
    use pr_app::arsenal::offered_for_layer;
    use pr_assets::load_default_dod_catalog;

    let weapons = WeaponsConfig::load_default().expect("weapons");
    let maps = MapCatalog::load_default().expect("maps");
    let dod = load_default_dod_catalog().expect("dod");

    // Fallujah West (1 km): no mortars offered when filtering by layer, but Rocket Technical IS offered on INS 64.
    let fallujah = maps.get("fallujah_west").unwrap();
    let fallujah_aas = dod.layer("fallujah_west", Some("gpm_cq/64")).unwrap();
    let fallujah_ins = dod.layer("fallujah_west", Some("gpm_insurgency/64")).unwrap();
    assert!(offered_for_layer(&weapons.weapons, Some(fallujah), Some(fallujah_aas), WeaponCategory::Mortar, false).is_empty());
    assert!(offered_for_layer(&weapons.weapons, Some(fallujah), Some(fallujah_aas), WeaponCategory::Rocket, false).is_empty());
    assert_eq!(
        offered_for_layer(&weapons.weapons, Some(fallujah), Some(fallujah_ins), WeaponCategory::Rocket, false).len(),
        1
    );
    // Checking "All factions' weapons" restores all 4 mortar profiles.
    assert_eq!(
        offered_for_layer(&weapons.weapons, Some(fallujah), Some(fallujah_aas), WeaponCategory::Mortar, true).len(),
        4
    );
}

#[test]
fn every_layer_offered_weapon_is_available_and_solves_cleanly() {
    use pr_app::arsenal::{offered_for_layer, CATEGORIES};
    use pr_assets::load_default_dod_catalog;
    use pr_core::{range_envelope, solve_firing_solution, SolveOptions, Vec3};

    let weapons = WeaponsConfig::load_default().expect("weapons");
    let maps = MapCatalog::load_default().expect("maps");
    let dod = load_default_dod_catalog().expect("dod");

    let mut pairs_checked = 0usize;
    for (map_id, layers) in &dod.maps {
        let info = maps.get(map_id).expect(map_id);
        for layer in layers {
            for (category, _) in CATEGORIES {
                let list = offered_for_layer(&weapons.weapons, Some(info), Some(layer), category, false);
                for weapon in &list {
                    assert!(
                        layer.is_weapon_available(weapon),
                        "{map_id} {}: offered unavailable {}",
                        layer.id,
                        weapon.id
                    );
                }
                if let Some(first) = list.first() {
                    let (near, far) = range_envelope(first, PR_GAME_GRAVITY).expect("envelope");
                    let mid = 0.5 * (near + far);
                    let sol = solve_firing_solution(
                        first,
                        Vec3::new(0.0, 0.0, 0.0),
                        Vec3::new(mid, 0.0, 0.0),
                        SolveOptions {
                            arc: first.default_arc(),
                            base_gravity: PR_GAME_GRAVITY,
                            ..Default::default()
                        },
                    );
                    assert!(sol.is_ok(), "{map_id} {} {}: {sol:?}", layer.id, first.id);
                    pairs_checked += 1;
                }
            }
        }
    }
    assert!(pairs_checked > 1000, "checked {pairs_checked} layer/category defaults");
}

#[test]
fn shot_computes_defilade_and_exposed_direct_los() {
    let mortar = weapon("mortar_m252");
    let open = setup(&mortar).solve(&flat(), Vec2::new(100.0, 500.0), 0.0, &target(700.0, 500.0));
    assert!(open.los.exposed, "flat ground has direct LOS");

    // 300 m ridge down the middle shields direct LOS while 81 mm mortar sails over it.
    let shielded = setup(&mortar).solve(&wall(), Vec2::new(100.0, 500.0), 0.0, &target(900.0, 500.0));
    assert!(!shielded.los.exposed, "ridge must shield launcher in defilade");
    assert!(
        shielded.solution.as_ref().is_ok_and(|s| s.collision.is_none()),
        "high-arc mortar should clear 300 m wall at 800 m"
    );
}

#[test]
fn atgm_radio_call_reports_signed_pitch_and_los_clearance() {
    let tow = weapon("atgm_tow");
    let clear = setup(&tow).solve(&flat(), Vec2::new(100.0, 500.0), 0.0, &target(700.0, 500.0));
    let call = radio_call(1, "F8-2", &tow, &clear);
    assert!(call.contains("| PITCH +0.0° |"), "{call}");
    assert!(call.contains("| LOS CLEAR"), "{call}");

    let blocked = setup(&tow).solve(&wall(), Vec2::new(100.0, 500.0), 0.0, &target(900.0, 500.0));
    let blocked_call = radio_call(1, "H8-2", &tow, &blocked);
    assert!(blocked_call.contains("| LOS BLOCKED at "), "{blocked_call}");
}

#[test]
fn mortar_drum_and_horizon_dial_projection_match_in_game_scales() {
    use pr_app::dial::{deg_to_y, mil_to_y, pitch_to_y};

    let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(260.0, 132.0));
    let center_mil = 1_333.333_333_3;

    // Center mil sits dead-center; 75° aligns identically with 1333.333 mils on 6400-mil tubes.
    assert!((mil_to_y(rect, center_mil, center_mil) - rect.center().y).abs() < 1e-4);
    assert!((deg_to_y(rect, center_mil, 75.0) - rect.center().y).abs() < 1e-3);
    // Ticks increase downward: 1200 above 1300 above 1400.
    let y1200 = mil_to_y(rect, center_mil, 1200.0);
    let y1300 = mil_to_y(rect, center_mil, 1300.0);
    let y1400 = mil_to_y(rect, center_mil, 1400.0);
    assert!(y1200 < y1300 && y1300 < y1400, "{y1200} {y1300} {y1400}");
    // 70° == 1244.44 mil and 80° == 1422.22 mil align identically across scales.
    assert!((deg_to_y(rect, center_mil, 70.0) - mil_to_y(rect, center_mil, 6400.0 * 70.0 / 360.0)).abs() < 1e-3);
    assert!((deg_to_y(rect, center_mil, 80.0) - mil_to_y(rect, center_mil, 6400.0 * 80.0 / 360.0)).abs() < 1e-3);

    // Horizon viewport maps positive pitch above horizon (smaller screen y).
    let y_horiz = pitch_to_y(rect, 0.0, 19.0, 0.0);
    let y_up = pitch_to_y(rect, 0.0, 19.0, 5.0);
    let y_down = pitch_to_y(rect, 0.0, 19.0, -5.0);
    assert!(y_up < y_horiz && y_horiz < y_down);
}

#[test]
fn prspy_parses_ranks_english_servers_and_matches_maps_and_layers() {
    use pr_app::prspy::{
        is_english_server, match_map_and_layer, parse_server_info, rank_servers,
        select_top_english_server,
    };
    use pr_assets::load_default_dod_catalog;

    let fixture = r#"{
      "servers": [
        {
          "serverId": "eng-alliance",
          "countryFlag": "EU",
          "properties": {
            "hostname": "[PR v1.9.0.1] [ENG] Alliance EU | OpenBF2 Test | alliance-community.com",
            "mapname": "Pavlovsk Bay",
            "gametype": "gpm_cq",
            "gamevariant": "pr",
            "numplayers": "96",
            "maxplayers": "100",
            "bf2_mapsize": "32",
            "password": "0"
          }
        },
        {
          "serverId": "ru-tiktok",
          "countryFlag": "RU",
          "properties": {
            "hostname": "[PR v1.9.0.1] [RU]TikTok War | OpenBF2 Test",
            "mapname": "Beirut",
            "gametype": "gpm_cq",
            "gamevariant": "pr",
            "numplayers": "98",
            "maxplayers": "100",
            "bf2_mapsize": "128",
            "password": "0"
          }
        },
        {
          "serverId": "br-gaza",
          "countryFlag": "BR",
          "properties": {
            "hostname": "[PR v1.9.0.1] [LATINO] REALITYBRASIL.org | Foxtrot",
            "mapname": "Gaza",
            "gametype": "gpm_cq",
            "gamevariant": "pr",
            "numplayers": "69",
            "maxplayers": "100",
            "bf2_mapsize": "32",
            "password": "0"
          }
        },
        {
          "serverId": "vg-coop",
          "countryFlag": "DE",
          "properties": {
            "hostname": "[PR v1.9.0.1] VETERANS-GAMING COOP",
            "mapname": "Pavlovsk Bay",
            "gametype": "gpm_coop",
            "gamevariant": "pr",
            "numplayers": "18",
            "maxplayers": "42",
            "bf2_mapsize": "64",
            "password": "0"
          }
        },
        {
          "serverId": "ar-fallujah",
          "countryFlag": "SA",
          "properties": {
            "hostname": "[PR v1.9.0.1] [AR] Arabic Battlefield",
            "mapname": "Fallujah West",
            "gametype": "gpm_insurgency",
            "gamevariant": "pr",
            "numplayers": "2",
            "maxplayers": "100",
            "bf2_mapsize": "128",
            "password": "0"
          }
        },
        {
          "serverId": "gg-asad",
          "countryFlag": "x1",
          "properties": {
            "hostname": "[PR v1.9.0.1] [LATAMSQUAD] GunGame",
            "mapname": "Asad Khal",
            "gametype": "gpm_gungame",
            "gamevariant": "pr",
            "numplayers": "5",
            "maxplayers": "100",
            "bf2_mapsize": "16",
            "password": "0"
          }
        },
        {
          "serverId": "locked-eng",
          "countryFlag": "US",
          "properties": {
            "hostname": "[PR v1.9.0.1] [ENG] Private Event",
            "mapname": "Muttrah City",
            "gametype": "gpm_cq",
            "gamevariant": "pr",
            "numplayers": "99",
            "maxplayers": "100",
            "bf2_mapsize": "64",
            "password": "1"
          }
        },
        {
          "serverId": "custom-map",
          "countryFlag": "EU",
          "properties": {
            "hostname": "[PR v1.9.0.1] [ENG] Test Map",
            "mapname": "Nonexistent Custom Map",
            "gametype": "gpm_cq",
            "gamevariant": "pr",
            "numplayers": "1",
            "maxplayers": "100",
            "bf2_mapsize": "64",
            "password": "0"
          }
        }
      ]
    }"#;

    let servers = parse_server_info(fixture).expect("parses PRSPY fixture");
    assert_eq!(servers.len(), 8);

    // Top English server must skip locked (99), Russian (98), Co-Op (18), GunGame (5) and pick Alliance EU (96).
    let top = select_top_english_server(&servers, false).expect("top english");
    assert_eq!(top.id, "eng-alliance");
    assert_eq!(
        top.clean_name(),
        "[ENG] Alliance EU | OpenBF2 Test | alliance-community.com"
    );
    assert!(is_english_server(top));
    assert!(!is_english_server(&servers[1])); // [RU]
    assert!(!is_english_server(&servers[2])); // [LATINO]
    assert!(!is_english_server(&servers[4])); // [AR]

    // Co-Op excluded by default, included when toggled on.
    assert!(rank_servers(&servers, false).iter().all(|s| !s.is_coop() && !s.is_gungame() && !s.passworded));
    assert!(rank_servers(&servers, true).iter().any(|s| s.id == "vg-coop"));

    // Deterministic map + layer matching across exact names, `_2` variants, aliases, and unknown maps.
    let catalog = MapCatalog::load_default().expect("maps.toml");
    let dod = load_default_dod_catalog().expect("dod_layers.bin");
    let all_maps: Vec<String> = catalog.maps.keys().cloned().collect();

    let m_pavlovsk = match_map_and_layer(top, &all_maps, &catalog, &dod).expect("pavlovsk");
    assert_eq!(m_pavlovsk.map_id, "pavlovsk_bay");
    assert_eq!(m_pavlovsk.layer_id.as_deref(), Some("gpm_cq/32"));

    let m_beirut = match_map_and_layer(&servers[1], &all_maps, &catalog, &dod).expect("beirut");
    assert_eq!(m_beirut.map_id, "beirut");
    assert_eq!(m_beirut.layer_id.as_deref(), Some("gpm_cq/128"));

    let m_gaza = match_map_and_layer(&servers[2], &all_maps, &catalog, &dod).expect("gaza");
    assert_eq!(m_gaza.map_id, "gaza_2");
    assert_eq!(m_gaza.layer_id.as_deref(), Some("gpm_cq/32"));

    let m_fallujah = match_map_and_layer(&servers[4], &all_maps, &catalog, &dod).expect("fallujah");
    assert_eq!(m_fallujah.map_id, "fallujah_west");
    assert_eq!(m_fallujah.layer_id.as_deref(), Some("gpm_insurgency/128"));

    // Irregular display names & `- BETA` suffix resolve cleanly.
    for (display, expected_id) in [
        ("Al Basrah", "albasrah_2"),
        ("Muttrah City", "muttrah_city_2"),
        ("Korengal Valley", "korengal"),
        ("Road to Damascus - BETA", "road_to_damascus"),
        ("Adak - BETA", "adak"),
        ("Kafr Halab", "kafar_halab"),
        ("Operation Barracuda", "op_barracuda"),
        ("Route E-106", "route"),
        ("Tad Sae Offensive", "tad_sae"),
    ] {
        let mut probe = top.clone();
        probe.map_name = display.to_owned();
        let matched = match_map_and_layer(&probe, &all_maps, &catalog, &dod)
            .unwrap_or_else(|| panic!("failed to match {display}"));
        assert_eq!(matched.map_id, expected_id, "{display}");
    }

    // Unknown custom map returns None cleanly.
    assert!(match_map_and_layer(&servers[7], &all_maps, &catalog, &dod).is_none());
}

#[test]
fn decode_webp_rejects_oversized_vp8x_header() {
    use pr_app::library::decode_loaded_map;
    use pr_assets::MapPack;
    use pr_core::MapInfo;

    // Craft minimal VP8X WebPs declaring 16384x16384 and 8192x8192 canvases (> 4096 limit).
    for dim in [16384u32, 8192u32] {
        let mut webp = Vec::new();
        webp.extend_from_slice(b"RIFF");
        webp.extend_from_slice(&22u32.to_le_bytes()); // file size - 8
        webp.extend_from_slice(b"WEBP");
        webp.extend_from_slice(b"VP8X");
        webp.extend_from_slice(&10u32.to_le_bytes()); // chunk size
        webp.extend_from_slice(&[0u8; 4]); // flags
        let dim_m1: u32 = dim - 1;
        webp.extend_from_slice(&dim_m1.to_le_bytes()[..3]); // width - 1
        webp.extend_from_slice(&dim_m1.to_le_bytes()[..3]); // height - 1

        let pack = MapPack {
            resolution: 2,
            heights: vec![0; 4],
            minimap: webp,
        };
        let bytes = pack.encode().expect("encode");
        let info = MapInfo {
            size: 1024.0,
            height_scale: 100.0,
            resolution: 2,
            water_level: None,
            factions: vec![],
            vehicle_weapons: vec![],
        };
        let err = decode_loaded_map("test", &info, &bytes)
            .err()
            .unwrap_or_else(|| panic!("expected {dim}x{dim} WebP to be rejected"));
        assert!(err.contains("exceed limit") || err.contains("map image"), "{err}");
    }
}

#[test]
fn select_weapon_clears_unrelated_snapped_emplacement_and_syncs_initial_map() {
    use eframe::egui::{ColorImage, Context};
    use pr_app::app::CalcApp;
    use pr_app::cli::Args;
    use pr_app::library::LoadedMap;
    use pr_core::{Heightmap, MapCatalog};

    let ctx = Context::default();
    let catalog = MapCatalog::load_default().expect("maps.toml");

    // S3-001: Switching away from a dual-ammo snapped emplacement clears snapped state.
    let mut app = CalcApp::headless(Args::default()).expect("app");
    let info = catalog.get("kafar_halab").expect("kafar_halab").clone();
    let res = 17;
    app.install_map(
        &ctx,
        LoadedMap {
            name: "kafar_halab".into(),
            info: info.clone(),
            ground: Heightmap::new(res, info.size, info.height_scale, vec![0; res * res]).unwrap(),
            minimap: ColorImage::filled([8, 8], eframe::egui::Color32::BLACK),
            contours: ColorImage::filled([8, 8], eframe::egui::Color32::TRANSPARENT),
            dsm: None,
            buildings: None,
            roads: None,
            roads_note: None,
        },
    );
    app.select_layer("gpm_cq/64");
    assert!(app.snap_to_emplacement(0));
    assert!(app.snapped_emplacement().is_some());
    app.select_weapon("mortar_m252");
    assert!(app.snapped_emplacement().is_none());

    // S3-003: Initial install_map on Al Basrah Insurgency syncs default mortar_m252 -> mortar_insurgent.
    let mut app2 = CalcApp::headless(Args {
        layer: Some("gpm_insurgency/64".into()),
        ..Args::default()
    })
    .expect("app2");
    let b_info = catalog.get("albasrah_2").expect("albasrah_2").clone();
    app2.install_map(
        &ctx,
        LoadedMap {
            name: "albasrah_2".into(),
            info: b_info.clone(),
            ground: Heightmap::new(res, b_info.size, b_info.height_scale, vec![0; res * res]).unwrap(),
            minimap: ColorImage::filled([8, 8], eframe::egui::Color32::BLACK),
            contours: ColorImage::filled([8, 8], eframe::egui::Color32::TRANSPARENT),
            dsm: None,
            buildings: None,
            roads: None,
            roads_note: None,
        },
    );
    assert!(
        app2.active_weapon_availability().is_available(),
        "expected initial layer weapon sync on albasrah_2 ins64, got {:?}",
        app2.active_weapon_availability()
    );
    assert_eq!(app2.active_weapon_id(), "mortar_insurgent");

    // R1-B-005: Switching maps closes an open mobile keypad so old grid state never lingers.
    app2.keypad.open_for(pr_app::keypad::PickerTarget::Target, None);
    assert!(app2.keypad.open);
    let k_info = catalog.get("kafar_halab").expect("kafar_halab").clone();
    app2.install_map(
        &ctx,
        LoadedMap {
            name: "kafar_halab".into(),
            info: k_info.clone(),
            ground: Heightmap::new(res, k_info.size, k_info.height_scale, vec![0; res * res]).unwrap(),
            minimap: ColorImage::filled([8, 8], eframe::egui::Color32::BLACK),
            contours: ColorImage::filled([8, 8], eframe::egui::Color32::TRANSPARENT),
            dsm: None,
            buildings: None,
            roads: None,
            roads_note: None,
        },
    );
    assert!(!app2.keypad.open);
}

#[test]
fn prspy_tolerates_nulls_sanitizes_strings_and_enforces_empty_cooldown() {
    use pr_app::prspy::{parse_server_info, PrspyClient, ERROR_COOLDOWN_S};

    let messy = r#"{
        "servers": [
            {
                "serverId": "1",
                "countryFlag": null,
                "properties": {
                    "hostname": "Bad\nServer\u0000Name",
                    "mapname": "Muttrah City 2",
                    "gametype": "gpm_cq",
                    "gamevariant": "pr",
                    "numplayers": -5,
                    "maxplayers": "100.9",
                    "bf2_mapsize": 64,
                    "password": false,
                    "bf2_team1": null,
                    "bf2_team2": "USMC"
                }
            },
            {
                "serverId": "2",
                "countryFlag": "US",
                "properties": {
                    "hostname": "Good Server",
                    "mapname": "Adak",
                    "gametype": "gpm_cq",
                    "gamevariant": "pr",
                    "numplayers": 80,
                    "maxplayers": 100,
                    "bf2_mapsize": 128,
                    "password": false
                }
            }
        ]
    }"#;
    let parsed = parse_server_info(messy).expect("nulls and signed numbers should parse");
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0].name, "BadServerName");
    assert_eq!(parsed[0].players, 0);
    assert_eq!(parsed[0].max_players, 100);
    assert_eq!(parsed[0].team1, None);
    assert_eq!(parsed[1].players, 80);

    // Cooldown applies even when `servers` is empty (prevents retry storms on error).
    let ctx = eframe::egui::Context::default();
    let mut client = PrspyClient::default();
    client.mark_attempt(10.0);
    assert!(client.cooldown_remaining_s(12.0) > 0.0);
    assert!(client.cooldown_remaining_s(12.0) <= ERROR_COOLDOWN_S);
    assert!(!client.fetch(&ctx, 12.0, false));
    assert_eq!(client.cooldown_remaining_s(10.0 + ERROR_COOLDOWN_S + 0.1), 0.0);
}

#[test]
fn cli_size_rejects_nan_and_non_positive() {
    for bad in ["NaNx800", "800xNaN", "infx800", "0x800", "-100x800"] {
        assert!(
            pr_app::cli::parse(["--size".to_owned(), bad.to_owned()]).is_err(),
            "expected error for --size {bad}"
        );
    }
    assert_eq!(
        pr_app::cli::parse(["--size".to_owned(), "1280x720".to_owned()])
            .unwrap()
            .window,
        Some([1280.0, 720.0])
    );
    assert!(
        pr_app::cli::parse(["--buildings".to_owned()])
            .unwrap()
            .buildings
    );
}

#[test]
fn loader_join_handles_valid_missing_corrupt_mismatched_dsm_and_pack_err() {
    use std::sync::Arc;
    use pr_app::buildings::{buildings_image, roof_hint_at, MAX_BUILDING_TEX_PIXELS};
    use pr_app::library::{decode_loaded_map_with_dsm, Loader};
    use pr_assets::{encode_dsm, MapProvider, MemoryMapProvider};
    use pr_core::{DsmGrid, DsmTile, DSM_TILE_CELLS, DSM_TILE_DIM};

    let mut webp = Vec::new();
    image_webp::WebPEncoder::new(&mut webp)
        .encode(&[40; 8 * 8 * 3], 8, 8, image_webp::ColorType::Rgb8)
        .expect("encodes");
    let pack_bytes = MapPack {
        resolution: 3,
        heights: vec![10_000; 9],
        minimap: webp,
    }
    .encode()
    .expect("encode pack");

    let mut tile_h = Box::new([0u8; DSM_TILE_CELLS]);
    tile_h[5 * DSM_TILE_DIM + 10] = 30; // 15.0 m AGL at (10.5, 5.5)
    let valid_dsm = DsmGrid::new(
        1024,
        1.0,
        0.5,
        vec![DsmTile {
            tx: 0,
            ty: 0,
            heights: tile_h.clone(),
        }],
    )
    .expect("valid dsm");
    let valid_dsm_bytes = encode_dsm(&valid_dsm).expect("encode dsm");

    // buildings_image caps to <= MAX_BUILDING_TEX_PIXELS and roof_hint_at reads exact AGL.
    let big_dsm = DsmGrid::new(
        2048,
        1.0,
        0.5,
        vec![DsmTile {
            tx: 0,
            ty: 0,
            heights: tile_h,
        }],
    )
    .expect("2km dsm");
    let big_img = buildings_image(&big_dsm);
    assert_eq!(
        big_img.resolution(),
        [MAX_BUILDING_TEX_PIXELS, MAX_BUILDING_TEX_PIXELS]
    );
    assert_eq!(roof_hint_at(Some(&valid_dsm), Vec2::new(10.5, 5.5)), Some(15.0));
    assert_eq!(roof_hint_at(Some(&valid_dsm), Vec2::new(20.5, 5.5)), None);

    let info = MapInfo {
        size: 1024.0,
        height_scale: 163.84,
        resolution: 3,
        water_level: None,
        factions: Vec::new(),
        vehicle_weapons: Vec::new(),
    };

    // Mismatched extent (2048 m DSM for 1024 m map) degrades cleanly to dsm: None.
    let big_dsm_bytes = encode_dsm(&big_dsm).expect("encode 2km dsm");
    let mismatched = decode_loaded_map_with_dsm(
        "fallujah_west",
        &info,
        &pack_bytes,
        Some(&big_dsm_bytes),
    )
    .expect("pack still loads");
    assert!(mismatched.dsm.is_none());
    assert!(mismatched.buildings.is_none());

    let ctx = eframe::egui::Context::default();
    let mut mem = MemoryMapProvider::default();
    mem.insert("fallujah_west", pack_bytes.clone());
    mem.insert_dsm("fallujah_west", valid_dsm_bytes);
    mem.insert("gaza_2", pack_bytes.clone());
    // gaza_2 has no DSM
    mem.insert("albasrah_2", pack_bytes);
    mem.insert_dsm("albasrah_2", b"CORRUPT_DSM_DATA".to_vec());
    let provider: Arc<dyn MapProvider> = Arc::new(mem);

    // 1. Valid .prmap + valid .prdsm
    let mut loader = Loader::default();
    loader.start(&ctx, &provider, "fallujah_west".to_owned(), info.clone());
    let loaded = loader.poll().expect("ready").expect("ok");
    assert!(loaded.dsm.is_some());
    assert!(loaded.buildings.is_some());

    // 2. Valid .prmap + missing .prdsm -> Ok with dsm: None
    loader.start(&ctx, &provider, "gaza_2".to_owned(), info.clone());
    let loaded = loader.poll().expect("ready").expect("ok");
    assert!(loaded.dsm.is_none());
    assert!(loaded.buildings.is_none());

    // 3. Valid .prmap + corrupt .prdsm -> Ok with dsm: None
    loader.start(&ctx, &provider, "albasrah_2".to_owned(), info.clone());
    let loaded = loader.poll().expect("ready").expect("ok");
    assert!(loaded.dsm.is_none());
    assert!(loaded.buildings.is_none());

    // 4. Failed .prmap short-circuits immediately to Err (never stalls waiting for DSM).
    loader.start(&ctx, &provider, "absent_map".to_owned(), info);
    assert!(loader.poll().expect("ready immediately").is_err());
}

#[test]
fn radio_call_distinguishes_building_blocked_from_terrain_blocked() {
    use pr_core::{DsmGrid, DsmTile, DSM_TILE_CELLS, DSM_TILE_DIM};

    let weapons = WeaponsConfig::load_default().expect("weapons");
    let ground = Heightmap::new(3, 1024.0, 100.0, vec![0; 9]).expect("flat");
    let mut heights = Box::new([0u8; DSM_TILE_CELLS]);
    // 40 m building wall across x=200 m (tile tx=6 -> x in 192..224, ty=15 -> y in 480..512).
    for ly in 0..DSM_TILE_DIM {
        heights[ly * DSM_TILE_DIM + 8] = 80; // 40.0 m AGL at x=200
    }
    let dsm = DsmGrid::new(
        1024,
        1.0,
        0.5,
        vec![DsmTile {
            tx: 6,
            ty: 15,
            heights,
        }],
    )
    .expect("dsm");

    let launcher = Vec2::new(100.0, 500.0);
    let target = Target {
        at: Vec2::new(300.0, 500.0),
        offset_m: 0.0,
        tag: None,
    };

    // Guided ATGM blocked by building -> "LOS BUILDING BLOCKED at ..."
    let tow = weapons.by_id("atgm_tow").expect("tow");
    let tow_setup = Setup {
        weapon: tow,
        arc: tow.default_arc(),
        mortar_gravity: MortarGravity::Project,
        pitch_offset_deg: 0.0,
        near_obstacle: None,
    };
    let tow_shot = tow_setup.solve_with_dsm(&ground, Some(&dsm), launcher, 0.0, &target);
    let tow_call = radio_call(1, "C4", tow, &tow_shot);
    assert!(
        tow_call.contains("| LOS BUILDING BLOCKED at "),
        "got: {tow_call}"
    );

    // Low-arc ballistic weapon (gl_m16a4) blocked by 40 m building -> "BUILDING BLOCKED at ..."
    let gl = weapons.by_id("gl_m16a4").expect("gl");
    let gl_setup = Setup {
        weapon: gl,
        arc: gl.default_arc(),
        mortar_gravity: MortarGravity::Project,
        pitch_offset_deg: 0.0,
        near_obstacle: None,
    };
    let gl_shot = gl_setup.solve_with_dsm(&ground, Some(&dsm), launcher, 0.0, &target);
    let gl_call = radio_call(1, "C4", gl, &gl_shot);
    assert!(
        gl_call.contains("| BUILDING BLOCKED at "),
        "got: {gl_call}"
    );
}

#[test]
fn loader_join_handles_valid_missing_corrupt_mismatched_prroad_and_provider_err() {
    use std::sync::{Arc, Mutex};
    use pr_app::app::CalcApp;
    use pr_app::cli::Args;
    use pr_app::library::{decode_loaded_map_with_roads, Loader};
    use pr_assets::{
        encode_roads, DsmCallback, MapProvider, MemoryMapProvider, PackCallback, RoadsCallback,
        MAX_ROAD_PACK_BYTES,
    };
    use pr_core::{RoadClass, RoadGrid, RoadTile, ROAD_TILE_CELLS};

    let mut webp = Vec::new();
    image_webp::WebPEncoder::new(&mut webp)
        .encode(&[40; 8 * 8 * 3], 8, 8, image_webp::ColorType::Rgb8)
        .expect("encodes");
    let pack_bytes = MapPack {
        resolution: 3,
        heights: vec![10_000; 9],
        minimap: webp,
    }
    .encode()
    .expect("encode pack");

    let mut classes = Box::new([0u8; ROAD_TILE_CELLS]);
    classes[0] = RoadClass::Paved as u8;
    let valid_roads = RoadGrid::new(
        512,
        2.0,
        vec![RoadTile {
            tx: 0,
            ty: 0,
            classes: classes.clone(),
        }],
    )
    .expect("valid 1024 m roads");
    let valid_roads_bytes = encode_roads(&valid_roads).expect("encode .prroad");

    let mismatched_roads = RoadGrid::new(
        1024,
        2.0,
        vec![RoadTile {
            tx: 0,
            ty: 0,
            classes,
        }],
    )
    .expect("valid 2048 m roads");
    let mismatched_roads_bytes = encode_roads(&mismatched_roads).expect("encode 2km .prroad");

    let info = MapInfo {
        size: 1024.0,
        height_scale: 163.84,
        resolution: 3,
        water_level: None,
        factions: Vec::new(),
        vehicle_weapons: Vec::new(),
    };

    // 1. Direct decode: valid .prroad populates roads with no note.
    let ok = decode_loaded_map_with_roads(
        "fallujah_west",
        &info,
        &pack_bytes,
        None,
        Some(&valid_roads_bytes),
    )
    .expect("valid .prroad loads");
    assert_eq!(ok.roads.as_ref(), Some(&valid_roads));
    assert!(ok.roads_note.is_none());

    // 2. Direct decode: mismatched extent degrades cleanly to roads: None + note naming .prroad.
    let mismatched = decode_loaded_map_with_roads(
        "fallujah_west",
        &info,
        &pack_bytes,
        None,
        Some(&mismatched_roads_bytes),
    )
    .expect("mismatched .prroad still loads .prmap");
    assert!(mismatched.roads.is_none());
    let mismatch_note = mismatched.roads_note.as_deref().expect("roads_note set");
    assert!(mismatch_note.contains(".prroad"), "got: {mismatch_note}");

    // 3. Direct decode: corrupt .prroad degrades cleanly to roads: None + note naming .prroad.
    let corrupt = decode_loaded_map_with_roads(
        "fallujah_west",
        &info,
        &pack_bytes,
        None,
        Some(b"CORRUPT_PRROAD_DATA"),
    )
    .expect("corrupt .prroad still loads .prmap");
    assert!(corrupt.roads.is_none());
    let corrupt_note = corrupt.roads_note.as_deref().expect("roads_note set");
    assert!(corrupt_note.contains(".prroad"), "got: {corrupt_note}");

    // 4. Loader join via MemoryMapProvider: valid, missing, corrupt, and oversized (load_roads Err).
    let ctx = eframe::egui::Context::default();
    let mut mem = MemoryMapProvider::default();
    mem.insert("fallujah_west", pack_bytes.clone());
    mem.insert_roads("fallujah_west", valid_roads_bytes.clone());
    mem.insert("gaza_2", pack_bytes.clone());
    mem.insert("albasrah_2", pack_bytes.clone());
    mem.insert_roads("albasrah_2", b"CORRUPT_PRROAD_DATA".to_vec());
    mem.insert("kokan", pack_bytes.clone());
    mem.insert_roads("kokan", vec![0u8; MAX_ROAD_PACK_BYTES + 1]);
    let provider: Arc<dyn MapProvider> = Arc::new(mem);

    let mut loader = Loader::default();
    loader.start(&ctx, &provider, "fallujah_west".to_owned(), info.clone());
    let loaded = loader.poll().expect("ready").expect("ok");
    assert_eq!(loaded.roads.as_ref(), Some(&valid_roads));
    assert!(loaded.roads_note.is_none());

    let mut app = CalcApp::headless(Args::default()).expect("app");
    app.install_map(&ctx, loaded);
    assert!(app.has_roads());
    assert!(app.roads_note().is_none());

    loader.start(&ctx, &provider, "gaza_2".to_owned(), info.clone());
    let loaded = loader.poll().expect("ready").expect("ok");
    assert!(loaded.roads.is_none());
    assert!(loaded.roads_note.is_none());

    loader.start(&ctx, &provider, "albasrah_2".to_owned(), info.clone());
    let loaded = loader.poll().expect("ready").expect("ok");
    assert!(loaded.roads.is_none());
    assert!(loaded
        .roads_note
        .as_deref()
        .is_some_and(|n| n.contains(".prroad")));

    loader.start(&ctx, &provider, "kokan".to_owned(), info.clone());
    let loaded = loader.poll().expect("ready").expect("oversized .prroad must not fail map");
    assert!(loaded.roads.is_none());
    let oversized_note = loaded.roads_note.as_deref().expect("roads_note set");
    assert!(oversized_note.contains(".prroad"), "got: {oversized_note}");
    app.install_map(&ctx, loaded);
    assert!(!app.has_roads());
    assert!(app.roads_note().is_some_and(|n| n.contains(".prroad")));

    // 5. Deferred 3-way join: Loader waits until pack, dsm, AND roads have all resolved.
    #[derive(Default)]
    struct DeferredProvider {
        pack_cb: Mutex<Option<PackCallback>>,
        dsm_cb: Mutex<Option<DsmCallback>>,
        roads_cb: Mutex<Option<RoadsCallback>>,
    }
    impl MapProvider for DeferredProvider {
        fn list_maps(&self) -> Vec<String> {
            vec!["fallujah_west".to_owned()]
        }
        fn load_pack(&self, _name: &str, on_done: PackCallback) {
            *self.pack_cb.lock().unwrap() = Some(on_done);
        }
        fn load_dsm(&self, _name: &str, on_done: DsmCallback) {
            *self.dsm_cb.lock().unwrap() = Some(on_done);
        }
        fn load_roads(&self, _name: &str, on_done: RoadsCallback) {
            *self.roads_cb.lock().unwrap() = Some(on_done);
        }
        fn describe(&self) -> String {
            "deferred".to_owned()
        }
    }

    let deferred = Arc::new(DeferredProvider::default());
    let deferred_dyn: Arc<dyn MapProvider> = deferred.clone();
    loader.start(&ctx, &deferred_dyn, "fallujah_west".to_owned(), info);
    assert!(loader.poll().is_none());

    deferred.pack_cb.lock().unwrap().take().unwrap()(Ok(pack_bytes));
    assert!(loader.poll().is_none(), "must still wait for dsm + roads");

    deferred.dsm_cb.lock().unwrap().take().unwrap()(Ok(None));
    assert!(loader.poll().is_none(), "must still wait for roads");

    deferred.roads_cb.lock().unwrap().take().unwrap()(Ok(Some(valid_roads_bytes)));
    let loaded = loader.poll().expect("ready once all 3 resolve").expect("ok");
    assert_eq!(loaded.roads.as_ref(), Some(&valid_roads));
    assert!(loaded.roads_note.is_none());
}

