//! The window driven by synthetic input: no display or GPU needed.

use eframe::egui::{
    vec2, Context, Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2,
    RawInput, Rect, TouchPhase,
};
use pr_app::app::CalcApp;
use pr_app::cli::Args;
use pr_app::library::LoadedMap;
use pr_core::{Heightmap, MapCatalog, Vec2};

/// A real catalog entry over flat ground 50 m up.
fn flat_map() -> LoadedMap {
    let name = "fallujah_west";
    let info = MapCatalog::load_default()
        .expect("maps")
        .get(name)
        .expect("map")
        .clone();
    let level = (50.0 / info.height_scale * 65535.0) as u16;
    let ground = Heightmap::new(3, info.size, info.height_scale, vec![level; 9]).expect("flat");
    let image = eframe::egui::ColorImage::filled([4, 4], eframe::egui::Color32::GRAY);
    LoadedMap {
        name: name.to_owned(),
        info,
        ground,
        minimap: image.clone(),
        contours: image,
    }
}

/// One frame with no renderer, so its texture uploads are thrown away.
fn run(app: &mut CalcApp, context: &Context, input: RawInput) {
    let mut output = context.run_ui(input, |ui| app.draw(ui));
    output.textures_delta.clear();
}

struct Window {
    app: CalcApp,
    context: Context,
}

impl Window {
    fn new() -> Self {
        let context = Context::default();
        let mut app = CalcApp::headless(Args::default()).expect("app");
        app.install_map(&context, flat_map());
        let mut window = Self { app, context };
        // Widgets must have been laid out once before they can be hit.
        window.frame(Vec::new(), Modifiers::NONE);
        window.frame(Vec::new(), Modifiers::NONE);
        window
    }

    fn frame(&mut self, events: Vec<Event>, modifiers: Modifiers) {
        let held = Event::ModifiersChanged(modifiers);
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 820.0))),
            events: std::iter::once(held).chain(events).collect(),
            ..Default::default()
        };
        run(&mut self.app, &self.context, input);
    }

    fn canvas(&self) -> Rect {
        self.app.canvas_rect().expect("canvas drawn")
    }

    fn screen(&self, spot: Vec2) -> Pos2 {
        self.app.view().expect("view").to_screen(self.canvas(), spot)
    }

    fn world(&self, at: Pos2) -> Vec2 {
        self.app.view().expect("view").to_world(self.canvas(), at)
    }

    fn button(&mut self, pos: Pos2, pressed: bool, modifiers: Modifiers) {
        let button = PointerButton::Primary;
        self.frame(
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                },
            ],
            modifiers,
        );
    }

    fn click(&mut self, at: Pos2, modifiers: Modifiers) {
        self.button(at, true, modifiers);
        self.button(at, false, modifiers);
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.button(from, true, Modifiers::NONE);
        for step in 1..=4 {
            let at = from + (to - from) * (step as f32 / 4.0);
            self.frame(vec![Event::PointerMoved(at)], Modifiers::NONE);
        }
        self.button(to, false, Modifiers::NONE);
    }
}

fn close(a: Vec2, b: Vec2) -> bool {
    (a.x - b.x).abs() < 0.5 && (a.y - b.y).abs() < 0.5
}

#[test]
fn a_click_aims_and_a_shift_click_stands_the_shooter() {
    let mut window = Window::new();
    let aim = window.canvas().center() + vec2(-100.0, -40.0);
    let stand = window.canvas().center() + vec2(120.0, 60.0);
    let (aim_spot, stand_spot) = (window.world(aim), window.world(stand));
    window.click(aim, Modifiers::NONE);
    window.click(stand, Modifiers::SHIFT);
    let mission = &window.app.mission;
    assert_eq!(mission.targets.len(), 1);
    assert!(close(mission.targets[0].at, aim_spot), "{:?}", mission.targets[0]);
    assert!(close(mission.launcher.expect("launcher"), stand_spot));
}

#[test]
fn a_ctrl_click_adds_another_target() {
    let mut window = Window::new();
    let middle = window.canvas().center();
    window.click(middle + vec2(-100.0, 0.0), Modifiers::NONE);
    window.click(middle + vec2(100.0, 0.0), Modifiers::COMMAND);
    assert_eq!(window.app.mission.targets.len(), 2);
    assert_eq!(window.app.mission.active, 1);
}

#[test]
fn dragging_a_pin_moves_it_and_dragging_the_ground_pans() {
    let mut window = Window::new();
    let spot = Vec2::new(500.0, 500.0);
    window.app.mission.add_target(spot);
    window.frame(Vec::new(), Modifiers::NONE);
    let pin = window.screen(spot);
    let expected = window.world(pin + vec2(60.0, 0.0));
    window.drag(pin, pin + vec2(60.0, 0.0));
    assert!(close(window.app.mission.targets[0].at, expected));

    let before = window.app.view().expect("view").centre;
    let open = window.canvas().left_bottom() + vec2(60.0, -60.0);
    window.drag(open, open + vec2(40.0, 0.0));
    assert!(window.app.view().expect("view").centre.x < before.x);
    assert!(close(window.app.mission.targets[0].at, expected), "pin stayed put");
}

