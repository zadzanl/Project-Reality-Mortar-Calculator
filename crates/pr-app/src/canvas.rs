//! The map: placing and dragging pins, panning, zooming, and BF5 toolbars.

use eframe::egui::{vec2, Align2, FontId, PointerButton, Pos2, Rect, Response, Sense, Ui};
use pr_core::Vec2;

use crate::app::CalcApp;
use crate::fire::Shot;
use crate::mission::MAX_TARGETS;
use crate::theme;
use crate::view::MapView;

/// How close (points) the pointer must be to a pin to grab it.
const GRAB_RADIUS_DESKTOP: f32 = 14.0;
const GRAB_RADIUS_TOUCH: f32 = 22.0;

/// What a plain click or tap on the map does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ClickMode {
    /// Taps do not move pins; dragging always pans the map.
    Pan,
    /// Plain click/tap sets the active target.
    #[default]
    Target,
    /// Plain click/tap adds a new target (`T2`, `T3`, ...).
    AddTarget,
    /// Plain click/tap sets the launcher/shooter position.
    Shooter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grab {
    Map,
    Shooter,
    Target(usize),
}

/// One-shot ease-out transition used exclusively by the `FIT` button.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FitAnim {
    pub from: MapView,
    pub to: MapView,
    pub start_s: f64,
    pub duration_s: f64,
}

#[derive(Default)]
pub(crate) struct CanvasState {
    pub view: Option<MapView>,
    pub rect: Option<Rect>,
    pub mode: ClickMode,
    /// When enabled, draws a fixed center crosshair for precision building drops.
    pub crosshair: bool,
    pub fit_anim: Option<FitAnim>,
    grab: Option<Grab>,
}

impl CanvasState {
    /// A new map starts fitted to the window (0ms instant, cancels any in-flight FIT anim).
    pub(crate) fn reset(&mut self) {
        self.view = None;
        self.fit_anim = None;
        self.grab = None;
    }

    /// Start a 180ms cubic ease-out FIT transition unless reduced motion is active.
    pub(crate) fn start_fit_anim(&mut self, map_size: f64, now_s: f64, anim_time_s: f32) {
        let (Some(from), Some(rect)) = (self.view, self.rect) else {
            self.view = None;
            self.fit_anim = None;
            return;
        };
        let to = MapView::fit(map_size, rect);
        if anim_time_s <= 0.0
            || ((from.centre.x - to.centre.x).hypot(from.centre.y - to.centre.y) < 0.5
                && (from.zoom - to.zoom).abs() < 1e-4)
        {
            self.view = Some(to);
            self.fit_anim = None;
            return;
        }
        self.fit_anim = Some(FitAnim {
            from,
            to,
            start_s: now_s,
            duration_s: 0.18,
        });
    }
}

fn on_map(spot: Vec2, size: f64) -> Vec2 {
    Vec2::new(spot.x.clamp(0.0, size), spot.y.clamp(0.0, size))
}

