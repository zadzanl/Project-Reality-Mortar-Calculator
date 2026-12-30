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
        dsm: None,
        buildings: None,
        roads: None,
        roads_note: None,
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
            dsm: None,
            buildings: None,
            roads: None,
            roads_note: None,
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
            dsm: None,
            buildings: None,
            roads: None,
            roads_note: None,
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
            dsm: None,
            buildings: None,
            roads: None,
            roads_note: None,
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
            dsm: None,
            buildings: None,
            roads: None,
            roads_note: None,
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

    // Verify the WEAPON dropdown stays inside safe insets, and flips upward
    // when less than 130 pt remains above SafeInsets.bottom.
    let weapon_btn = combo_rects
        .iter()
        .find(|(name, _)| *name == "weapon")
        .expect("weapon combo")
        .1;
    tap(&mut app, weapon_btn.center());
    run(&mut app, &context, mobile_input(Vec::new()));
    let weapon_popup = app.open_popup_rect().expect("weapon popup rect");
    assert!(weapon_popup.bottom() <= safe_bottom + 0.5);
    assert!(weapon_popup.top() >= safe_top - 0.5);
    let canvas_center = app.canvas_rect().expect("canvas").center();
    tap(&mut app, canvas_center);
    run(&mut app, &context, mobile_input(Vec::new()));
    assert!(!Popup::is_any_open(&context));

    // Use a shorter viewport (600 pt) so < 130 pt remains below the weapon button, forcing upward flip.
    let short_screen = Rect::from_min_size(Pos2::ZERO, vec2(390.0, 600.0));
    let short_input = |events: Vec<Event>| RawInput {
        screen_rect: Some(short_screen),
        events,
        ..Default::default()
    };
    for _ in 0..2 {
        run(&mut app, &context, short_input(Vec::new()));
    }
    let output_tight = context.run_ui(short_input(Vec::new()), |ui| app.draw(ui));
    let tight_weapon_btn = output_tight
        .platform_output
        .accesskit_update
        .iter()
        .flat_map(|u| u.nodes.iter())
        .find(|(_id, w)| {
            w.role() == eframe::egui::accesskit::Role::ComboBox
                && w.value().is_some_and(|v| v.contains("M252") || v.contains("mortar"))
        })
        .and_then(|(_id, w)| w.bounds())
        .map(|b| {
            Rect::from_min_max(
                Pos2::new(b.x0 as f32, b.y0 as f32),
                Pos2::new(b.x1 as f32, b.y1 as f32),
            )
        })
        .expect("tight weapon combo");
    let tap_short = |app: &mut CalcApp, pos: Pos2| {
        for pressed in [true, false] {
            run(
                app,
                &context,
                short_input(vec![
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
    tap_short(&mut app, tight_weapon_btn.center());
    run(&mut app, &context, short_input(Vec::new()));
    let tight_weapon_popup = app.open_popup_rect().expect("tight weapon popup rect");
    let tight_safe_bottom = short_screen.bottom() - insets.bottom;
    assert!(
        tight_weapon_popup.bottom() <= tight_weapon_btn.top() + 1.0,
        "low-on-sheet weapon popup should flip upward above button: popup={tight_weapon_popup:?}, btn={tight_weapon_btn:?}"
    );
    assert!(tight_weapon_popup.bottom() <= tight_safe_bottom + 0.5);
    assert!(tight_weapon_popup.top() >= safe_top - 0.5);
    let canvas_center = app.canvas_rect().expect("canvas").center();
    tap_short(&mut app, canvas_center);
    run(&mut app, &context, short_input(Vec::new()));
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
            dsm: None,
            buildings: None,
            roads: None,
            roads_note: None,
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

#[test]
fn mobile_park_ring_does_not_hide_no_shot_or_dod_warnings() {
    use eframe::egui::Shape;
    use pr_core::bf2_to_map;

    let context = Context::default();
    let mut app = CalcApp::headless(Args {
        map: Some("adak".to_owned()),
        weapon: Some("mortar_m252".to_owned()),
        park_ring: true,
        ..Args::default()
    })
    .expect("app");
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
            dsm: None,
            buildings: None,
            roads: None,
            roads_note: None,
        },
    );
    app.select_layer("gpm_cq/128");
    // 1. Launcher inside Blue DOD -> IN DOD must beat PARK RING cue.
    app.mission.launcher = Some(bf2_to_map(67.532, 1769.240, info.size));
    app.mission.add_target(bf2_to_map(-481.952, -392.716, info.size));
    let phone = vec2(390.0, 823.0);
    let mut last_out = None;
    for _ in 0..3 {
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
    let has_dod_or_noshot = out.shapes.iter().any(|c| {
        matches!(&c.shape, Shape::Text(t) if t.galley.text() == "IN DOD" || t.galley.text() == "NO SHOT")
    });
    assert!(
        has_dod_or_noshot,
        "PARK RING must not hide IN DOD or NO SHOT in mobile readout bar"
    );

    // 2. Out-of-range target outside DOD -> NO SHOT must beat PARK RING cue.
    app.mission.launcher = Some(Vec2::new(100.0, 100.0));
    app.mission.targets[0].at = Vec2::new(info.size - 100.0, info.size - 100.0);
    let mut last_out = None;
    for _ in 0..3 {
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
    let has_no_shot = out
        .shapes
        .iter()
        .any(|c| matches!(&c.shape, Shape::Text(t) if t.galley.text() == "NO SHOT"));
    assert!(
        has_no_shot,
        "PARK RING must not hide NO SHOT for out-of-range targets on mobile"
    );
}

#[test]
fn mobile_keypad_picker_allocates_full_height_on_390x823() {
    use eframe::egui::Shape;
    use pr_app::keypad::{PickerStep, PickerTarget};

    let context = Context::default();
    let mut app = CalcApp::headless(Args::default()).expect("app");
    app.install_map(&context, flat_map());
    app.keypad.open_for(PickerTarget::Target, None);
    let phone = vec2(390.0, 823.0);

    for (step, expected_label) in [
        (PickerStep::Column, "M"),
        (PickerStep::Row, "13"),
        (PickerStep::Keypad, "3"),
    ] {
        app.keypad.step = step;
        let mut last_out = None;
        for _ in 0..3 {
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
        let found = out.shapes.iter().any(|c| {
            if let Shape::Text(t) = &c.shape {
                if t.galley.text() == expected_label {
                    let r = Rect::from_min_size(t.pos, t.galley.size());
                    return r.top() >= c.clip_rect.top() - 1.0
                        && r.bottom() <= c.clip_rect.bottom() + 1.0
                        && r.bottom() <= phone.y;
                }
            }
            false
        });
        assert!(
            found,
            "step {step:?}: expected bottom row cell '{expected_label}' inside visible clip rect on 390x823"
        );
    }
}

#[test]
fn toggle_tile_uses_dynamic_fg_colors_for_inactive_active_and_hovered() {
    use eframe::egui::{Color32, Shape};

    let context = Context::default();
    let mut app = CalcApp::headless(Args::default()).expect("app");
    app.install_map(&context, flat_map());
    let desktop = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 820.0));

    // Frame 1: `GRID` starts active (true), `LABELS` starts inactive (false).
    let mut out = context.run_ui(
        RawInput {
            screen_rect: Some(desktop),
            ..Default::default()
        },
        |ui| app.draw(ui),
    );
    out.textures_delta.clear();

    let find_text = |shapes: &[eframe::epaint::ClippedShape], label: &str| {
        shapes.iter().find_map(|c| match &c.shape {
            Shape::Text(t) if t.galley.text() == label => Some((
                Rect::from_min_size(t.pos, t.galley.size()),
                t.fallback_color,
                t.galley.job.sections.first().map(|s| s.format.color),
            )),
            _ => None,
        })
    };

    let (labels_rect, labels_fb, labels_sec) = find_text(&out.shapes, "LABELS").expect("LABELS");
    let (_, grid_fb, grid_sec) = find_text(&out.shapes, "GRID").expect("GRID");
    assert_eq!(labels_sec, Some(Color32::PLACEHOLDER));
    assert_eq!(grid_sec, Some(Color32::PLACEHOLDER));
    assert_eq!(labels_fb, Color32::from_rgb(0x8A, 0x96, 0xA3), "inactive LABELS uses DARK.muted");
    assert_eq!(grid_fb, Color32::from_rgb(0xF5, 0xF7, 0xFA), "active GRID uses DARK.text");

    // Frame 2: hover `LABELS` -> fallback color must invert to DARK.inverted_fg (#0A0D11).
    let mut hover_out = context.run_ui(
        RawInput {
            screen_rect: Some(desktop),
            events: vec![Event::PointerMoved(labels_rect.center())],
            ..Default::default()
        },
        |ui| app.draw(ui),
    );
    hover_out.textures_delta.clear();
    let (_, hover_fb, _) = find_text(&hover_out.shapes, "LABELS").expect("hovered LABELS");
    assert_eq!(
        hover_fb,
        Color32::from_rgb(0x0A, 0x0D, 0x11),
        "hovered toggle_tile must render inverted_fg (#0A0D11)"
    );
}

#[test]
fn fit_animation_completes_and_cancels_on_drag() {
    use eframe::egui::Shape;

    let context = Context::default();
    let mut app = CalcApp::headless(Args::default()).expect("app");
    app.install_map(&context, flat_map());
    let desktop = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 820.0));
    let frame_at = |app: &mut CalcApp, time_s: f64, events: Vec<Event>| {
        let mut out = context.run_ui(
            RawInput {
                screen_rect: Some(desktop),
                time: Some(time_s),
                events,
                ..Default::default()
            },
            |ui| app.draw(ui),
        );
        out.textures_delta.clear();
        out
    };

    // Initial layout establishes canvas rect & fitted view.
    let out0 = frame_at(&mut app, 0.0, Vec::new());
    frame_at(&mut app, 0.05, Vec::new());
    let fit_view = app.view().expect("fit view");
    let fit_btn = out0
        .shapes
        .iter()
        .find_map(|c| match &c.shape {
            Shape::Text(t) if t.galley.text() == "FIT" => {
                Some(Rect::from_min_size(t.pos, t.galley.size()).center())
            }
            _ => None,
        })
        .expect("FIT button");

    // Pan away from fit via drag.
    let c = app.canvas_rect().expect("canvas").center();
    frame_at(
        &mut app,
        0.1,
        vec![
            Event::PointerMoved(c),
            Event::PointerButton {
                pos: c,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    frame_at(&mut app, 0.12, vec![Event::PointerMoved(c + vec2(120.0, 80.0))]);
    frame_at(
        &mut app,
        0.14,
        vec![Event::PointerButton {
            pos: c + vec2(120.0, 80.0),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert!((app.view().unwrap().centre.x - fit_view.centre.x).abs() > 10.0);

    // Click FIT -> animation interpolates mid-flight and finishes cleanly at fit_view.
    frame_at(
        &mut app,
        0.20,
        vec![
            Event::PointerMoved(fit_btn),
            Event::PointerButton {
                pos: fit_btn,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    frame_at(
        &mut app,
        0.21,
        vec![Event::PointerButton {
            pos: fit_btn,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
    );
    let mid = frame_at(&mut app, 0.27, Vec::new());
    let mid_view = app.view().unwrap();
    assert!((mid_view.centre.x - fit_view.centre.x).abs() > 1.0, "animating mid-flight");
    assert!(
        mid.viewport_output
            .values()
            .any(|v| v.repaint_delay.is_zero()),
        "in-flight FIT animation must request repaint"
    );

    // Finish past 180ms -> settles exact at fit_view; run extra frame to let egui's
    // one-shot button hover transition clear before asserting idle repaint_delay.
    frame_at(&mut app, 0.45, Vec::new());
    let done = frame_at(&mut app, 0.47, Vec::new());
    assert!((app.view().unwrap().centre.x - fit_view.centre.x).abs() < 0.1);
    assert!(
        done.viewport_output
            .values()
            .all(|v| !v.repaint_delay.is_zero()),
        "settled FIT animation must stop continuous repaints"
    );

    // Start another FIT animation after panning away, then verify drag cancels it immediately.
    frame_at(
        &mut app,
        0.5,
        vec![
            Event::PointerMoved(c),
            Event::PointerButton {
                pos: c,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    frame_at(&mut app, 0.52, vec![Event::PointerMoved(c + vec2(120.0, 0.0))]);
    frame_at(
        &mut app,
        0.54,
        vec![Event::PointerButton {
            pos: c + vec2(120.0, 0.0),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
    );
    frame_at(
        &mut app,
        0.60,
        vec![
            Event::PointerMoved(fit_btn),
            Event::PointerButton {
                pos: fit_btn,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    frame_at(
        &mut app,
        0.61,
        vec![Event::PointerButton {
            pos: fit_btn,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
    );
    frame_at(&mut app, 0.65, Vec::new());
    // Cancel by starting a drag on the map.
    frame_at(
        &mut app,
        0.66,
        vec![
            Event::PointerMoved(c),
            Event::PointerButton {
                pos: c,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    frame_at(&mut app, 0.68, vec![Event::PointerMoved(c + vec2(80.0, 0.0))]);
    let dragged_x = app.view().unwrap().centre.x;
    frame_at(
        &mut app,
        0.70,
        vec![Event::PointerButton {
            pos: c + vec2(80.0, 0.0),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
    );
    // Advance well past 180ms FIT duration: view must stay where dragged (not snap to fit_view)
    // and emit zero immediate repaint requests.
    frame_at(&mut app, 0.90, Vec::new());
    let settled_after_drag = frame_at(&mut app, 0.92, Vec::new());
    assert!(
        (app.view().unwrap().centre.x - dragged_x).abs() < 0.5,
        "drag must cancel FIT animation instead of snapping back"
    );
    assert!(
        (app.view().unwrap().centre.x - fit_view.centre.x).abs() > 10.0,
        "view must not snap to fit_view after drag cancellation"
    );
    assert!(
        settled_after_drag
            .viewport_output
            .values()
            .all(|v| !v.repaint_delay.is_zero()),
        "cancelled FIT animation must stop continuous repaints"
    );
}

#[test]
fn mobile_target_stepper_renders_when_multiple_targets() {
    use eframe::egui::Shape;

    let context = Context::default();
    let mut app = CalcApp::headless(Args::default()).expect("app");
    app.install_map(&context, flat_map());
    // Use an available weapon on fallujah_west (no `NO MORTAR` badge) so the inline stepper fits.
    app.select_weapon("gl_m16a4");
    app.mission.launcher = Some(Vec2::new(200.0, 500.0));
    app.mission.add_target(Vec2::new(400.0, 500.0));
    let phone = vec2(390.0, 823.0);

    let mut out1 = context.run_ui(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, phone)),
            ..Default::default()
        },
        |ui| app.draw(ui),
    );
    out1.textures_delta.clear();
    let has_stepper_1 = out1.shapes.iter().any(|c| {
        matches!(&c.shape, Shape::Text(t) if t.galley.text() == "T1/1" || t.galley.text() == "T1/2")
    });
    assert!(!has_stepper_1, "stepper must stay hidden for single target");

    app.mission.add_target(Vec2::new(450.0, 500.0));
    app.mission.active = 0;
    let mut out2 = context.run_ui(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, phone)),
            ..Default::default()
        },
        |ui| app.draw(ui),
    );
    out2.textures_delta.clear();
    let has_stepper_2 = out2
        .shapes
        .iter()
        .any(|c| matches!(&c.shape, Shape::Text(t) if t.galley.text() == "T1/2"));
    assert!(has_stepper_2, "expected T1/2 mobile stepper when targets.len() > 1");
}

#[test]
fn mobile_legend_popup_and_tabs_work_without_dropping_pins() {
    use eframe::egui::Shape;

    let context = Context::default();
    let mut app = CalcApp::headless(Args::default()).expect("app");
    app.install_map(&context, flat_map());
    let start_launcher = Vec2::new(250.0, 450.0);
    let start_target = Vec2::new(650.0, 450.0);
    app.mission.launcher = Some(start_launcher);
    app.mission.aim_at(start_target);
    let phone = vec2(390.0, 823.0);

    let run = |app: &mut CalcApp, events: Vec<Event>| {
        let mut out = context.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, phone)),
                events,
                ..Default::default()
            },
            |ui| app.draw(ui),
        );
        out.textures_delta.clear();
        out
    };
    let find_text = |out: &eframe::egui::FullOutput, needle: &str| -> Option<Pos2> {
        out.shapes.iter().find_map(|c| match &c.shape {
            Shape::Text(t) if t.galley.text().contains(needle) => {
                Some(t.pos + t.galley.size() * 0.5)
            }
            _ => None,
        })
    };
    let click = |app: &mut CalcApp, pos: Pos2| {
        run(
            app,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        run(
            app,
            vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
        );
        run(app, Vec::new())
    };

    let initial = run(&mut app, Vec::new());
    // Put mobile tap bar into TARGET mode before opening MAP LEGEND so an unguarded
    // outside tap on the map would have moved the target pin.
    let target_mode_btn = initial
        .shapes
        .iter()
        .find_map(|c| match &c.shape {
            Shape::Text(t) if t.galley.text() == "TARGET" => Some(t.pos + t.galley.size() * 0.5),
            _ => None,
        })
        .expect("TARGET tap bar button");
    let armed = click(&mut app, target_mode_btn);
    let legend_pos = find_text(&armed, "MAP LEGEND").expect("MAP LEGEND bar");

    // Tap MAP LEGEND bar -> popup opens with DOD/STATIC toggles; tapping outside closes
    // the popup without dropping or moving pins even in TARGET tap mode.
    let opened = click(&mut app, legend_pos);
    assert!(
        find_text(&opened, "DOD").is_some() || find_text(&opened, "OVERLAY").is_some(),
        "expected MAP LEGEND popup contents after tapping legend bar"
    );
    let dismissed = click(&mut app, Pos2::new(195.0, 260.0));
    assert_eq!(app.mission.launcher, Some(start_launcher));
    assert_eq!(app.mission.active_target().map(|t| t.at), Some(start_target));

    // Switch to OFFSET tab -> shows height offset & spotter controls.
    let offset_tab = find_text(&dismissed, "OFFSET").expect("OFFSET tab");
    let offset_out = click(&mut app, offset_tab);
    assert!(
        find_text(&offset_out, "YOU HEIGHT").is_some(),
        "expected YOU HEIGHT section on OFFSET tab"
    );

    // Switch to DISPLAY tab -> shows display options (including CONTOURS / GRAVITY).
    let display_tab = find_text(&offset_out, "DISPLAY").expect("DISPLAY tab");
    let display_out = click(&mut app, display_tab);
    assert!(
        find_text(&display_out, "CONTOURS").is_some(),
        "expected CONTOURS toggle on DISPLAY tab"
    );
}

#[test]
fn elevation_profile_hover_readout_and_narrow_3_tick_layout() {
    use eframe::egui::Shape;

    let context = Context::default();
    let mut app = CalcApp::headless(Args::default()).expect("app");
    app.install_map(&context, flat_map());
    app.mission.launcher = Some(Vec2::new(200.0, 500.0));
    app.mission.aim_at(Vec2::new(1000.0, 500.0));

    let run_size = |app: &mut CalcApp, size: eframe::egui::Vec2, events: Vec<Event>| {
        let mut out = context.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |ui| app.draw(ui),
        );
        out.textures_delta.clear();
        out
    };

    // Wide desktop: 5 X-axis ticks (0m, 200m, 400m, 600m, 800m) + hover pill on side_view.
    let wide = vec2(1200.0, 760.0);
    let wide_out = run_size(&mut app, wide, Vec::new());
    let has_quarter_tick = wide_out
        .shapes
        .iter()
        .any(|c| matches!(&c.shape, Shape::Text(t) if t.galley.text() == "200m"));
    assert!(has_quarter_tick, "expected 5-tick 25% X label (200m) on wide profile");
    let has_neg_zero = wide_out
        .shapes
        .iter()
        .any(|c| matches!(&c.shape, Shape::Text(t) if t.galley.text() == "-0m"));
    assert!(!has_neg_zero, "profile axis must never display -0m");

    // Hover over the bottom profile strip to trigger the interactive readout pill.
    let hover_out = run_size(&mut app, wide, vec![Event::PointerMoved(Pos2::new(450.0, 700.0))]);
    let has_hover_pill = hover_out.shapes.iter().any(|c| {
        matches!(&c.shape, Shape::Text(t) if t.galley.text().contains("GND") && t.galley.text().contains("ARC"))
    });
    assert!(has_hover_pill, "hovering side_view must render distance/GND/ARC readout pill");

    // Narrower desktop window where profile plot_rect.width() < 380 pt -> 3 X-axis ticks (no 200m).
    let narrow_desktop = vec2(740.0, 760.0);
    let narrow_out = run_size(&mut app, narrow_desktop, Vec::new());
    let has_mid_tick = narrow_out
        .shapes
        .iter()
        .any(|c| matches!(&c.shape, Shape::Text(t) if t.galley.text() == "400m"));
    let has_quarter_narrow = narrow_out
        .shapes
        .iter()
        .any(|c| matches!(&c.shape, Shape::Text(t) if t.galley.text() == "200m"));
    assert!(has_mid_tick, "expected 50% X label (400m) on narrow profile");
    assert!(
        !has_quarter_narrow,
        "expected 3-tick X layout without 25% tick when plot width < 380 pt"
    );
}

#[test]
fn operation_soul_rebel_carrier_and_island_sams_snap_and_toggle() {
    use pr_assets::load_default_dod_catalog;

    // 1. Verify extracted nested ship/ATC pins in bundled dod_layers.bin.
    let dod = load_default_dod_catalog().expect("dod catalog");
    let osr = dod
        .layer("operation_soul_rebel", Some("gpm_cq/64"))
        .expect("operation_soul_rebel gpm_cq/64");
    let carrier_pins: Vec<_> = osr
        .emplacements
        .iter()
        .enumerate()
        .filter(|(_, e)| e.weapon_id == "static_seasparrow")
        .collect();
    assert_eq!(carrier_pins.len(), 2, "HMS Illustrious must expose 2 SAM/CIWS turrets");
    for (_, pin) in &carrier_pins {
        assert_eq!(pin.alt_weapon_id.as_deref(), Some("static_phalanx_ciws"));
        assert_eq!(pin.team, 2);
        assert!(pin.bf2_x > 1400.0 && pin.bf2_z < -1600.0, "unexpected carrier pin {pin:?}");
    }
    let sa3_count = osr
        .emplacements
        .iter()
        .filter(|e| e.weapon_id == "static_sa3_goa" && e.team == 1)
        .count();
    let zpu_count = osr
        .emplacements
        .iter()
        .filter(|e| e.weapon_id == "static_zpu4" && e.team == 1)
        .count();
    assert_eq!(sa3_count, 4, "ru_atc_cuba must expose 4 SA-3 launchers");
    assert_eq!(zpu_count, 3, "ru_atc_cuba must expose 3 ZPU-4 mounts");

    let damascus = dod
        .layer("road_to_damascus", Some("gpm_cq/64"))
        .expect("road_to_damascus gpm_cq/64");
    assert!(
        damascus.emplacements.iter().any(|e| e.weapon_id == "atgm_spike"),
        "road_to_damascus must expose deployed Spike LR pin"
    );

    // 2. Load operation_soul_rebel, snap onto HMS Illustrious turret, verify deck offset & SAM/CIWS toggle.
    let context = Context::default();
    let mut app = CalcApp::headless(Args::default()).expect("app");
    let info = MapCatalog::load_default()
        .expect("maps")
        .get("operation_soul_rebel")
        .expect("operation_soul_rebel")
        .clone();
    // Simulate sea level heightmap (water_level = 20.8 m).
    let ground = Heightmap::new(3, info.size, info.height_scale, vec![0; 9])
        .expect("flat")
        .with_water_level(info.water_level);
    let image = eframe::egui::ColorImage::filled([4, 4], eframe::egui::Color32::GRAY);
    app.install_map(
        &context,
        LoadedMap {
            name: "operation_soul_rebel".to_owned(),
            info: info.clone(),
            ground,
            minimap: image.clone(),
            contours: image,
            dsm: None,
            buildings: None,
            roads: None,
            roads_note: None,
        },
    );
    app.select_layer("gpm_cq/64");

    let (carrier_idx, carrier_emp) = carrier_pins
        .iter()
        .max_by(|a, b| a.1.bf2_y.total_cmp(&b.1.bf2_y))
        .expect("fore turret");
    assert!(app.snap_to_emplacement(*carrier_idx));
    assert_eq!(app.snapped_emplacement().unwrap().weapon_id, "static_seasparrow");
    // Fore deck at y=32.3 m over 20.8 m water -> +11.5 m launcher offset auto-populated.
    let expected_offset = f64::from(carrier_emp.bf2_y) - info.water_level.unwrap_or(0.0);
    assert!(
        (app.mission.launcher_offset_m - expected_offset).abs() < 0.2,
        "expected deck offset ~{expected_offset:.1} m, got {:.1} m",
        app.mission.launcher_offset_m
    );

    // Target 1500 m NW toward Folly Bay, toggle SAM <-> CIWS, and render both desktop & mobile.
    let launcher = app.mission.launcher.expect("launcher");
    app.mission.aim_at(Vec2::new(launcher.x - 1060.0, launcher.y - 1060.0));
    assert!(app.toggle_emplacement_ammo(), "must toggle SAM -> CIWS");
    assert!(app.toggle_emplacement_ammo(), "must toggle CIWS -> SAM");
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
}

#[test]
fn buildings_dsm_ui_shortcuts_roof_hints_set_roof_and_blocking_banners() {
    use eframe::egui::Shape;
    use pr_app::buildings::buildings_image;
    use pr_core::{DsmGrid, DsmTile, DSM_TILE_CELLS, DSM_TILE_DIM};

    let context = Context::default();
    let mut app = CalcApp::headless(Args::default()).expect("app");
    let info = MapCatalog::load_default()
        .expect("maps")
        .get("fallujah_west")
        .expect("fallujah_west")
        .clone();
    // Flat ground at 50.0 m ASL.
    let level = (50.0 / info.height_scale * 65535.0).round() as u16;
    let ground = Heightmap::new(3, info.size, info.height_scale, vec![level; 9]).expect("flat");
    let image = eframe::egui::ColorImage::filled([4, 4], eframe::egui::Color32::GRAY);

    // Tile (tx=15, ty=15) -> x in [480, 512), y in [480, 512) and (tx=16, ty=16) -> [512, 544)
    // both carry an 18.0 m building so map center (512, 512) AND launcher (504, 496) sit on a roof.
    // Tile (tx=18, ty=15) -> x in [576, 608) has a 40.0 m blocking wall at x=590.
    let mut t_roof = Box::new([0u8; DSM_TILE_CELLS]);
    for ly in 0..DSM_TILE_DIM {
        for lx in 16..DSM_TILE_DIM {
            t_roof[ly * DSM_TILE_DIM + lx] = 36; // 18.0 m AGL
        }
    }
    let mut t_center = Box::new([0u8; DSM_TILE_CELLS]);
    t_center[0] = 36; // 18.0 m AGL at (512, 512) for center reticle check
    let mut t_wall = Box::new([0u8; DSM_TILE_CELLS]);
    for ly in 0..DSM_TILE_DIM {
        t_wall[ly * DSM_TILE_DIM + 14] = 80; // 40.0 m AGL at x=590
    }
    let dsm = DsmGrid::new(
        1024,
        1.0,
        0.5,
        vec![
            DsmTile { tx: 15, ty: 15, heights: t_roof },
            DsmTile { tx: 18, ty: 15, heights: t_wall },
            DsmTile { tx: 16, ty: 16, heights: t_center },
        ],
    )
    .expect("dsm");
    let bldg_img = buildings_image(&dsm);
    app.install_map(
        &context,
        LoadedMap {
            name: "fallujah_west".to_owned(),
            info,
            ground,
            minimap: image.clone(),
            contours: image,
            dsm: Some(dsm),
            buildings: Some(bldg_img),
            roads: None,
            roads_note: None,
        },
    );

    assert!(app.has_dsm());
    assert!(!app.buildings_enabled());
    assert!(app.building_occlusion_enabled());

    // 1. Key::B toggles buildings overlay and Key::R enables center reticle.
    let desktop = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 960.0));
    run(
        &mut app,
        &context,
        RawInput {
            screen_rect: Some(desktop),
            events: vec![
                Event::Key {
                    key: Key::B,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                },
                Event::Key {
                    key: Key::R,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                },
            ],
            ..Default::default()
        },
    );
    assert!(app.buildings_enabled());

    // 2. Place launcher on 18.0 m roof (504, 496) and ATGM target behind 40.0 m wall (680, 496).
    app.select_weapon("atgm_tow");
    app.mission.launcher = Some(Vec2::new(504.0, 496.0));
    app.mission.add_target(Vec2::new(680.0, 496.0));

    let mut out = context.run_ui(
        RawInput {
            screen_rect: Some(desktop),
            ..Default::default()
        },
        |ui| app.draw(ui),
    );
    out.textures_delta.clear();

    let view = app.view().expect("view");
    let canvas_rect = app.canvas_rect().expect("canvas_rect");
    let roof_screen = view.to_screen(canvas_rect, Vec2::new(504.0, 496.0));

    let mut out = context.run_ui(
        RawInput {
            screen_rect: Some(desktop),
            events: vec![Event::PointerMoved(roof_screen)],
            ..Default::default()
        },
        |ui| app.draw(ui),
    );
    out.textures_delta.clear();

    let text_shapes: Vec<(String, Rect)> = out
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            Shape::Text(t) => Some((t.galley.text().to_owned(), t.visual_bounding_rect())),
            _ => None,
        })
        .collect();
    let texts: Vec<&str> = text_shapes.iter().map(|(s, _)| s.as_str()).collect();

    // Both center reticle (at map center 512,512) and pointer hover (at 504,496) show ROOF +18.0 M.
    let roof_tag_count = texts.iter().filter(|t| t.contains("ROOF +18.0 M")).count();
    assert!(
        roof_tag_count >= 2,
        "expected >= 2 ROOF +18.0 M tags (reticle + hover), got {roof_tag_count} in {texts:?}"
    );
    // Desktop SET ROOF (+18.0 M) button fits cleanly within the right 312 pt sidebar without clipping.
    let (_, set_roof_rect) = text_shapes
        .iter()
        .find(|(t, _)| t == "SET ROOF (+18.0 M)")
        .expect("expected SET ROOF (+18.0 M) button");
    assert!(
        set_roof_rect.left() >= desktop.right() - 320.0 && set_roof_rect.right() <= desktop.right(),
        "SET ROOF button clipped outside right 312 pt sidebar: {set_roof_rect:?}"
    );
    // Clicking SET ROOF explicitly applies +18.0 m offset without auto-overwriting beforehand.
    assert_eq!(app.mission.launcher_offset_m, 0.0);
    let click_pos = set_roof_rect.center();
    run(
        &mut app,
        &context,
        RawInput {
            screen_rect: Some(desktop),
            events: vec![
                Event::PointerMoved(click_pos),
                Event::PointerButton {
                    pos: click_pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                Event::PointerButton {
                    pos: click_pos,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
            ..Default::default()
        },
    );
    assert!((app.mission.launcher_offset_m - 18.0).abs() < 1e-6);

    // Re-render from the rooftop (+18.0 m): now TOW clears its own 68 m roof and hits the 40 m wall (90 M ASL).
    let mut roof_out = context.run_ui(
        RawInput {
            screen_rect: Some(desktop),
            ..Default::default()
        },
        |ui| app.draw(ui),
    );
    roof_out.textures_delta.clear();
    let roof_texts: Vec<String> = roof_out
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            Shape::Text(t) => Some(t.galley.text().to_owned()),
            _ => None,
        })
        .collect();

    // Guided ATGM banner uses hit.surface_z (50 + 40 = 90 M ASL), not bare ground_z (50 M).
    assert!(
        roof_texts
            .iter()
            .any(|t| t.contains("LOS BLOCKED  |  BUILDING AT") && t.contains("(90 M ASL)")),
        "expected guided BUILDING banner with 90 M ASL in {roof_texts:?}"
    );
    // Profile header shows LOS BLOCKED · BLDG for guided ATGM.
    assert!(
        roof_texts.iter().any(|t| t == "LOS BLOCKED · BLDG"),
        "expected profile LOS BLOCKED · BLDG in {roof_texts:?}"
    );
    app.mission.launcher_offset_m = 0.0;

    // 3. Switch to indirect weapon (gl_m16a4) blocked by the same building -> BLDG crest in dial & BUILDING BLOCKED in profile.
    app.select_weapon("gl_m16a4");
    app.mission.launcher = Some(Vec2::new(400.0, 496.0));
    app.mission.targets[0].at = Vec2::new(680.0, 496.0);
    let mut out = context.run_ui(
        RawInput {
            screen_rect: Some(desktop),
            ..Default::default()
        },
        |ui| app.draw(ui),
    );
    out.textures_delta.clear();
    let texts: Vec<String> = out
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            Shape::Text(t) => Some(t.galley.text().to_owned()),
            _ => None,
        })
        .collect();
    assert!(
        texts.iter().any(|t| t == "BUILDING BLOCKED"),
        "expected profile BUILDING BLOCKED for ballistic weapon in {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t.starts_with("BLDG +") || t.starts_with("BLDG -")),
        "expected dial BLDG crest label in {texts:?}"
    );

    // 4. Mobile readout shows `BLDG BLK` badge when building blocks the shot, and DISPLAY tab exposes BLDG + BLDG OCCL.
    let phone = Rect::from_min_size(Pos2::ZERO, vec2(390.0, 844.0));
    let mut mobile_out = None;
    for _ in 0..3 {
        let mut out = context.run_ui(
            RawInput {
                screen_rect: Some(phone),
                ..Default::default()
            },
            |ui| app.draw(ui),
        );
        out.textures_delta.clear();
        mobile_out = Some(out);
    }
    let mobile_texts: Vec<String> = mobile_out
        .as_ref()
        .unwrap()
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            Shape::Text(t) => Some(t.galley.text().to_owned()),
            _ => None,
        })
        .collect();
    assert!(
        mobile_texts.iter().any(|t| t == "BLDG BLK"),
        "expected mobile BLDG BLK alert badge in {mobile_texts:?}"
    );

    // Tap DISPLAY tab on mobile bottom bar and confirm BLDG + BLDG OCCL toggle tiles appear.
    let display_btn = mobile_out
        .as_ref()
        .unwrap()
        .shapes
        .iter()
        .find_map(|c| match &c.shape {
            Shape::Text(t) if t.galley.text() == "DISPLAY" => Some(t.visual_bounding_rect().center()),
            _ => None,
        })
        .expect("mobile DISPLAY tab button");
    run(
        &mut app,
        &context,
        RawInput {
            screen_rect: Some(phone),
            events: vec![
                Event::PointerMoved(display_btn),
                Event::PointerButton {
                    pos: display_btn,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                Event::PointerButton {
                    pos: display_btn,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
            ..Default::default()
        },
    );
    let mut disp_out = context.run_ui(
        RawInput {
            screen_rect: Some(phone),
            ..Default::default()
        },
        |ui| app.draw(ui),
    );
    disp_out.textures_delta.clear();
    let disp_texts: Vec<String> = disp_out
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            Shape::Text(t) => Some(t.galley.text().to_owned()),
            _ => None,
        })
        .collect();
    assert!(
        disp_texts.iter().any(|t| t == "BLDG") && disp_texts.iter().any(|t| t == "BLDG OCCL"),
        "expected BLDG and BLDG OCCL toggles in mobile DISPLAY tab: {disp_texts:?}"
    );
}