#[test]
fn the_wheel_zooms_about_the_pointer() {
    let mut window = Window::new();
    let at = window.canvas().center() + vec2(80.0, 40.0);
    let before = (window.world(at), window.app.view().expect("view").zoom);
    window.frame(
        vec![
            Event::PointerMoved(at),
            Event::MouseWheel {
                unit: MouseWheelUnit::Point,
                delta: vec2(0.0, 120.0),
                phase: TouchPhase::Move,
                source: MouseWheelSource::Wheel,
                modifiers: Modifiers::NONE,
            },
        ],
        Modifiers::NONE,
    );
    // Scrolling is smoothed over the following frames.
    for _ in 0..30 {
        window.frame(Vec::new(), Modifiers::NONE);
    }
    assert!(window.app.view().expect("view").zoom > before.1 * 1.1);
    assert!(close(window.world(at), before.0), "{:?}", window.world(at));
}

#[test]
fn delete_removes_the_selected_target() {
    let mut window = Window::new();
    window.app.mission.add_target(Vec2::new(400.0, 400.0));
    window.app.mission.add_target(Vec2::new(600.0, 600.0));
    window.frame(
        vec![Event::Key {
            key: Key::Delete,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
        Modifiers::NONE,
    );
    assert_eq!(window.app.mission.targets.len(), 1);
}

#[test]
fn every_weapon_draws_near_and_far_shots() {
    let mut window = Window::new();
    window.app.mission.launcher = Some(Vec2::new(100.0, 100.0));
    window.app.mission.add_target(Vec2::new(250.0, 100.0));
    window.app.mission.add_target(Vec2::new(900.0, 900.0));
    let ids: Vec<String> = window.app.weapon_ids();
    assert!(ids.len() > 30, "{} weapons", ids.len());
    for id in ids {
        window.app.select_weapon(&id);
        for target in 0..2 {
            window.app.mission.active = target;
            window.frame(Vec::new(), Modifiers::NONE);
        }
    }
}

#[test]
fn a_narrow_window_still_draws_the_map() {
    let context = Context::default();
    let mut app = CalcApp::headless(Args::default()).expect("app");
    app.install_map(&context, flat_map());
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(420.0, 760.0))),
        ..Default::default()
    };
    for _ in 0..2 {
        run(&mut app, &context, input.clone());
    }
    let canvas = app.canvas_rect().expect("canvas drawn");
    assert!(canvas.width() > 380.0 && canvas.height() > 250.0, "{canvas:?}");
}

#[test]
fn the_compact_view_shows_numbers_without_the_map() {
    let context = Context::default();
    let args = Args {
        compact: true,
        ..Args::default()
    };
    let mut app = CalcApp::headless(args).expect("app");
    app.install_map(&context, flat_map());
    app.mission.launcher = Some(Vec2::new(100.0, 100.0));
    app.mission.add_target(Vec2::new(400.0, 400.0));
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 210.0))),
        ..Default::default()
    };
    run(&mut app, &context, input);
    assert!(app.canvas_rect().is_none());
}

#[test]
fn a_window_without_maps_says_where_to_put_them() {
    let context = Context::default();
    let mut app = CalcApp::headless(Args::default()).expect("app");
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 820.0))),
        ..Default::default()
    };
    run(&mut app, &context, input);
    assert!(app.view().is_none());
}

#[test]
fn a_blocked_shot_draws_both_the_warning_and_the_split_side_view() {
    let context = Context::default();
    let mut app = CalcApp::headless(Args::default()).expect("app");
    let name = "fallujah_west";
    let info = MapCatalog::load_default()
        .expect("maps")
        .get(name)
        .expect("map")
        .clone();
    // 11x11 map with a tall ridge across x = 512 m.
    let data = (0..11 * 11)
        .map(|i| if i % 11 == 5 { u16::MAX } else { 0 })
        .collect();
    let ground = Heightmap::new(11, info.size, info.height_scale, data).expect("ridge");
    let image = eframe::egui::ColorImage::filled([4, 4], eframe::egui::Color32::GRAY);
    app.install_map(
        &context,
        LoadedMap {
            name: name.to_owned(),
            info,
            ground,
            minimap: image.clone(),
            contours: image,
        },
    );
    app.select_weapon("gl_m16a4");
    app.mission.launcher = Some(Vec2::new(400.0, 500.0));
    app.mission.add_target(Vec2::new(620.0, 500.0));
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 820.0))),
        ..Default::default()
    };
    run(&mut app, &context, input);
    assert!(app.canvas_rect().is_some());
}