impl CalcApp {
    /// Desktop BF5 top map toolbar (sharp 0px monochrome tiles, white inversion when active).
    pub(crate) fn toolbar(&mut self, ui: &mut Ui) {
        const H: f32 = 26.0;
        let colours = theme::palette(self.settings.dark);
        ui.horizontal_wrapped(|ui| {
            let mode = &mut self.canvas.mode;
            if ui
                .add(theme::tile(
                    *mode == ClickMode::Target,
                    "TARGET",
                    colours,
                    vec2(62.0, H),
                ))
                .on_hover_text("Move active target")
                .clicked()
            {
                *mode = ClickMode::Target;
            }
            if ui
                .add(theme::tile(
                    *mode == ClickMode::AddTarget,
                    "+ TARGET",
                    colours,
                    vec2(72.0, H),
                ))
                .on_hover_text("Add target (Ctrl+click)")
                .clicked()
            {
                *mode = ClickMode::AddTarget;
            }
            if ui
                .add(theme::tile(
                    *mode == ClickMode::Shooter,
                    "SHOOTER",
                    colours,
                    vec2(68.0, H),
                ))
                .on_hover_text("Place shooter (Shift+click)")
                .clicked()
            {
                *mode = ClickMode::Shooter;
            }
            if ui
                .add(theme::tile(
                    *mode == ClickMode::Pan,
                    "PAN",
                    colours,
                    vec2(44.0, H),
                ))
                .on_hover_text("Lock pins while panning")
                .clicked()
            {
                *mode = ClickMode::Pan;
            }
            if ui
                .add(theme::tile(
                    self.canvas.crosshair,
                    "RETICLE",
                    colours,
                    vec2(66.0, H),
                ))
                .on_hover_text("Center-screen crosshair drop mode (R)")
                .clicked()
            {
                self.canvas.crosshair = !self.canvas.crosshair;
            }
            if self.canvas.crosshair {
                if ui
                    .add(theme::action("DROP YOU", vec2(74.0, H)))
                    .on_hover_text("Drop shooter at center reticle")
                    .clicked()
                {
                    self.drop_launcher_at_center();
                }
                let t_label = format!("DROP T{}", self.mission.active + 1);
                if ui
                    .add(theme::action(&t_label, vec2(66.0, H)))
                    .on_hover_text("Drop active target at center reticle")
                    .clicked()
                {
                    self.drop_target_at_center();
                }
            }
            ui.separator();
            if ui
                .add(theme::action("FIT", vec2(38.0, H)))
                .on_hover_text("Whole map (F)")
                .clicked()
            {
                if let Some(size) = self.map.as_ref().map(|m| m.info.size) {
                    let (now_s, anim_s) =
                        ui.ctx().input(|i| (i.time, ui.style().animation_time));
                    self.canvas.start_fit_anim(size, now_s, anim_s);
                } else {
                    self.canvas.reset();
                }
            }
            if theme::toggle_tile(ui, self.settings.grid, "GRID", colours, vec2(48.0, H))
                .on_hover_text("Grid lines (G)")
                .clicked()
            {
                self.settings.grid = !self.settings.grid;
            }
            if theme::toggle_tile(
                ui,
                self.settings.grid_labels,
                "LABELS",
                colours,
                vec2(58.0, H),
            )
            .on_hover_text("Viewport-edge A-M / 1-13 ticks (L)")
            .clicked()
            {
                self.settings.grid_labels = !self.settings.grid_labels;
            }
            if theme::toggle_tile(ui, self.settings.dod, "DOD", colours, vec2(44.0, H))
                .on_hover_text("Dome of Death restricted zones (D)")
                .clicked()
            {
                self.settings.dod = !self.settings.dod;
            }
            if theme::toggle_tile(
                ui,
                self.settings.emplacements,
                "STATIC",
                colours,
                vec2(56.0, H),
            )
            .on_hover_text("Map-spawned static emplacements (E)")
            .clicked()
            {
                self.settings.emplacements = !self.settings.emplacements;
            }
            if theme::toggle_tile(
                ui,
                self.settings.contours,
                "CONTOURS",
                colours,
                vec2(78.0, H),
            )
            .on_hover_text("Elevation contours (C)")
            .clicked()
            {
                self.settings.contours = !self.settings.contours;
            }
            let has_dsm = self.has_dsm();
            let bldg_tip = if has_dsm {
                "Building height overlay (B)"
            } else {
                "Building height overlay (B) — no .prdsm for this map"
            };
            ui.add_enabled_ui(has_dsm, |ui| {
                if theme::toggle_tile(
                    ui,
                    self.settings.buildings && has_dsm,
                    "BLDG",
                    colours,
                    vec2(50.0, H),
                )
                .on_hover_text(bldg_tip)
                .on_disabled_hover_text(bldg_tip)
                .clicked()
                {
                    self.settings.buildings = !self.settings.buildings;
                }
            });
            if theme::toggle_tile(
                ui,
                self.settings.park_ring,
                "FIRE FROM",
                colours,
                vec2(82.0, H),
            )
            .on_hover_text("Fire-From Ring: lock max elevation and drive to ring (P)")
            .clicked()
            {
                self.settings.park_ring = !self.settings.park_ring;
            }
        });
    }