#[test]
fn narrow_viewport_starts_in_pan_mode_and_protects_pins() {
    use pr_app::app::SafeInsets;
    use pr_app::canvas::ClickMode;

    let context = Context::default();
    let mut app = CalcApp::headless(Args::default()).expect("app");
    app.install_map(&context, flat_map());
    app.set_safe_insets(SafeInsets {
        top: 47.0,
        right: 0.0,
        bottom: 34.0,
        left: 0.0,
    });
    let spot = Vec2::new(500.0, 500.0);
    app.mission.launcher = Some(Vec2::new(200.0, 200.0));
    app.mission.add_target(spot);

    let mobile_input = |events: Vec<Event>| RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(390.0, 844.0))),
        events,
        ..Default::default()
    };
    for _ in 0..2 {
        run(&mut app, &context, mobile_input(Vec::new()));
    }
    assert_eq!(app.click_mode(), ClickMode::Pan);
    assert!(!app.sheet_open());

    let canvas = app.canvas_rect().expect("canvas drawn");
    assert!(canvas.top() > 50.0, "top safe inset + readout bar: {canvas:?}");
    assert!(844.0 - canvas.bottom() > 110.0, "bottom safe inset + tap bar: {canvas:?}");
    assert!(canvas.height() > 480.0, "collapsed sheet keeps map large: {canvas:?}");

    // Plain tap on empty ground in Pan mode must not move pins.
    let tap = canvas.center() + vec2(40.0, 40.0);
    for pressed in [true, false] {
        run(
            &mut app,
            &context,
            mobile_input(vec![
                Event::PointerMoved(tap),
                Event::PointerButton {
                    pos: tap,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]),
        );
    }
    assert!(close(app.mission.targets[0].at, spot));

    // Dragging starting directly on the target pin in Pan mode pans the map instead of moving the pin.
    let pin_screen = app.view().expect("view").to_screen(canvas, spot);
    let before_centre = app.view().expect("view").centre;
    run(
        &mut app,
        &context,
        mobile_input(vec![
            Event::PointerMoved(pin_screen),
            Event::PointerButton {
                pos: pin_screen,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ]),
    );
    for step in 1..=4 {
        let pos = pin_screen + vec2(15.0 * step as f32, 0.0);
        run(&mut app, &context, mobile_input(vec![Event::PointerMoved(pos)]));
    }
    run(
        &mut app,
        &context,
        mobile_input(vec![Event::PointerButton {
            pos: pin_screen + vec2(60.0, 0.0),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }]),
    );
    assert!(close(app.mission.targets[0].at, spot), "pin stayed locked in Pan mode");
    assert!(app.view().expect("view").centre.x < before_centre.x, "map panned");
}

#[test]
fn mobile_tap_mode_transitions_and_bottom_sheet_toggle() {
    use pr_app::canvas::ClickMode;

    let context = Context::default();
    let mut app = CalcApp::headless(Args::default()).expect("app");
    app.install_map(&context, flat_map());

    let mobile_input = |events: Vec<Event>| RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(390.0, 844.0))),
        events,
        ..Default::default()
    };
    let tap = |app: &mut CalcApp, pos: Pos2| {
        for pressed in [true, false] {
            run(
                app,
                &context,
                mobile_input(vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ]),
            );
        }
    };

    for _ in 0..2 {
        run(&mut app, &context, mobile_input(Vec::new()));
    }
    let collapsed_h = app.canvas_rect().expect("canvas").height();

    // Switch to Set Launcher, tap map.
    app.set_click_mode(ClickMode::Shooter);
    let canvas = app.canvas_rect().expect("canvas");
    tap(&mut app, canvas.center() + vec2(-60.0, -30.0));
    assert!(app.mission.launcher.is_some());

    // Switch to Set Target, tap map.
    app.set_click_mode(ClickMode::Target);
    tap(&mut app, canvas.center() + vec2(60.0, 40.0));
    assert_eq!(app.mission.targets.len(), 1);

    // Expanding bottom sheet shrinks canvas height; collapsing restores it.
    app.set_sheet_open(true);
    for _ in 0..2 {
        run(&mut app, &context, mobile_input(Vec::new()));
    }
    let expanded_h = app.canvas_rect().expect("canvas").height();
    assert!(expanded_h < collapsed_h - 100.0, "{expanded_h} vs {collapsed_h}");

    app.set_sheet_open(false);
    for _ in 0..2 {
        run(&mut app, &context, mobile_input(Vec::new()));
    }
    assert!(
        (app.canvas_rect().expect("canvas").height() - collapsed_h).abs() < 20.0
    );
}

#[test]
fn mobile_grid_picker_renders_every_step_without_os_keyboard() {
    use pr_app::keypad::{PickerStep, PickerTarget};

    let context = Context::default();
    let mut app = CalcApp::headless(Args::default()).expect("app");
    app.install_map(&context, flat_map());
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(390.0, 844.0))),
        ..Default::default()
    };

    app.keypad.open_for(PickerTarget::Launcher, None);
    for step in [PickerStep::Column, PickerStep::Row, PickerStep::Keypad] {
        app.keypad.step = step;
        run(&mut app, &context, input.clone());
        let canvas = app.canvas_rect().expect("canvas still visible above keypad");
        assert!(canvas.height() > 200.0, "step {step:?}: {canvas:?}");
    }
}