    /// One-thumb mobile Tap Mode bar (`>= 44 pt` touch targets, BF5 white inversion).
    pub(crate) fn mobile_tap_bar(&mut self, ui: &mut Ui) {
        const H: f32 = 44.0;
        let colours = theme::palette(self.settings.dark);
        ui.horizontal_wrapped(|ui| {
            if self.canvas.crosshair {
                if ui
                    .add(theme::tile(true, "RETICLE", colours, vec2(70.0, H)))
                    .clicked()
                {
                    self.canvas.crosshair = false;
                }
                if ui.add(theme::action("DROP YOU", vec2(88.0, H))).clicked() {
                    self.drop_launcher_at_center();
                }
                let t_label = format!("DROP T{}", self.mission.active + 1);
                if ui.add(theme::action(&t_label, vec2(80.0, H))).clicked() {
                    self.drop_target_at_center();
                }
                if ui.add(theme::action("FIT", vec2(42.0, H))).clicked() {
                    if let Some(size) = self.map.as_ref().map(|m| m.info.size) {
                        let (now_s, anim_s) =
                            ui.ctx().input(|i| (i.time, ui.style().animation_time));
                        self.canvas.start_fit_anim(size, now_s, anim_s);
                    } else {
                        self.canvas.reset();
                    }
                }
                return;
            }
            let mode = &mut self.canvas.mode;
            if ui
                .add(theme::tile(*mode == ClickMode::Pan, "PAN", colours, vec2(46.0, H)))
                .clicked()
            {
                *mode = ClickMode::Pan;
            }
            if ui
                .add(theme::tile(
                    *mode == ClickMode::Shooter,
                    "SHOOTER",
                    colours,
                    vec2(76.0, H),
                ))
                .clicked()
            {
                *mode = ClickMode::Shooter;
            }
            let target_active = matches!(*mode, ClickMode::Target | ClickMode::AddTarget);
            if ui
                .add(theme::tile(target_active, "TARGET", colours, vec2(68.0, H)))
                .clicked()
            {
                *mode = ClickMode::Target;
            }
            if ui
                .add(theme::tile(false, "RETICLE", colours, vec2(70.0, H)))
                .clicked()
            {
                self.canvas.crosshair = true;
            }
            if ui.add(theme::action("FIT", vec2(42.0, H))).clicked() {
                if let Some(size) = self.map.as_ref().map(|m| m.info.size) {
                    let (now_s, anim_s) =
                        ui.ctx().input(|i| (i.time, ui.style().animation_time));
                    self.canvas.start_fit_anim(size, now_s, anim_s);
                } else {
                    self.canvas.reset();
                }
            }
        });
    }

    pub(crate) fn map_canvas(&mut self, ui: &mut Ui, shots: &[Shot], narrow: bool) {
        let (rect, response) =
            ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        self.canvas.rect = Some(rect);
        let Some(size) = self.map.as_ref().map(|m| m.info.size) else {
            self.empty_canvas(ui, rect);
            return;
        };
        let grab_radius = if narrow {
            GRAB_RADIUS_TOUCH
        } else {
            GRAB_RADIUS_DESKTOP
        };
        let mut view = self
            .canvas
            .view
            .unwrap_or_else(|| MapView::fit(size, rect));
        // Evaluate one-shot FIT button animation (cancels immediately on drag/zoom/pinch).
        if let Some(anim) = self.canvas.fit_anim {
            let now_s = ui.input(|i| i.time);
            let t = ((now_s - anim.start_s) / anim.duration_s).clamp(0.0, 1.0);
            if t >= 1.0 {
                view = anim.to;
                self.canvas.fit_anim = None;
            } else {
                let eased = 1.0 - (1.0 - t).powi(3);
                view = anim.from.lerp(anim.to, eased);
            }
        }
        // If a dropdown popup is open (or was just dismissed by this tap), consume
        // the pointer interaction without placing/dragging pins or panning underneath.
        let popup_active = self.popup_was_open || eframe::egui::Popup::is_any_open(ui.ctx());
        let multi_touch = ui.input(|i| i.multi_touch());
        let view = if popup_active {
            self.canvas.grab = None;
            view
        } else {
            let pre_zoom = view;
            let view = Self::zoom(ui, &response, rect, view, size);
            if view != pre_zoom {
                self.canvas.fit_anim = None;
            }
            if multi_touch.is_some() {
                self.canvas.grab = None;
                self.canvas.fit_anim = None;
                view
            } else {
                if response.drag_started_by(PointerButton::Primary) || response.dragged() {
                    self.canvas.fit_anim = None;
                }
                let view = self.drag(ui, &response, rect, view, size, grab_radius);
                self.clicks(ui, &response, rect, view, size, grab_radius);
                view
            }
        };
        self.canvas.view = Some(view);
        if self.canvas.fit_anim.is_some() {
            ui.ctx().request_repaint();
        }
        self.paint_map(
            ui,
            rect,
            view,
            shots,
            if popup_active {
                None
            } else {
                response.hover_pos()
            },
        );
    }