#[test]
fn mobile_no_shot_bar_keeps_fixed_height_without_overflow() {
    let context = Context::default();
    let mut app = CalcApp::headless(Args::default()).expect("app");
    app.install_map(&context, flat_map());
    app.select_weapon("gl_m16a4");
    app.mission.launcher = Some(Vec2::new(50.0, 50.0));
    app.mission.add_target(Vec2::new(950.0, 950.0)); // out of range -> NO SHOT
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(360.0, 800.0))),
        ..Default::default()
    };
    run(&mut app, &context, input.clone());
    let no_shot_top = app.canvas_rect().expect("canvas").top();

    // Move target into range; top bar height must stay stable with zero jitter.
    app.mission.targets[0].at = Vec2::new(200.0, 50.0);
    run(&mut app, &context, input);
    let valid_top = app.canvas_rect().expect("canvas").top();
    assert!((no_shot_top - valid_top).abs() < 2.0, "{no_shot_top} vs {valid_top}");
}

#[test]
fn center_reticle_protects_pins_and_drops_at_view_center() {
    let mut window = Window::new();
    let initial = Vec2::new(300.0, 300.0);
    window.app.mission.add_target(initial);
    window.app.set_crosshair(true);
    window.frame(Vec::new(), Modifiers::NONE);

    // Plain click while reticle is active must not jump T1 to the clicked point.
    let off = window.canvas().center() + vec2(120.0, 80.0);
    window.click(off, Modifiers::NONE);
    assert!(close(window.app.mission.targets[0].at, initial));

    // Dropping launcher and target uses the exact view center under the reticle.
    let center = window.app.view().expect("view").centre;
    assert!(window.app.drop_launcher_at_center());
    assert!(close(window.app.mission.launcher.expect("launcher"), center));

    // Pan the view, then drop T1 at the new center.
    window.drag(off, off + vec2(-80.0, -40.0));
    let new_center = window.app.view().expect("view").centre;
    assert!(!close(new_center, center));
    assert!(window.app.drop_target_at_center());
    assert!(close(window.app.mission.targets[0].at, new_center));
}

#[test]
fn salvo_timer_renders_live_countdown_on_desktop_and_mobile() {
    let context = Context::default();
    let mut app = CalcApp::headless(Args::default()).expect("app");
    app.install_map(&context, flat_map());
    app.mission.launcher = Some(Vec2::new(150.0, 500.0));
    app.mission.add_target(Vec2::new(650.0, 500.0));
    app.salvos.fire(1.0, 18.0, "T1 FOB".to_owned());
    app.salvos.fire(1.0, 3.2, "T2".to_owned());

    // Desktop viewport with active salvos (normal + flashing <5s warning).
    let desktop = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 820.0))),
        time: Some(2.0),
        ..Default::default()
    };
    run(&mut app, &context, desktop);
    assert_eq!(app.salvos.active().len(), 2);

    // Mobile viewport (360x800) with active salvos renders cleanly.
    let mobile = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(360.0, 800.0))),
        time: Some(2.0),
        ..Default::default()
    };
    run(&mut app, &context, mobile);
    assert!(app.canvas_rect().expect("canvas").height() > 400.0);

    // Advance past T2's splash + 2s hold -> T2 pruned, T1 stays.
    let later = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(360.0, 800.0))),
        time: Some(7.0),
        ..Default::default()
    };
    run(&mut app, &context, later);
    assert_eq!(app.salvos.active().len(), 1);
    assert_eq!(app.salvos.active()[0].label, "T1 FOB");
}

#[test]
fn dod_overlay_layer_selection_and_placement_warnings_on_adak() {
    use pr_core::{bf2_to_map, DodTeam};

    let context = Context::default();
    let mut app = CalcApp::headless(Args::default()).expect("app");
    let info = MapCatalog::load_default()
        .expect("maps")
        .get("adak")
        .expect("adak")
        .clone();
    let ground = Heightmap::new(3, info.size, info.height_scale, vec![0; 9]).expect("flat");
    let image = eframe::egui::ColorImage::filled([4, 4], eframe::egui::Color32::GRAY);
    app.install_map(
        &context,
        LoadedMap {
            name: "adak".to_owned(),
            info: info.clone(),
            ground,
            minimap: image.clone(),
            contours: image,
        },
    );

    assert!(app.dod_enabled());
    assert_eq!(app.active_dod_layer().unwrap().id, "gpm_cq/64");
    app.select_layer("gpm_cq/128");
    assert_eq!(app.active_dod_layer().unwrap().id, "gpm_cq/128");

    // Place YOU in North G1 US Main (Blue DOD) and T1 in East L7 PLA Main (Red DOD).
    app.mission.launcher = Some(bf2_to_map(67.532, 1769.240, info.size));
    app.mission.add_target(bf2_to_map(1576.905, -131.317, info.size));
    assert_eq!(app.launcher_dod(), Some(DodTeam::Team2));
    assert_eq!(app.active_target_dod(), Some(DodTeam::Team1));

    // Render both desktop and narrow mobile viewports cleanly with concave DOD meshes + warnings.
    for size in [vec2(1280.0, 820.0), vec2(384.0, 820.0)] {
        run(
            &mut app,
            &context,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            },
        );
        assert!(app.canvas_rect().is_some());
    }

    // Hotkey D toggles DOD overlay cleanly.
    run(
        &mut app,
        &context,
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 820.0))),
            events: vec![Event::Key {
                key: Key::D,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            ..Default::default()
        },
    );
    assert!(!app.dod_enabled());

    // Moving pins to mid-map clears both DOD warnings.
    app.mission.launcher = Some(bf2_to_map(-557.074, 344.005, info.size));
    app.mission.targets[0].at = bf2_to_map(-481.952, -392.716, info.size);
    assert_eq!(app.launcher_dod(), None);
    assert_eq!(app.active_target_dod(), None);

    // Layer availability: M252 is available on Adak AAS 128, but warns on Adak Skirmish 64.
    assert!(app.active_weapon_availability().is_available());
    app.select_layer("gpm_skirmish/64");
    assert!(!app.active_weapon_availability().is_available());
    run(
        &mut app,
        &context,
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 820.0))),
            ..Default::default()
        },
    );
    run(
        &mut app,
        &context,
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(384.0, 820.0))),
            ..Default::default()
        },
    );
}