    fn empty_canvas(&mut self, ui: &mut Ui, rect: Rect) {
        let text = if self.loader.is_loading() {
            format!(
                "LOADING {}...",
                self.settings
                    .map
                    .as_deref()
                    .unwrap_or("MAP")
                    .to_ascii_uppercase()
            )
        } else {
            #[cfg(target_os = "android")]
            {
                let folder = self.provider.as_deref().map_or_else(
                    || "Android/data/com.projectreality.mortarcalculator/files/packed_maps".to_owned(),
                    pr_assets::MapProvider::describe,
                );
                format!(
                    "NO MAP PACKS FOUND\n\nCopy .prmap files into:\n{folder}\n\nThen tap RELOAD MAPS."
                )
            }
            #[cfg(all(not(target_arch = "wasm32"), not(target_os = "android")))]
            {
                let data_hint = crate::library::default_user_maps_dir()
                    .map(|dir| format!("\nor in {}", dir.display()))
                    .unwrap_or_default();
                format!(
                    "NO MAP PACKS FOUND\n\nPut .prmap files in \"packed_maps\" or \"maps\" next to the binary{data_hint},\n\
                     or start with --maps <folder>."
                )
            }
            #[cfg(target_arch = "wasm32")]
            {
                "NO MAP PACKS AVAILABLE\n\nServe packed_maps/manifest.json and *.prmap alongside index.html.".to_owned()
            }
        };
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            text,
            FontId::proportional(15.0),
            theme::palette(self.settings.dark).muted,
        );
        if !self.loader.is_loading() && self.provider.is_some() {
            let btn_rect =
                Rect::from_center_size(rect.center() + vec2(0.0, 92.0), vec2(148.0, 42.0));
            if ui
                .put(btn_rect, theme::action("RELOAD MAPS", vec2(148.0, 42.0)))
                .clicked()
            {
                let ctx = ui.ctx().clone();
                self.refresh_maps(&ctx);
            }
        }
    }

    fn zoom(ui: &Ui, response: &Response, rect: Rect, view: MapView, size: f64) -> MapView {
        let (scroll, pinch, multi, interact) = ui.input(|i| {
            (
                i.smooth_scroll_delta().y,
                i.zoom_delta(),
                i.multi_touch(),
                i.pointer.interact_pos(),
            )
        });
        let hover = response.hover_pos();
        // Mouse wheel only zooms while hovering the map; touch pinch only applies
        // when the gesture center lies inside the map rect.
        let wheel = if hover.is_some() { scroll } else { 0.0 };
        let pinch_center = multi
            .map(|m| m.center_pos)
            .filter(|pos| rect.contains(*pos));
        let eff_pinch = if multi.is_some() {
            if pinch_center.is_some() {
                pinch
            } else {
                1.0
            }
        } else if hover.is_some() {
            pinch
        } else {
            1.0
        };
        let factor = f64::from((wheel / 240.0).exp() * eff_pinch);
        if !factor.is_finite() || factor <= 0.0 || (factor - 1.0).abs() < 1e-6 {
            return view;
        }
        let anchor = pinch_center
            .or(hover)
            .or(interact)
            .unwrap_or_else(|| rect.center());
        view.zoomed(rect, anchor, factor, size)
    }

    /// The pin under `at`; the selected target wins where pins overlap.
    fn pin_at(&self, rect: Rect, view: MapView, at: Pos2, radius: f32) -> Option<Grab> {
        let near = |spot: Vec2| view.to_screen(rect, spot).distance(at) <= radius;
        let mission = &self.mission;
        if mission.active_target().is_some_and(|t| near(t.at)) {
            return Some(Grab::Target(mission.active));
        }
        if mission.launcher.is_some_and(near) {
            return Some(Grab::Shooter);
        }
        mission
            .targets
            .iter()
            .position(|t| near(t.at))
            .map(Grab::Target)
    }

    fn drag(
        &mut self,
        ui: &Ui,
        response: &Response,
        rect: Rect,
        view: MapView,
        size: f64,
        grab_radius: f32,
    ) -> MapView {
        if response.drag_started_by(PointerButton::Primary) {
            if self.canvas.crosshair || self.canvas.mode == ClickMode::Pan {
                // In Pan or Crosshair-Lock mode, dragging never accidentally moves a pin.
                self.canvas.grab = Some(Grab::Map);
            } else {
                let origin = ui
                    .input(|i| i.pointer.press_origin())
                    .or(response.interact_pointer_pos());
                self.canvas.grab =
                    origin.map(|at| self.pin_at(rect, view, at, grab_radius).unwrap_or(Grab::Map));
            }
        }
        let mut view = view;
        if response.dragged() {
            match (self.canvas.grab, response.interact_pointer_pos()) {
                (Some(Grab::Map) | None, _) => view = view.panned(response.drag_delta(), size),
                (Some(grab), Some(pointer)) => {
                    self.move_pin(grab, on_map(view.to_world(rect, pointer), size));
                }
                (Some(_), None) => {}
            }
        }
        if response.drag_stopped() {
            self.canvas.grab = None;
        }
        view
    }

    /// Closest visible static emplacement pin under `at`.
    pub(crate) fn emplacement_at(
        &self,
        rect: Rect,
        view: MapView,
        at: Pos2,
        radius: f32,
    ) -> Option<usize> {
        if !self.settings.emplacements {
            return None;
        }
        let map = self.map.as_ref()?;
        let layer = self.active_dod_layer()?;
        let size = map.info.size;
        layer
            .emplacements
            .iter()
            .enumerate()
            .filter_map(|(idx, emp)| {
                let d = view.to_screen(rect, emp.map_xy(size)).distance(at);
                (d <= radius).then_some((idx, d))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(idx, _)| idx)
    }

    pub(crate) fn hovered_emplacement_note(
        &self,
        rect: Rect,
        view: MapView,
        at: Pos2,
    ) -> Option<String> {
        let idx = self.emplacement_at(rect, view, at, GRAB_RADIUS_DESKTOP)?;
        let emp = self.active_dod_layer()?.emplacements.get(idx)?;
        let name = self
            .weapons
            .by_id(&emp.weapon_id)
            .map_or(emp.weapon_id.as_str(), |w| w.name.as_str());
        let cue = if self.mission.launcher.is_none()
            || matches!(self.canvas.mode, ClickMode::Shooter | ClickMode::Pan)
        {
            "CLICK TO SNAP"
        } else {
            "SHIFT+CLICK SNAP"
        };
        Some(format!(
            "{} ({:.0}°) · {cue}",
            name.to_ascii_uppercase(),
            emp.yaw_deg
        ))
    }

    fn move_pin(&mut self, grab: Grab, spot: Vec2) {
        match grab {
            Grab::Shooter => {
                self.mission.launcher = Some(spot);
                self.snapped = None;
            }
            Grab::Target(index) => {
                if let Some(target) = self.mission.targets.get_mut(index) {
                    target.at = spot;
                    self.mission.active = index;
                }
            }
            Grab::Map => {}
        }
    }

    fn clicks(
        &mut self,
        ui: &Ui,
        response: &Response,
        rect: Rect,
        view: MapView,
        size: f64,
        grab_radius: f32,
    ) {
        let Some(pointer) = response.interact_pointer_pos() else {
            return;
        };
        #[cfg(not(target_arch = "wasm32"))]
        if response.secondary_clicked() {
            if let Some(Grab::Target(index)) = self.pin_at(rect, view, pointer, grab_radius) {
                self.mission.remove(index);
            }
            return;
        }
        let spot = view.to_world(rect, pointer);
        let inside = (0.0..=size).contains(&spot.x) && (0.0..=size).contains(&spot.y);
        if !response.clicked() || !inside {
            return;
        }
        let modifiers = ui.input(|i| i.modifiers);
        if !self.canvas.crosshair && !modifiers.command {
            let can_snap = modifiers.shift
                || matches!(self.canvas.mode, ClickMode::Shooter | ClickMode::Pan)
                || self.mission.launcher.is_none();
            if can_snap {
                if let Some(emp_idx) = self.emplacement_at(rect, view, pointer, grab_radius) {
                    self.snap_to_emplacement(emp_idx);
                    return;
                }
            }
        }
        if (self.canvas.crosshair || self.canvas.mode == ClickMode::Pan)
            && !modifiers.shift
            && !modifiers.command
        {
            if let Some(Grab::Target(index)) = self.pin_at(rect, view, pointer, grab_radius) {
                self.mission.active = index;
            }
            return;
        }
        let shooter = modifiers.shift
            || (self.canvas.mode == ClickMode::Shooter && !modifiers.command);
        if shooter {
            self.mission.launcher = Some(spot);
            self.snapped = None;
        } else if modifiers.command || self.canvas.mode == ClickMode::AddTarget {
            if !self.mission.add_target(spot) {
                self.message = Some(format!("At most {MAX_TARGETS} targets."));
            }
        } else if let Some(Grab::Target(index)) = self.pin_at(rect, view, pointer, grab_radius) {
            self.mission.active = index;
        } else {
            self.mission.aim_at(spot);
        }
    }
}