#[test]
fn lashkar_valley_defaults_to_ins_standard_with_fennek_and_syncs_on_layer_switch() {
    let context = Context::default();
    let mut app = CalcApp::headless(Args::default()).expect("app");
    let info = MapCatalog::load_default()
        .expect("maps")
        .get("lashkar_valley")
        .expect("lashkar")
        .clone();
    let ground = Heightmap::new(3, info.size, info.height_scale, vec![0; 9]).expect("flat");
    let image = eframe::egui::ColorImage::filled([4, 4], eframe::egui::Color32::GRAY);
    app.install_map(
        &context,
        LoadedMap {
            name: "lashkar_valley".to_owned(),
            info,
            ground,
            minimap: image.clone(),
            contours: image,
        },
    );
    assert_eq!(app.active_dod_layer().unwrap().id, "gpm_insurgency/64");
    assert_eq!(app.active_dod_layer().unwrap().label, "INS 64 (Std)");

    // Switching from INS 128 (CF, no vehicles) back to INS 64 (Std) auto-selects Fennek 40 mm GMG.
    app.select_layer("gpm_insurgency/128");
    app.select_weapon("aavp_7a1_mk_19");
    assert!(!app.active_weapon_availability().is_available());
    app.select_layer("gpm_insurgency/64");
    assert!(app.active_weapon_availability().is_available());

    // Fennek fire solution renders cleanly on flat ground at 600 m (low-arc only, never trapped in High).
    app.mission.launcher = Some(Vec2::new(600.0, 1000.0));
    app.mission.add_target(Vec2::new(1200.0, 1000.0));
    run(
        &mut app,
        &context,
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(384.0, 820.0))),
            ..Default::default()
        },
    );
    assert!(app.canvas_rect().is_some());
}

#[test]
fn mobile_dropdowns_stay_above_safe_insets_and_dismiss_without_placing_pins() {
    use std::sync::Arc;

    use eframe::egui::Popup;
    use pr_app::app::SafeInsets;
    use pr_app::canvas::ClickMode;
    use pr_assets::MemoryMapProvider;

    let context = Context::default();
    context.enable_accesskit();
    let mut app = CalcApp::headless(Args {
        map: Some("road_to_damascus".to_owned()),
        ..Args::default()
    })
    .expect("app");
    let catalog = MapCatalog::load_default().expect("maps");
    let mut mem = MemoryMapProvider::default();
    for map_id in catalog.maps.keys() {
        mem.insert(map_id.clone(), Vec::new());
    }
    app.set_provider(Arc::new(mem));

    // Use Road to Damascus (10 layers, long names like `COOP 16 (Inf) (FSA vs RU)`).
    let info = catalog.get("road_to_damascus").expect("road_to_damascus").clone();
    let ground = Heightmap::new(3, info.size, info.height_scale, vec![0; 9]).expect("flat");
    let image = eframe::egui::ColorImage::filled([4, 4], eframe::egui::Color32::GRAY);
    app.install_map(
        &context,
        LoadedMap {
            name: "road_to_damascus".to_owned(),
            info,
            ground,
            minimap: image.clone(),
            contours: image,
        },
    );
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(390.0, 844.0));
    let insets = SafeInsets {
        top: 24.0,
        right: 0.0,
        bottom: 48.0,
        left: 0.0,
    };
    app.set_safe_insets(insets);
    app.set_sheet_open(true);
    app.set_click_mode(ClickMode::Target);

    let mobile_input = |events: Vec<Event>| RawInput {
        screen_rect: Some(screen),
        events,
        ..Default::default()
    };
    for _ in 0..2 {
        run(&mut app, &context, mobile_input(Vec::new()));
    }

    let mut combo_rects: Vec<(&str, Rect)> = Vec::new();
    let output = context.run_ui(mobile_input(Vec::new()), |ui| app.draw(ui));
    for (_id, widget) in output
        .platform_output
        .accesskit_update
        .iter()
        .flat_map(|u| u.nodes.iter())
    {
        if widget.role() == eframe::egui::accesskit::Role::ComboBox {
            if let Some(bounds) = widget.bounds() {
                let rect = Rect::from_min_max(
                    Pos2::new(bounds.x0 as f32, bounds.y0 as f32),
                    Pos2::new(bounds.x1 as f32, bounds.y1 as f32),
                );
                let val = widget.value().unwrap_or("");
                if val.contains("Damascus") {
                    combo_rects.push(("map", rect));
                } else if val.contains("AAS") || val.contains("INS") {
                    combo_rects.push(("layer", rect));
                } else if val.contains("M252") || val.contains("mortar") {
                    combo_rects.push(("weapon", rect));
                }
            }
        }
    }
    assert_eq!(
        combo_rects.len(),
        3,
        "expected map, layer, and weapon combo boxes on mobile sheet, got: {combo_rects:?}"
    );

    let safe_top = screen.top() + insets.top;
    let safe_bottom = screen.bottom() - insets.bottom;
    let tap = |app: &mut CalcApp, pos: Pos2| {
        for pressed in [true, false] {
            run(
                app,
                &context,
                mobile_input(vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ]),
            );
        }
    };

    // Open each dropdown (MAP with 84 maps, LAYER with 10 layers, WEAPON near bottom of sheet)
    // and assert strict SafeInsets clearance, horizontal containment, and safe dismiss on map.
    for (name, btn_rect) in &combo_rects {
        tap(&mut app, btn_rect.center());
        // Run one settle frame after initial sizing pass so the final painted popup rect is measured.
        run(&mut app, &context, mobile_input(Vec::new()));
        assert!(Popup::is_any_open(&context), "{name} popup should be open");
        let popup_rect = app
            .open_popup_rect()
            .unwrap_or_else(|| panic!("{name} popup rect missing"));
        assert!(
            popup_rect.bottom() <= safe_bottom + 0.5,
            "{name} popup bottom {:.1} overlapped SafeInsets.bottom (limit {:.1}): {popup_rect:?}",
            popup_rect.bottom(),
            safe_bottom
        );
        assert!(
            popup_rect.top() >= safe_top - 0.5,
            "{name} popup top {:.1} overlapped SafeInsets.top (limit {:.1}): {popup_rect:?}",
            popup_rect.top(),
            safe_top
        );
        assert!(
            popup_rect.left() >= screen.left() && popup_rect.right() <= screen.right(),
            "{name} popup clipped horizontally: {popup_rect:?}"
        );
        assert!(
            popup_rect.width() <= screen.width() - 16.0 + 0.5,
            "{name} popup width {:.1} exceeded screen_rect.width() - 16: {popup_rect:?}",
            popup_rect.width()
        );

        // Tapping outside on the map canvas must close the dropdown WITHOUT placing a target pin.
        let canvas = app.canvas_rect().expect("canvas visible above bottom sheet");
        let before_targets = app.mission.targets.len();
        let before_launcher = app.mission.launcher;
        tap(&mut app, canvas.center());
        run(&mut app, &context, mobile_input(Vec::new()));
        assert!(
            !Popup::is_any_open(&context),
            "{name} popup should close after tapping outside on map"
        );
        assert_eq!(
            app.mission.targets.len(),
            before_targets,
            "dismissing {name} dropdown on map must not place a target pin"
        );
        assert_eq!(
            app.mission.launcher, before_launcher,
            "dismissing {name} dropdown on map must not move launcher"
        );
    }

    // Verify popup window_fill is 100% opaque (alpha 255) so underlying controls never bleed through.
    assert_eq!(
        context.global_style().visuals.window_fill.a(),
        255,
        "popup window_fill must be 100% opaque"
    );

    // Also verify the WEAPON dropdown (located low in the sheet where < 130 pt remains
    // above SafeInsets.bottom) flips cleanly upward rather than colliding with Android nav bars.
    let weapon_btn = combo_rects
        .iter()
        .find(|(name, _)| *name == "weapon")
        .expect("weapon combo")
        .1;
    tap(&mut app, weapon_btn.center());
    run(&mut app, &context, mobile_input(Vec::new()));
    let weapon_popup = app.open_popup_rect().expect("weapon popup rect");
    assert!(
        weapon_popup.bottom() <= weapon_btn.top() + 1.0,
        "low-on-sheet weapon popup should flip upward above button: popup={weapon_popup:?}, btn={weapon_btn:?}"
    );
    assert!(weapon_popup.bottom() <= safe_bottom + 0.5);
    assert!(weapon_popup.top() >= safe_top - 0.5);
    let canvas_center = app.canvas_rect().expect("canvas").center();
    tap(&mut app, canvas_center);
    run(&mut app, &context, mobile_input(Vec::new()));
    assert!(!Popup::is_any_open(&context));
}

#[test]
fn park_ring_toggles_with_hotkey_p_and_renders_driver_cue_on_desktop_and_mobile() {
    let context = Context::default();
    let mut app = CalcApp::headless(Args {
        map: Some("fallujah_west".to_owned()),
        weapon: Some("rocket_technical_ub_32_57_mm".to_owned()),
        ..Args::default()
    })
    .expect("app");
    app.install_map(&context, flat_map());
    app.mission.launcher = Some(Vec2::new(150.0, 500.0));
    app.mission.add_target(Vec2::new(980.0, 500.0));
    assert!(!app.park_ring_enabled());

    // Hotkey P toggles PARK RING on.
    run(
        &mut app,
        &context,
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 820.0))),
            events: vec![Event::Key {
                key: Key::P,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            ..Default::default()
        },
    );
    assert!(app.park_ring_enabled());

    // Renders cleanly on both desktop and narrow mobile with active driver cue.
    for size in [vec2(1280.0, 820.0), vec2(390.0, 844.0)] {
        run(
            &mut app,
            &context,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            },
        );
        assert!(app.canvas_rect().is_some());
    }

    // Hotkey P turns PARK RING back off and restores normal readout.
    run(
        &mut app,
        &context,
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 820.0))),
            events: vec![Event::Key {
                key: Key::P,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            ..Default::default()
        },
    );
    assert!(!app.park_ring_enabled());
}

#[test]
fn static_emplacements_real_map_pins_snap_ammo_toggle_traverse_and_hotkey_e() {
    use pr_assets::load_default_dod_catalog;
    use pr_app::canvas::ClickMode;

    // 1. Sanity-check real extracted PR:BF2 v1.9.0.1 spawner coordinates, teams, and compass yaws.
    let dod = load_default_dod_catalog().expect("dod catalog");

    let grozny = dod
        .layer("assault_on_grozny", Some("gpm_cq/64"))
        .expect("grozny aas64");
    let zis3 = grozny
        .emplacements
        .iter()
        .find(|e| e.weapon_id == "static_zis3_he")
        .expect("grozny ZiS-3");
    assert_eq!(zis3.alt_weapon_id.as_deref(), Some("static_zis3_ap"));
    assert_eq!(zis3.team, 1);
    assert!((zis3.bf2_x - (-43.0)).abs() < 0.2);
    assert!((zis3.bf2_z - 188.7).abs() < 0.2);
    assert!((zis3.yaw_deg - 305.5).abs() < 0.2);

    let kafar128 = dod
        .layer("kafar_halab", Some("gpm_cq/128"))
        .expect("kafar aas128");
    let zu_idx = kafar128
        .emplacements
        .iter()
        .position(|e| e.weapon_id == "static_zu232_mounted")
        .expect("kafar mounted zu232");
    let zu = &kafar128.emplacements[zu_idx];
    assert!(zu.yaw_deg >= 0.0 && zu.yaw_deg < 360.0);

    let omaha = dod
        .layer("omaha_beach", Some("gpm_cq/64"))
        .expect("omaha aas64");
    assert!(omaha.emplacements.iter().any(|e| e.weapon_id == "mortar_m252"));
    assert!(omaha.emplacements.iter().any(|e| e.weapon_id == "static_pak40_he"));

    // 2. Load Kafar Halab AAS 128 in CalcApp and test 1-click snapping onto `zu232_mounted`.
    let context = Context::default();
    let mut app = CalcApp::headless(Args::default()).expect("app");
    let info = MapCatalog::load_default()
        .expect("maps")
        .get("kafar_halab")
        .expect("kafar_halab")
        .clone();
    let ground = Heightmap::new(3, info.size, info.height_scale, vec![0; 9]).expect("flat");
    let image = eframe::egui::ColorImage::filled([4, 4], eframe::egui::Color32::GRAY);
    app.install_map(
        &context,
        LoadedMap {
            name: "kafar_halab".to_owned(),
            info: info.clone(),
            ground,
            minimap: image.clone(),
            contours: image,
        },
    );
    app.select_layer("gpm_cq/128");
    assert!(app.emplacements_enabled());

    // Initial render so canvas rect & view are established.
    let desktop = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 820.0));
    run(
        &mut app,
        &context,
        RawInput {
            screen_rect: Some(desktop),
            ..Default::default()
        },
    );

    // 1-click directly on the `zu232_mounted` emplacement pin on the map canvas!
    let pin_world = zu.map_xy(info.size);
    let pin_screen = app
        .view()
        .expect("view")
        .to_screen(app.canvas_rect().expect("canvas"), pin_world);
    app.set_click_mode(ClickMode::Pan);
    for pressed in [true, false] {
        run(
            &mut app,
            &context,
            RawInput {
                screen_rect: Some(desktop),
                events: vec![
                    Event::PointerMoved(pin_screen),
                    Event::PointerButton {
                        pos: pin_screen,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
        );
    }
    assert!(
        app.snapped_emplacement().is_some(),
        "clicking static pin in Pan mode must snap YOU onto emplacement"
    );
    assert!(close(app.mission.launcher.expect("snapped YOU"), pin_world));
    assert_eq!(app.snapped_emplacement().unwrap().weapon_id, "static_zu232_mounted");

    // Target straight ahead of gun facing -> inside ±140° traverse.
    let (sin_f, cos_f) = f64::from(zu.yaw_deg).to_radians().sin_cos();
    let ahead = Vec2::new(
        (pin_world.x + sin_f * 600.0).clamp(10.0, info.size - 10.0),
        (pin_world.y - cos_f * 600.0).clamp(10.0, info.size - 10.0),
    );
    app.mission.aim_at(ahead);
    assert!(app.active_traverse().expect("traverse").within_arc);

    // Target 180° behind gun facing -> OUT OF TRAVERSE (~40° past ±140° limit).
    let behind = Vec2::new(
        (pin_world.x - sin_f * 600.0).clamp(10.0, info.size - 10.0),
        (pin_world.y + cos_f * 600.0).clamp(10.0, info.size - 10.0),
    );
    app.mission.aim_at(behind);
    let tr = app.active_traverse().expect("traverse behind");
    assert!(!tr.within_arc);
    assert!(tr.outside_deg.abs() > 35.0, "expected ~40 deg exceed, got {tr:?}");

    // Render both desktop and narrow mobile with traverse cone + OUT OF TRAVERSE banner.
    for size in [vec2(1280.0, 820.0), vec2(390.0, 844.0)] {
        run(
            &mut app,
            &context,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            },
        );
        assert!(app.canvas_rect().is_some());
    }

    // 3. Snap to a ZiS-3 on Kafar Halab AAS 64 and verify 1-tap HE <-> AP ammo toggle.
    app.select_layer("gpm_cq/64");
    let zis_idx = app
        .active_dod_layer()
        .unwrap()
        .emplacements
        .iter()
        .position(|e| e.weapon_id == "static_zis3_he")
        .expect("kafar ZiS-3");
    assert!(app.snap_to_emplacement(zis_idx));
    assert!(app.toggle_emplacement_ammo());
    assert!(app.toggle_emplacement_ammo());

    // 4. Hotkey E toggles static emplacement layer cleanly.
    run(
        &mut app,
        &context,
        RawInput {
            screen_rect: Some(desktop),
            events: vec![Event::Key {
                key: Key::E,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            ..Default::default()
        },
    );
    assert!(!app.emplacements_enabled());
}

#[test]
fn mobile_360pt_readout_bar_and_landscape_keypad_render_without_overlap() {
    use eframe::egui::Shape;

    let context = Context::default();
    let mut app = CalcApp::headless(Args::default()).expect("app");
    // `fallujah_west` (< 2 km) forces the `NO MORTAR` badge on the default M252 weapon.
    app.install_map(&context, flat_map());
    app.mission.launcher = Some(Vec2::new(500.0, 500.0));
    app.mission.aim_at(Vec2::new(900.0, 500.0));

    let phone = vec2(360.0, 800.0);
    let mut last_out = None;
    for _ in 0..2 {
        let mut out = context.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, phone)),
                ..Default::default()
            },
            |ui| app.draw(ui),
        );
        out.textures_delta.clear();
        last_out = Some(out);
    }
    let out = last_out.expect("frame");
    let mut items: Vec<(String, Rect, Rect)> = Vec::new();
    for clipped in &out.shapes {
        if let Shape::Text(t) = &clipped.shape {
            let txt = t.galley.text().to_owned();
            if matches!(txt.as_str(), "COPY" | "FIRED" | "NO MORTAR") {
                items.push((txt, Rect::from_min_size(t.pos, t.galley.size()), clipped.clip_rect));
            }
        }
    }
    let find = |needle: &str| {
        items
            .iter()
            .find(|(s, _, _)| s == needle)
            .map(|(_, r, clip)| (*r, *clip))
    };
    let (copy_r, copy_clip) = find("COPY").expect("COPY button visible at 360 pt");
    let (fired_r, fired_clip) = find("FIRED").expect("FIRED button visible at 360 pt");
    let (badge_r, badge_clip) = find("NO MORTAR").expect("NO MORTAR badge visible on fallujah_west");
    assert!(copy_r.max.x <= copy_clip.max.x.min(360.0) + 0.5, "COPY clipped: {copy_r:?} in {copy_clip:?}");
    assert!(fired_r.max.x <= fired_clip.max.x + 0.5, "FIRED clipped: {fired_r:?} in {fired_clip:?}");
    assert!(badge_r.max.x <= badge_clip.max.x + 0.5, "NO MORTAR clipped: {badge_r:?} in {badge_clip:?}");
    assert!(fired_r.max.x <= copy_r.min.x + 1.0, "FIRED overlaps COPY: {fired_r:?} vs {copy_r:?}");
    assert!(
        badge_r.max.x <= fired_r.min.x + 1.0,
        "NO MORTAR badge overlaps FIRED: {badge_r:?} vs {fired_r:?}"
    );

    // Render 640x360 landscape with GridPicker open inside its ScrollArea and verify it fits.
    app.keypad.open_for(pr_app::keypad::PickerTarget::Target, None);
    let mut ls_out = None;
    for _ in 0..2 {
        let mut out = context.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640.0, 360.0))),
                ..Default::default()
            },
            |ui| app.draw(ui),
        );
        out.textures_delta.clear();
        ls_out = Some(out);
    }
    let ls_out = ls_out.expect("landscape frame");
    let has_shooter_tab = ls_out.shapes.iter().any(|c| {
        matches!(&c.shape, Shape::Text(t) if t.galley.text() == "SHOOTER" && t.pos.y >= 0.0 && t.pos.y < 360.0)
    });
    assert!(has_shooter_tab, "expected SHOOTER tab visible in 640x360 landscape keypad");
    assert!(app.canvas_rect().is_some_and(|r| r.height() > 0.0 && r.max.y <= 360.0));
}
