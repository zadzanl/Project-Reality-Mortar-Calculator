//! BF5 control column and mobile bottom-sheet controls.

use std::hash::Hash;

use eframe::egui::scroll_area::ScrollBarVisibility;
use eframe::egui::{
    pos2, vec2, Button, Color32, CornerRadius, DragValue, FontId, Frame, Margin,
    Popup, PopupCloseBehavior, Rect, RectAlign, Response, RichText, Role, ScrollArea, Sense,
    Shadow, Shape, Slider, Stroke, StrokeKind, TextEdit, Ui, WidgetInfo,
};
use pr_assets::pretty_map_name;
use pr_core::{
    grid_to_xy, parse_grid_ref, range_envelope, xy_to_grid, ArcMode, DodTeam, GridRef,
    MortarStatus, MoverDomain, MoverKind, Vec2, WeaponCategory, WeaponProfile, GRID_COLUMNS,
};

use crate::app::{CalcApp, SafeInsets, MOBILE_WIDTH};
use crate::arsenal::{offered_for_layer, CATEGORIES};
use crate::canvas::ClickMode;
use crate::fire::{elevation_text, MortarGravity, Shot};
use crate::keypad::PickerTarget;
use crate::mission::{TargetTag, MAX_TARGETS};
use crate::prspy::select_top_english_server;
use crate::settings::FlowTeams;
use crate::theme::{self, semibold_family, Palette};

/// One building floor (m).
const FLOOR_M: f64 = 2.5;

pub(crate) struct Inputs {
    pub map_filter: String,
    pub shooter_grid: String,
    pub target_grid: String,
    pub line_rounds: usize,
    pub pitch_offset_deg: f64,
    /// Optional manual discrete zeroing override (m) for the Sight Preview.
    pub manual_zero_m: Option<u32>,
    /// Optional manual building/wall/treeline in front of the shooter.
    pub obstacle_enabled: bool,
    pub obstacle_height_m: f64,
    pub obstacle_distance_m: f64,
    /// Desktop-only collapsible state for the MAP & WEAPON section.
    pub map_weapon_collapsed: bool,
}

impl Default for Inputs {
    fn default() -> Self {
        Self {
            map_filter: String::new(),
            shooter_grid: String::new(),
            target_grid: String::new(),
            line_rounds: 5,
            pitch_offset_deg: 0.0,
            manual_zero_m: None,
            obstacle_enabled: false,
            obstacle_height_m: 12.0,
            obstacle_distance_m: 20.0,
            map_weapon_collapsed: false,
        }
    }
}

/// `fallujah_west` as `Fallujah West`.
pub(crate) fn pretty_name(map: &str) -> String {
    pretty_map_name(map)
}

struct SafeCombo<'a> {
    selected_text: &'a str,
    button_width: f32,
    popup_width: f32,
    max_height: f32,
    close_behavior: PopupCloseBehavior,
    safe_insets: SafeInsets,
    colours: &'a Palette,
    narrow: bool,
}

/// Flat BF5 dropdown option row with comfortable mobile touch height and crisp
/// `#F5F7FA` / `#0A0D11` selected inversion (zero shadow/blur).
fn popup_option(ui: &mut Ui, selected: bool, label: impl Into<String>, narrow: bool) -> Response {
    let row_h = if narrow { 44.0 } else { 24.0 };
    ui.add(
        Button::selectable(selected, label.into())
            .min_size(vec2(0.0, row_h))
            .corner_radius(CornerRadius::ZERO)
            .truncate(),
    )
}

/// Safe-area-aware, 100% opaque BF5 dropdown menu.
///
/// Clamps popup height and width strictly inside the usable viewport above
/// Android/iOS `SafeInsets` (flipping upward cleanly when little room remains
/// below the button) so dropdown items never slide behind system navigation bars.
fn safe_combo(
    ui: &mut Ui,
    id_source: impl Hash + std::fmt::Debug,
    spec: SafeCombo<'_>,
    open_popup_rect: &mut Option<Rect>,
    menu_contents: impl FnOnce(&mut Ui),
) {
    let button_id = ui.make_persistent_id(id_source);
    let popup_id = button_id.with("popup");
    let is_open = Popup::is_id_open(ui.ctx(), popup_id);

    let button_w = spec.button_width.min(ui.available_width().max(32.0));
    let button_h = if spec.narrow { 44.0 } else { 24.0 };
    let (_auto_id, rect) = ui.allocate_space(vec2(button_w, button_h));
    let button_response = ui.interact(rect, button_id, Sense::click());
    button_response.widget_info(|| {
        let mut info = WidgetInfo::new(Role::ComboBox);
        info.enabled = ui.is_enabled();
        info.current_text_value = Some(spec.selected_text.to_owned());
        info
    });

    // Compute real usable viewport bounds excluding display cutouts and Android/iOS nav bars.
    let screen = ui.ctx().content_rect();
    let safe_top = screen.top() + spec.safe_insets.top + 8.0;
    let safe_bottom = screen.bottom() - spec.safe_insets.bottom - 8.0;
    let safe_left = screen.left() + spec.safe_insets.left + 8.0;
    let safe_right = screen.right() - spec.safe_insets.right - 8.0;
    let safe_max_w = (safe_right - safe_left).max(120.0);

    // Reserve exact popup vertical chrome: 6+6 inner margin + 2px stroke + 2px gap + 4px buffer.
    const POPUP_CHROME_V: f32 = 20.0;
    const MIN_DOWN_SPACE: f32 = 130.0;

    let avail_below = (safe_bottom - rect.bottom() - POPUP_CHROME_V).max(0.0);
    let avail_above = (rect.top() - safe_top - POPUP_CHROME_V).max(0.0);
    let open_upward = avail_below < MIN_DOWN_SPACE && avail_above > avail_below;
    let avail_v = if open_upward { avail_above } else { avail_below };
    let scroll_max_h = avail_v.min(spec.max_height).max(40.0);

    let avail_right = (safe_right - rect.left()).max(0.0);
    let avail_left = (rect.right() - safe_left).max(0.0);
    let align_end = avail_right < spec.popup_width.min(safe_max_w) && avail_left > avail_right;
    let avail_h = if align_end { avail_left } else { avail_right };
    let popup_w = spec
        .popup_width
        .max(button_w)
        .min(avail_h.min(safe_max_w).max(button_w.min(safe_max_w)));

    let align = match (open_upward, align_end) {
        (false, false) => RectAlign::BOTTOM_START,
        (false, true) => RectAlign::BOTTOM_END,
        (true, false) => RectAlign::TOP_START,
        (true, true) => RectAlign::TOP_END,
    };

    // Paint razor-sharp 0px BF5 combo button (white-inverted when open/hovered/pressed).
    if ui.is_rect_visible(rect) {
        let highlighted = is_open || button_response.hovered() || button_response.is_pointer_button_down_on();
        let (fill, stroke, fg) = if highlighted {
            (
                spec.colours.inverted_bg,
                Stroke::new(1.0, spec.colours.inverted_bg),
                spec.colours.inverted_fg,
            )
        } else {
            (
                spec.colours.idle_fill,
                Stroke::new(1.0, spec.colours.border),
                spec.colours.text,
            )
        };
        let painter = ui.painter();
        painter.rect(rect, CornerRadius::ZERO, fill, stroke, StrokeKind::Inside);

        let text_max_w = (rect.width() - 26.0).max(8.0);
        let font = FontId::proportional(13.5);
        let galley = painter.layout_no_wrap(spec.selected_text.to_owned(), font, fg);
        let text_clip = Rect::from_min_max(
            pos2(rect.left() + 8.0, rect.top()),
            pos2(rect.left() + 8.0 + text_max_w, rect.bottom()),
        );
        let text_pos = pos2(
            rect.left() + 8.0,
            rect.center().y - galley.size().y * 0.5,
        );
        painter.with_clip_rect(text_clip).galley(text_pos, galley, fg);

        let cx = rect.right() - 11.0;
        let cy = rect.center().y;
        let tri = if is_open && open_upward {
            vec![
                pos2(cx - 3.5, cy + 2.0),
                pos2(cx + 3.5, cy + 2.0),
                pos2(cx, cy - 2.5),
            ]
        } else {
            vec![
                pos2(cx - 3.5, cy - 2.0),
                pos2(cx + 3.5, cy - 2.0),
                pos2(cx, cy + 2.5),
            ]
        };
        painter.add(Shape::convex_polygon(tri, fg, Stroke::NONE));
    }

    let popup_frame = Frame::NONE
        .fill(spec.colours.popup_bg)
        .stroke(Stroke::new(1.0, spec.colours.popup_border))
        .inner_margin(Margin::same(6))
        .corner_radius(CornerRadius::ZERO)
        .shadow(Shadow::NONE);
    let inner_w = (popup_w - 14.0).max(60.0);

    let shown = Popup::menu(&button_response)
        .id(popup_id)
        .align(align)
        .align_alternatives(&[])
        .gap(2.0)
        .width(popup_w)
        .close_behavior(spec.close_behavior)
        .frame(popup_frame)
        .show(|ui| {
            let style = ui.style_mut();
            style.spacing.button_padding = vec2(8.0, 4.0);
            style.spacing.item_spacing = vec2(4.0, 2.0);
            style.spacing.scroll.fade.strength = 0.0;
            style.spacing.scroll.floating = false;
            style.spacing.scroll.bar_width = 5.0;
            style.spacing.scroll.bar_inner_margin = 4.0;
            style.visuals.selection.bg_fill = spec.colours.inverted_bg;
            style.visuals.selection.stroke = Stroke::new(1.0, spec.colours.inverted_fg);
            // `bg_fill` paints the scrollbar thumb; `weak_bg_fill` paints inactive menu rows.
            style.visuals.widgets.inactive.bg_fill = spec.colours.popup_border;
            style.visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
            style.visuals.widgets.inactive.bg_stroke = Stroke::NONE;
            style.visuals.widgets.hovered.bg_fill = spec.colours.inverted_bg;
            style.visuals.widgets.hovered.weak_bg_fill = spec.colours.inverted_bg;
            style.visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, spec.colours.inverted_fg);
            style.visuals.widgets.hovered.bg_stroke = Stroke::NONE;
            style.visuals.widgets.active.bg_fill = spec.colours.inverted_bg;
            style.visuals.widgets.active.weak_bg_fill = spec.colours.inverted_bg;
            style.visuals.widgets.active.fg_stroke = Stroke::new(1.0, spec.colours.inverted_fg);
            style.visuals.widgets.active.bg_stroke = Stroke::NONE;

            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);

            ScrollArea::vertical()
                .id_salt((popup_id, "scroll"))
                .max_height(scroll_max_h)
                .scroll_bar_visibility(ScrollBarVisibility::VisibleWhenNeeded)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    menu_contents(ui);
                });
        });

    if let Some(inner) = shown {
        *open_popup_rect = Some(inner.response.rect);
        ui.ctx().accesskit_node_builder(popup_id, |node| {
            node.set_role(Role::ListBox);
        });
    }
}

struct PopupEnv<'a> {
    safe_insets: SafeInsets,
    colours: &'a Palette,
    open_rect: &'a mut Option<Rect>,
}

/// Column, row and keypad lists. Sets `picked` when one is chosen.
fn grid_lists(ui: &mut Ui, id_prefix: &str, picked: &mut Option<GridRef>, env: &mut PopupEnv<'_>) {
    let base = picked.unwrap_or(GridRef {
        column: 'A',
        row: 1,
        keypad: 5,
        sub: None,
    });
    let (mut column, mut row, mut keypad) = (base.column, base.row, base.keypad);
    let mut touched = false;
    let set = picked.is_some();
    let shown = |value: String| if set { value } else { "-".to_owned() };
    let col_label = shown(column.to_string());
    safe_combo(
        ui,
        (id_prefix, "column"),
        SafeCombo {
            selected_text: &col_label,
            button_width: 42.0,
            popup_width: 64.0,
            max_height: 320.0,
            close_behavior: PopupCloseBehavior::CloseOnClick,
            safe_insets: env.safe_insets,
            colours: env.colours,
            narrow: false,
        },
        env.open_rect,
        |ui| {
            for letter in GRID_COLUMNS {
                if popup_option(ui, column == letter, letter.to_string(), false).clicked() {
                    (column, touched) = (letter, true);
                }
            }
        },
    );
    let row_label = shown(row.to_string());
    safe_combo(
        ui,
        (id_prefix, "row"),
        SafeCombo {
            selected_text: &row_label,
            button_width: 42.0,
            popup_width: 64.0,
            max_height: 320.0,
            close_behavior: PopupCloseBehavior::CloseOnClick,
            safe_insets: env.safe_insets,
            colours: env.colours,
            narrow: false,
        },
        env.open_rect,
        |ui| {
            for number in 1..=13 {
                if popup_option(ui, row == number, number.to_string(), false).clicked() {
                    (row, touched) = (number, true);
                }
            }
        },
    );
    let kp_label = shown(format!("KP {keypad}"));
    safe_combo(
        ui,
        (id_prefix, "keypad"),
        SafeCombo {
            selected_text: &kp_label,
            button_width: 56.0,
            popup_width: 72.0,
            max_height: 260.0,
            close_behavior: PopupCloseBehavior::CloseOnClick,
            safe_insets: env.safe_insets,
            colours: env.colours,
            narrow: false,
        },
        env.open_rect,
        |ui| {
            for number in [7, 8, 9, 4, 5, 6, 1, 2, 3] {
                if popup_option(ui, keypad == number, number.to_string(), false).clicked() {
                    (keypad, touched) = (number, true);
                }
            }
        },
    );
    if touched {
        *picked = GridRef::new(column, row, keypad).ok();
    }
}

/// Grid text and lists. Returns a new position when the user names another
/// square, or why the typed one is not a square.
fn position_row(
    ui: &mut Ui,
    id_prefix: &str,
    size: f64,
    text: &mut String,
    current: Option<Vec2>,
    env: &mut PopupEnv<'_>,
) -> Option<Result<Vec2, String>> {
    let grid = current.and_then(|p| xy_to_grid(p.x, p.y, size).ok());
    let mut picked = grid;
    let mut error = None;
    ui.horizontal(|ui| {
        let id = ui.make_persistent_id((id_prefix, "text"));
        if !ui.memory(|memory| memory.has_focus(id)) {
            *text = grid.map(|g| g.to_string()).unwrap_or_default();
        }
        let field = ui.add(
            TextEdit::singleline(text)
                .id(id)
                .hint_text("D6-7")
                .desired_width(64.0),
        );
        if field.lost_focus() && !text.trim().is_empty() {
            match parse_grid_ref(text) {
                Ok(typed) => picked = Some(typed),
                Err(reason) => error = Some(reason.to_string()),
            }
        }
        grid_lists(ui, id_prefix, &mut picked, env);
    });
    if let Some(error) = error {
        return Some(Err(error));
    }
    let moved = picked.filter(|&p| Some(p) != grid)?;
    Some(grid_to_xy(moved, size).map_err(|e| e.to_string()))
}

fn height_row(
    ui: &mut Ui,
    ground_m: f64,
    offset_m: &mut f64,
    roof_agl: Option<f64>,
    muted: eframe::egui::Color32,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("GND {ground_m:.1} M  +"))
                .monospace()
                .size(12.0)
                .color(muted),
        );
        ui.add(
            DragValue::new(offset_m)
                .range(-30.0..=150.0)
                .speed(0.5)
                .suffix(" m"),
        );
        if ui.add(theme::action("+FLOOR", vec2(52.0, 22.0))).clicked() {
            *offset_m = (*offset_m + FLOOR_M).clamp(-30.0, 150.0);
        }
        if ui.add(theme::action("-FLOOR", vec2(52.0, 22.0))).clicked() {
            *offset_m = (*offset_m - FLOOR_M).clamp(-30.0, 150.0);
        }
    });
    if let Some(roof) = roof_agl {
        ui.horizontal_wrapped(|ui| {
            let label = format!("SET ROOF (+{roof:.1} M)");
            if ui.add(theme::action(&label, vec2(128.0, 20.0))).clicked() {
                *offset_m = roof.clamp(-30.0, 150.0);
            }
        });
    }
}

/// Painter-aligned 4-stop `FIRE MISSION` row (`code | grid | az | elev`) so
/// proportional glyphs never jitter horizontally across targets.
struct MissionRow<'a> {
    active: bool,
    code: &'a str,
    grid: &'a str,
    az: String,
    elev: String,
    alert: bool,
}

fn fire_mission_row(
    ui: &mut Ui,
    row: MissionRow<'_>,
    colours: &Palette,
    min_size: eframe::egui::Vec2,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(min_size, Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(
            Role::Button,
            ui.is_enabled(),
            row.active,
            format!("{} {} {} {}", row.code, row.grid, row.az, row.elev),
        )
    });
    if ui.is_rect_visible(rect) {
        let inverted = row.active || response.hovered() || response.is_pointer_button_down_on();
        let (fill, stroke, fg) = if inverted {
            (
                colours.inverted_bg,
                Stroke::new(1.0, colours.inverted_bg),
                colours.inverted_fg,
            )
        } else {
            (
                colours.idle_fill,
                Stroke::new(1.0, colours.border),
                colours.text,
            )
        };
        let painter = ui.painter();
        painter.rect(rect, CornerRadius::ZERO, fill, stroke, StrokeKind::Inside);
        let y = rect.center().y;
        let font = FontId::monospace(12.0);
        let elev_fg = if row.alert && !inverted {
            colours.danger
        } else {
            fg
        };
        // Paint `elev` first so left columns clip cleanly before it at narrow panel widths.
        let elev_galley = painter.layout_no_wrap(row.elev, font.clone(), elev_fg);
        let elev_right = rect.right() - 6.0;
        let elev_left = (elev_right - elev_galley.size().x).max(rect.left() + 6.0);
        let elev_pos = eframe::egui::Align2::RIGHT_CENTER
            .anchor_size(pos2(elev_right, y), elev_galley.size())
            .min;
        painter
            .with_clip_rect(rect.shrink2(vec2(4.0, 0.0)))
            .galley(elev_pos, elev_galley, elev_fg);

        let left_max = (elev_left - 6.0).max(rect.left() + 6.0);
        let left_clip = painter.with_clip_rect(Rect::from_min_max(
            pos2(rect.left() + 4.0, rect.top()),
            pos2(left_max, rect.bottom()),
        ));
        let paint_left = |x: f32, text: &str| {
            let galley = left_clip.layout_no_wrap(text.to_owned(), font.clone(), fg);
            let pos = eframe::egui::Align2::LEFT_CENTER
                .anchor_size(pos2(x, y), galley.size())
                .min;
            left_clip.galley(pos, galley, fg);
        };
        paint_left(rect.left() + 6.0, row.code);
        paint_left(rect.left() + 62.0, row.grid);
        paint_left(rect.left() + 114.0, &row.az);
    }
    response
}

/// Extract 4-column display parts for a target row.
fn mission_row_cells(weapon: &WeaponProfile, shot: Option<&Shot>) -> (String, String, bool) {
    match shot.map(|s| &s.solution) {
        None => (String::new(), String::new(), false),
        Some(Err(_)) => (String::new(), "NO SHOT".to_owned(), true),
        Some(Ok(solution)) => {
            let blocked = solution.collision.is_some()
                || shot.and_then(|s| s.obstacle).is_some_and(|o| !o.clears);
            let elev = elevation_text(weapon, solution).0.to_ascii_uppercase();
            let elev_text = if blocked { format!("{elev} BLK") } else { elev };
            (format!("{:.0}°", solution.azimuth_deg), elev_text, blocked)
        }
    }
}

impl CalcApp {
    pub(crate) fn side_panel(&mut self, ui: &mut Ui, shots: &[Shot]) {
        if let Some(shot) = shots.get(self.mission.active) {
            self.desktop_pinned_readout(ui, shot, shots);
            ui.separator();
        }
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(4.0);
                self.notice(ui);
                if self.inputs.map_weapon_collapsed {
                    let colours = theme::palette(self.settings.dark);
                    let map_label = self
                        .settings
                        .map
                        .as_deref()
                        .map_or_else(|| "NO MAP".to_owned(), pretty_name);
                    let layer_label = self
                        .active_dod_layer()
                        .map_or_else(String::new, |l| format!(" · {}", l.label));
                    let weapon_label = self.weapon().name.clone();
                    let summary = format!("{map_label}{layer_label} · {weapon_label}");
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), 24.0),
                        eframe::egui::Layout::right_to_left(eframe::egui::Align::Center),
                        |ui| {
                            if ui.add(theme::action("EDIT", vec2(44.0, 22.0))).clicked() {
                                self.inputs.map_weapon_collapsed = false;
                            }
                            ui.with_layout(
                                eframe::egui::Layout::left_to_right(eframe::egui::Align::Center),
                                |ui| {
                                    ui.add(
                                        eframe::egui::Label::new(
                                            RichText::new(summary)
                                                .family(semibold_family())
                                                .size(11.0)
                                                .color(colours.text),
                                        )
                                        .truncate(),
                                    );
                                },
                            );
                        },
                    );
                } else {
                    self.map_picker(ui);
                    ui.add_space(4.0);
                    self.weapon_picker(ui);
                }
                ui.add_space(4.0);
                self.readout(ui, shots);
                ui.add_space(4.0);
                self.positions(ui);
                ui.add_space(4.0);
                self.target_list(ui, shots);
                ui.add_space(4.0);
                self.options(ui);
                ui.add_space(4.0);
                self.opening_flow_section(ui);
                self.sidebar_footer(ui);
            });
    }

    /// Scrollable body of the mobile (`< 720 pt`) `CONTROLS` tab.
    pub(crate) fn mobile_sheet_body(&mut self, ui: &mut Ui, shots: &[Shot], max_height: f32) {
        ScrollArea::vertical()
            .id_salt("mobile-controls-scroll")
            .min_scrolled_height(max_height)
            .max_height(max_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(4.0);
                self.notice(ui);
                self.map_picker(ui);
                ui.add_space(4.0);
                self.weapon_picker(ui);
                ui.add_space(4.0);
                self.readout(ui, shots);
                if self.settings.profile && shots.get(self.mission.active).is_some() {
                    ui.add_space(4.0);
                    ui.allocate_ui(vec2(ui.available_width(), 110.0), |ui| {
                        self.side_view(ui, shots);
                    });
                }
                ui.add_space(4.0);
                self.mobile_positions(ui);
                self.target_tags(ui, true);
                self.obstacle_controls(ui);
                ui.add_space(4.0);
                self.mobile_targets(ui, shots);
                ui.add_space(12.0);
            });
    }

    /// Scrollable body of the mobile (`< 720 pt`) `OFFSET` tab.
    pub(crate) fn mobile_offset_tab(&mut self, ui: &mut Ui, max_height: f32) {
        let colours = theme::palette(self.settings.dark);
        ScrollArea::vertical()
            .id_salt("mobile-offset-scroll")
            .min_scrolled_height(max_height)
            .max_height(max_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(4.0);
                let has_launcher = self.mission.launcher.is_some();
                let has_target = self.mission.active_target().is_some();
                if self.map.is_none() || (!has_launcher && !has_target) {
                    ui.label(
                        RichText::new(
                            "Place shooter or target to adjust height offsets and spotter corrections",
                        )
                        .size(12.5)
                        .color(colours.muted),
                    );
                    return;
                }
                if let (Some(spot), Some(map)) = (self.mission.launcher, &self.map) {
                    theme::section_header(ui, "YOU HEIGHT", colours);
                    let ground = map.ground.elevation_at(spot.x, spot.y);
                    let roof = crate::buildings::roof_hint_at(map.dsm.as_ref(), spot);
                    ui.push_id("mobile-shooter-height", |ui| {
                        mobile_height_row(
                            ui,
                            ground,
                            &mut self.mission.launcher_offset_m,
                            roof,
                            colours.muted,
                        );
                    });
                    ui.add_space(6.0);
                }
                if let (Some(target), Some(map)) =
                    (self.mission.targets.get_mut(self.mission.active), &self.map)
                {
                    let number = self.mission.active + 1;
                    theme::section_header(ui, &format!("T{number} HEIGHT"), colours);
                    let ground = map.ground.elevation_at(target.at.x, target.at.y);
                    let roof = crate::buildings::roof_hint_at(map.dsm.as_ref(), target.at);
                    ui.push_id("mobile-target-height", |ui| {
                        mobile_height_row(ui, ground, &mut target.offset_m, roof, colours.muted);
                    });
                    ui.add_space(6.0);
                }
                if has_target {
                    self.spotter_pad(ui, true);
                } else {
                    ui.label(
                        RichText::new("Place a target to use spotter corrections")
                            .size(12.0)
                            .color(colours.muted),
                    );
                }
                ui.add_space(12.0);
            });
    }

    /// Scrollable body of the mobile (`< 720 pt`) `DISPLAY` tab.
    pub(crate) fn mobile_display_tab(&mut self, ui: &mut Ui, max_height: f32) {
        ScrollArea::vertical()
            .id_salt("mobile-display-scroll")
            .min_scrolled_height(max_height)
            .max_height(max_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(4.0);
                self.mobile_display_options(ui);
                ui.add_space(6.0);
                self.opening_flow_section(ui);
                ui.add_space(12.0);
            });
    }

    fn mobile_positions(&mut self, ui: &mut Ui) {
        const H: f32 = 44.0;
        if self.map.is_none() {
            return;
        }
        let colours = theme::palette(self.settings.dark);
        theme::section_header(ui, "COORDINATES", colours);
        let launcher_label = self
            .mission
            .launcher
            .map_or_else(|| "PICK GRID".to_owned(), |p| self.grid_label(p));
        let number = self.mission.active + 1;
        let target_label = self
            .mission
            .active_target()
            .map_or_else(|| "PICK GRID".to_owned(), |t| self.grid_label(t.at));
        let gap = ui.spacing().item_spacing.x;
        let btn_w = ((ui.available_width() - gap * 3.0 - 54.0) * 0.5).max(96.0);
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), H),
            eframe::egui::Layout::left_to_right(eframe::egui::Align::Center),
            |ui| {
                ui.label(
                    RichText::new("YOU")
                        .family(semibold_family())
                        .size(12.0)
                        .color(colours.friendly),
                );
                if ui.add(theme::action(&launcher_label, vec2(btn_w, H))).clicked() {
                    self.open_grid_picker(PickerTarget::Launcher);
                }
                ui.label(
                    RichText::new(format!("T{number}"))
                        .family(semibold_family())
                        .size(12.0)
                        .color(colours.danger),
                );
                if ui.add(theme::action(&target_label, vec2(btn_w, H))).clicked() {
                    self.open_grid_picker(PickerTarget::Target);
                }
            },
        );
    }

    fn mobile_targets(&mut self, ui: &mut Ui, shots: &[Shot]) {
        const H: f32 = 44.0;
        let colours = theme::palette(self.settings.dark);
        theme::section_header(ui, "FIRE MISSION", colours);
        ui.horizontal(|ui| {
            let adding = self.canvas.mode == ClickMode::AddTarget;
            if ui
                .add(theme::tile(adding, "+ ADD ON MAP", colours, vec2(110.0, H)))
                .clicked()
            {
                self.canvas.mode = if adding {
                    ClickMode::Target
                } else {
                    ClickMode::AddTarget
                };
                if !adding {
                    self.set_sheet_open(false);
                }
            }
            if !self.mission.targets.is_empty()
                && ui.add(theme::action("CLEAR", vec2(66.0, H))).clicked()
            {
                self.mission.clear_targets();
            }
        });
        if self.mission.targets.is_empty() {
            ui.weak("Use TARGET or KEYPAD to designate a target");
            return;
        }
        let weapon = self.weapon().clone();
        let (mut select, mut remove) = (None, None);
        for (index, target) in self.mission.targets.iter().enumerate() {
            let code = target.code(index + 1);
            let grid = self.grid_label(target.at);
            let (az, elev, alert) = mission_row_cells(&weapon, shots.get(index));
            // Place `×` first in right_to_left so the row takes strictly remaining width
            // and never widens the parent panel/scroll area.
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), H),
                eframe::egui::Layout::right_to_left(eframe::egui::Align::Center),
                |ui| {
                    if ui.add(theme::action("×", vec2(44.0, H))).clicked() {
                        remove = Some(index);
                    }
                    let active = index == self.mission.active;
                    let row_w = ui.available_width().max(120.0);
                    if fire_mission_row(
                        ui,
                        MissionRow {
                            active,
                            code: &code,
                            grid: &grid,
                            az,
                            elev,
                            alert,
                        },
                        colours,
                        vec2(row_w, H),
                    )
                    .clicked()
                    {
                        select = Some(index);
                    }
                },
            );
        }
        if let Some(index) = select {
            self.mission.active = index;
        }
        if let Some(index) = remove {
            self.mission.remove(index);
        }
        self.line_builder(ui);
    }

    fn mobile_display_options(&mut self, ui: &mut Ui) {
        const H: f32 = 44.0;
        let colours = theme::palette(self.settings.dark);
        theme::section_header(ui, "DISPLAY", colours);
        let col_w = ((ui.available_width() - ui.spacing().item_spacing.x * 2.0) / 3.0).max(88.0);
        let s = &mut self.settings;
        let rows: [[(&str, &mut bool); 3]; 3] = [
            [
                ("GRID", &mut s.grid),
                ("LABELS", &mut s.grid_labels),
                ("DOD", &mut s.dod),
            ],
            [
                ("STATIC", &mut s.emplacements),
                ("FIRE FROM", &mut s.park_ring),
                ("CONTOURS", &mut s.contours),
            ],
            [
                ("BLDG", &mut s.buildings),
                ("BLDG OCCL", &mut s.building_occlusion),
                ("RINGS", &mut s.rings),
            ],
        ];
        for row in rows {
            ui.horizontal(|ui| {
                for (label, value) in row {
                    if theme::toggle_tile(ui, *value, label, colours, vec2(col_w, H)).clicked() {
                        *value = !*value;
                    }
                }
            });
        }
        let half_row_w = ((ui.available_width() - ui.spacing().item_spacing.x) * 0.5).max(88.0);
        ui.horizontal(|ui| {
            for (label, value) in [
                ("SPREAD", &mut self.settings.dispersion),
                ("DARK", &mut self.settings.dark),
            ] {
                if theme::toggle_tile(ui, *value, label, colours, vec2(half_row_w, H)).clicked() {
                    *value = !*value;
                }
            }
        });
        if self.settings.contours {
            ui.add(
                Slider::new(&mut self.settings.contour_opacity, 0.15..=1.0)
                    .text("contour strength"),
            );
        }
        ui.add_space(6.0);
        theme::section_header(ui, "MORTAR GRAVITY", colours);
        let half_w = ((ui.available_width() - ui.spacing().item_spacing.x) * 0.5).max(88.0);
        let g = &mut self.settings.mortar_gravity;
        ui.horizontal(|ui| {
            if ui
                .add(theme::tile(
                    *g == MortarGravity::Project,
                    "14.86",
                    colours,
                    vec2(half_w, H),
                ))
                .on_hover_text("As the original web calculator")
                .clicked()
            {
                *g = MortarGravity::Project;
            }
            if ui
                .add(theme::tile(
                    *g == MortarGravity::Game,
                    "14.73 TABLE",
                    colours,
                    vec2(half_w, H),
                ))
                .on_hover_text("Reproduces the game's own M252 range table")
                .clicked()
            {
                *g = MortarGravity::Game;
            }
        });
    }

    fn notice(&mut self, ui: &mut Ui) {
        let Some(message) = self.message.clone() else {
            return;
        };
        let colour = theme::palette(self.settings.dark).text;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(message).size(12.5).color(colour));
            if ui.add(theme::action("OK", vec2(34.0, 22.0))).clicked() {
                self.message = None;
            }
        });
        ui.separator();
    }

    fn map_picker(&mut self, ui: &mut Ui) {
        let colours = theme::palette(self.settings.dark);
        let narrow = ui.ctx().content_rect().width() < MOBILE_WIDTH;
        let now_s = ui.input(|i| i.time);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(if narrow { "MAP / LAYER" } else { "MAP" })
                    .family(semibold_family())
                    .size(11.0)
                    .color(colours.muted),
            );
            if narrow {
                if self.loader.is_loading() {
                    ui.spinner();
                } else if let Some(map) = &self.map {
                    ui.label(
                        RichText::new(format!("{:.0} M", map.info.size))
                            .monospace()
                            .size(11.5)
                            .color(colours.muted),
                    );
                }
            }
            ui.with_layout(eframe::egui::Layout::right_to_left(eframe::egui::Align::Center), |ui| {
                if !narrow
                    && ui
                        .add(theme::action("HIDE", vec2(44.0, 20.0)))
                        .on_hover_text("Collapse map and weapon controls to one line")
                        .clicked()
                {
                    self.inputs.map_weapon_collapsed = true;
                }
                let label = if self.prspy.in_flight { "SYNC..." } else { "LIVE" };
                let live_h = if narrow { 32.0 } else { 20.0 };
                if ui
                    .add(theme::tile(self.prspy.open, label, colours, vec2(52.0, live_h)))
                    .on_hover_text("Fetch active PR:BF2 servers from PRSPY and sync map + layer")
                    .clicked()
                {
                    self.prspy.open = !self.prspy.open;
                    if self.prspy.open && self.prspy.servers.is_empty() {
                        self.prspy.fetch(ui.ctx(), now_s, false);
                    }
                }
            });
        });
        if self.prspy.open {
            self.prspy_drawer(ui, now_s);
        }
        let current = self.settings.map.clone().unwrap_or_default();
        let safe_insets = self.safe_insets();
        let mut chosen = None;
        let title = if current.is_empty() {
            "NONE".to_owned()
        } else {
            pretty_name(&current)
        };
        if narrow {
            let map_has_layers = self
                .map
                .as_ref()
                .is_some_and(|m| !self.dod.layers_for(&m.name).is_empty());
            let gap = ui.spacing().item_spacing.x;
            let avail_w = ui.available_width();
            let map_w = if map_has_layers {
                ((avail_w - gap) * 0.5).max(80.0)
            } else {
                avail_w.max(80.0)
            };
            let mut picked_layer = None;
            ui.horizontal(|ui| {
                let filter_text = &mut self.inputs.map_filter;
                let maps = &self.maps;
                safe_combo(
                    ui,
                    "map",
                    SafeCombo {
                        selected_text: &title,
                        button_width: map_w,
                        popup_width: 280.0,
                        max_height: 420.0,
                        close_behavior: PopupCloseBehavior::CloseOnClickOutside,
                        safe_insets,
                        colours,
                        narrow,
                    },
                    &mut self.open_popup_rect,
                    |ui| {
                        let filter = TextEdit::singleline(filter_text)
                            .hint_text("Filter maps...")
                            .desired_width(f32::INFINITY);
                        ui.add(filter);
                        ui.add_space(2.0);
                        let wanted = filter_text.trim().to_lowercase();
                        for name in maps {
                            let title = pretty_name(name);
                            if title.to_lowercase().contains(&wanted)
                                && popup_option(ui, *name == current, title, narrow).clicked()
                            {
                                chosen = Some(name.clone());
                                ui.close();
                            }
                        }
                    },
                );
                if map_has_layers {
                    if let Some(map_name) = self.map.as_ref().map(|m| m.name.clone()) {
                        let layers = self.dod.layers_for(&map_name);
                        let active = self.dod.layer(&map_name, self.settings.layer.as_deref());
                        let active_id = active.map(|l| l.id.clone()).unwrap_or_default();
                        let active_label =
                            active.map_or_else(|| "NONE".to_owned(), |l| l.label.clone());
                        let layer_entries: Vec<(String, String)> = layers
                            .iter()
                            .map(|layer| {
                                let text = match (&layer.team1, &layer.team2) {
                                    (Some(t1), Some(t2)) => format!(
                                        "{}  ({} vs {})",
                                        layer.label,
                                        t1.to_ascii_uppercase(),
                                        t2.to_ascii_uppercase()
                                    ),
                                    _ => layer.label.clone(),
                                };
                                (layer.id.clone(), text)
                            })
                            .collect();
                        let layer_w = ((avail_w - gap) * 0.5).max(80.0);
                        safe_combo(
                            ui,
                            "dod-layer",
                            SafeCombo {
                                selected_text: &active_label,
                                button_width: layer_w,
                                popup_width: 280.0,
                                max_height: 320.0,
                                close_behavior: PopupCloseBehavior::CloseOnClick,
                                safe_insets,
                                colours,
                                narrow,
                            },
                            &mut self.open_popup_rect,
                            |ui| {
                                for (id, text) in &layer_entries {
                                    if popup_option(ui, *id == active_id, text.as_str(), narrow)
                                        .clicked()
                                    {
                                        picked_layer = Some(id.clone());
                                    }
                                }
                            },
                        );
                    }
                }
            });
            if let Some(name) = chosen {
                self.prspy.synced_label = None;
                self.pick_map(ui.ctx(), &name);
            } else if let Some(id) = picked_layer {
                self.select_layer(&id);
            }
            return;
        }
        ui.horizontal(|ui| {
            let filter_text = &mut self.inputs.map_filter;
            let maps = &self.maps;
            safe_combo(
                ui,
                "map",
                SafeCombo {
                    selected_text: &title,
                    button_width: 210.0,
                    popup_width: 280.0,
                    max_height: 420.0,
                    close_behavior: PopupCloseBehavior::CloseOnClickOutside,
                    safe_insets,
                    colours,
                    narrow,
                },
                &mut self.open_popup_rect,
                |ui| {
                    let filter = TextEdit::singleline(filter_text)
                        .hint_text("Filter maps...")
                        .desired_width(f32::INFINITY);
                    ui.add(filter);
                    ui.add_space(2.0);
                    let wanted = filter_text.trim().to_lowercase();
                    for name in maps {
                        let title = pretty_name(name);
                        if title.to_lowercase().contains(&wanted)
                            && popup_option(ui, *name == current, title, narrow).clicked()
                        {
                            chosen = Some(name.clone());
                            ui.close();
                        }
                    }
                },
            );
            if self.loader.is_loading() {
                ui.spinner();
            } else if let Some(map) = &self.map {
                ui.label(
                    RichText::new(format!("{:.0} M", map.info.size))
                        .monospace()
                        .size(12.0)
                        .color(colours.muted),
                );
            }
        });
        if let Some(name) = chosen {
            self.prspy.synced_label = None;
            self.pick_map(ui.ctx(), &name);
        }
        self.layer_picker(ui);
    }

    fn prspy_drawer(&mut self, ui: &mut Ui, now_s: f64) {
        let colours = theme::palette(self.settings.dark);
        let narrow = ui.ctx().content_rect().width() < MOBILE_WIDTH;
        let btn_h = if narrow { 44.0 } else { 22.0 };
        let cooldown = self.prspy.cooldown_remaining_s(now_s);
        let mut chosen_server = None;
        let mut sync_top_clicked = false;
        let mut refresh_clicked = false;

        eframe::egui::Frame::NONE
            .fill(colours.inset)
            .stroke(eframe::egui::Stroke::new(1.0, colours.hairline))
            .inner_margin(eframe::egui::Margin::same(6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .add(theme::action("TOP [ENG]", vec2(74.0, btn_h)))
                        .on_hover_text("Load the most populated English PvP server")
                        .clicked()
                    {
                        sync_top_clicked = true;
                    }
                    let refresh_label = if self.prspy.in_flight {
                        "..."
                    } else if cooldown > 0.5 {
                        "WAIT"
                    } else {
                        "REFRESH"
                    };
                    let can_refresh = !self.prspy.in_flight && cooldown <= 0.0;
                    if ui
                        .add_enabled(can_refresh, theme::action(refresh_label, vec2(62.0, btn_h)))
                        .on_hover_text(if cooldown > 0.5 {
                            format!("PRSPY cooldown: {:.0} s", cooldown.ceil())
                        } else {
                            "Refresh live PRSPY server list".to_owned()
                        })
                        .clicked()
                    {
                        refresh_clicked = true;
                    }
                    ui.checkbox(&mut self.prspy.include_coop, "Co-Op");
                });

                if let Some(err) = &self.prspy.error {
                    ui.label(
                        RichText::new(err)
                            .size(11.0)
                            .color(colours.danger),
                    );
                } else if self.prspy.in_flight && self.prspy.servers.is_empty() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Fetching PRSPY...").size(11.5).color(colours.muted));
                    });
                } else {
                    let rows = self.prspy.display_rows(&self.maps, &self.catalog, &self.dod);
                    if rows.is_empty() {
                        ui.label(
                            RichText::new("No populated servers matched.")
                                .size(11.0)
                                .color(colours.muted),
                        );
                    } else {
                        ScrollArea::vertical()
                            .id_salt("prspy-servers")
                            .max_height(130.0)
                            .show(ui, |ui| {
                                let narrow = ui.ctx().content_rect().width() < MOBILE_WIDTH;
                                let row_h = if narrow { 44.0 } else { 20.0 };
                                for row in rows {
                                    let server = &row.server;
                                    let layer_text = format!(
                                        "{} {}",
                                        server.mode_short(),
                                        server.layer_abbr()
                                    );
                                    let row_text = format!(
                                        "{:>3}/{:<3}  {} — {} ({})",
                                        server.players,
                                        server.max_players,
                                        server.clean_name(),
                                        server.map_name,
                                        layer_text.trim()
                                    );
                                    if !row.has_pack {
                                        // Avoid `add_enabled(false, ...)` so egui does not double-fade
                                        // `colours.muted`; keep `[NO PACK]` pinned right of truncation.
                                        ui.allocate_ui_with_layout(
                                            vec2(ui.available_width(), row_h),
                                            eframe::egui::Layout::right_to_left(
                                                eframe::egui::Align::Center,
                                            ),
                                            |ui| {
                                                ui.label(
                                                    RichText::new("[NO PACK]")
                                                        .monospace()
                                                        .size(11.0)
                                                        .color(colours.muted),
                                                );
                                                ui.with_layout(
                                                    eframe::egui::Layout::left_to_right(
                                                        eframe::egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        ui.add(
                                                            eframe::egui::Label::new(
                                                                RichText::new(row_text)
                                                                    .monospace()
                                                                    .size(11.0)
                                                                    .color(colours.muted),
                                                            )
                                                            .truncate(),
                                                        );
                                                    },
                                                );
                                            },
                                        );
                                    } else {
                                        let color = if row.is_top {
                                            colours.friendly
                                        } else {
                                            colours.text
                                        };
                                        let label = RichText::new(row_text)
                                            .monospace()
                                            .size(11.0)
                                            .color(color);
                                        if ui
                                            .add(
                                                eframe::egui::Button::new(label)
                                                    .frame(false)
                                                    .min_size(vec2(ui.available_width(), row_h))
                                                    .truncate(),
                                            )
                                            .clicked()
                                        {
                                            chosen_server = Some(server.clone());
                                        }
                                    }
                                }
                            });
                    }
                }
            });
        ui.add_space(4.0);

        if refresh_clicked {
            self.prspy.fetch(ui.ctx(), now_s, false);
        }
        if sync_top_clicked {
            if self.prspy.servers.is_empty() {
                self.prspy.fetch(ui.ctx(), now_s, true);
            } else if let Some(top) =
                select_top_english_server(&self.prspy.servers, self.prspy.include_coop).cloned()
            {
                chosen_server = Some(top);
            }
        }
        if let Some(server) = chosen_server {
            self.apply_live_server(ui.ctx(), &server);
            self.prspy.open = false;
        }
    }

    /// Permanent top `MAP LEGEND` dropdown bar for narrow (`< 720 pt`) screens.
    /// Uses a dedicated `egui::Popup` (not `Role::ComboBox`) so it stays distinct
    /// from map/layer/weapon combo boxes and gets free tap-outside click-blocking.
    pub(crate) fn mobile_legend_bar(&mut self, ui: &mut Ui) {
        const H: f32 = 32.0;
        let colours = theme::palette(self.settings.dark);
        let safe_insets = self.safe_insets();
        let button_id = ui.make_persistent_id("mobile-map-legend");
        let popup_id = button_id.with("popup");
        let is_open = Popup::is_id_open(ui.ctx(), popup_id);

        let (summary_text, has_dods, has_emplacements, team1, team2, assets, emplacement_summary) =
            if let Some(map_name) = self.map.as_ref().map(|m| m.name.clone()) {
                let active = self.dod.layer(&map_name, self.settings.layer.as_deref());
                let pretty = pretty_map_name(&map_name);
                let summary = match active {
                    Some(layer) => format!("MAP LEGEND · {pretty} · {}", layer.label),
                    None => format!("MAP LEGEND · {pretty}"),
                };
                let (has_dods, emp_summary, t1, t2, assets) = extract_layer_intel(active);
                (
                    summary,
                    has_dods,
                    !emp_summary.is_empty(),
                    t1,
                    t2,
                    assets,
                    emp_summary,
                )
            } else {
                (
                    "MAP LEGEND · NO MAP".to_owned(),
                    false,
                    false,
                    None,
                    None,
                    None,
                    Vec::new(),
                )
            };

        let bar_w = ui.available_width().max(80.0);
        let (_auto_id, rect) = ui.allocate_space(vec2(bar_w, H));
        let button_response = ui.interact(rect, button_id, Sense::click());
        if ui.is_rect_visible(rect) {
            let highlighted = is_open
                || button_response.hovered()
                || button_response.is_pointer_button_down_on();
            let (fill, stroke, fg) = if highlighted {
                (
                    colours.inverted_bg,
                    Stroke::new(1.0, colours.inverted_bg),
                    colours.inverted_fg,
                )
            } else {
                (
                    colours.idle_fill,
                    Stroke::new(1.0, colours.border),
                    colours.text,
                )
            };
            let painter = ui.painter();
            painter.rect(rect, CornerRadius::ZERO, fill, stroke, StrokeKind::Inside);
            let text_max_w = (rect.width() - 28.0).max(8.0);
            let galley = painter.layout_no_wrap(
                summary_text,
                FontId::proportional(11.5),
                fg,
            );
            let text_clip = Rect::from_min_max(
                pos2(rect.left() + 8.0, rect.top()),
                pos2(rect.left() + 8.0 + text_max_w, rect.bottom()),
            );
            let text_pos = pos2(
                rect.left() + 8.0,
                rect.center().y - galley.size().y * 0.5,
            );
            painter.with_clip_rect(text_clip).galley(text_pos, galley, fg);

            let cx = rect.right() - 12.0;
            let cy = rect.center().y;
            let tri = if is_open {
                vec![
                    pos2(cx - 3.5, cy + 2.0),
                    pos2(cx + 3.5, cy + 2.0),
                    pos2(cx, cy - 2.5),
                ]
            } else {
                vec![
                    pos2(cx - 3.5, cy - 2.0),
                    pos2(cx + 3.5, cy - 2.0),
                    pos2(cx, cy + 2.5),
                ]
            };
            painter.add(Shape::convex_polygon(tri, fg, Stroke::NONE));
        }

        let screen = ui.ctx().content_rect();
        let safe_bottom = screen.bottom() - safe_insets.bottom - 8.0;
        let safe_left = screen.left() + safe_insets.left + 8.0;
        let safe_right = screen.right() - safe_insets.right - 8.0;
        let safe_max_w = (safe_right - safe_left).max(120.0);
        let popup_w = bar_w.min(safe_max_w);
        let scroll_max_h = (safe_bottom - rect.bottom() - 20.0).clamp(60.0, 280.0);
        let inner_w = (popup_w - 16.0).max(80.0);

        let popup_frame = Frame::NONE
            .fill(colours.popup_bg)
            .stroke(Stroke::new(1.0, colours.popup_border))
            .inner_margin(Margin::same(8))
            .corner_radius(CornerRadius::ZERO)
            .shadow(Shadow::NONE);

        let shown = Popup::menu(&button_response)
            .id(popup_id)
            .align(RectAlign::BOTTOM_START)
            .align_alternatives(&[])
            .gap(2.0)
            .width(popup_w)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .frame(popup_frame)
            .show(|ui| {
                ui.set_min_width(inner_w);
                ui.set_max_width(inner_w);
                ScrollArea::vertical()
                    .id_salt((popup_id, "scroll"))
                    .max_height(scroll_max_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if has_dods || has_emplacements {
                            ui.horizontal(|ui| {
                                if has_dods
                                    && theme::toggle_tile(
                                        ui,
                                        self.settings.dod,
                                        "DOD",
                                        colours,
                                        vec2(64.0, 36.0),
                                    )
                                    .clicked()
                                {
                                    self.settings.dod = !self.settings.dod;
                                }
                                if has_emplacements
                                    && theme::toggle_tile(
                                        ui,
                                        self.settings.emplacements,
                                        "STATIC",
                                        colours,
                                        vec2(72.0, 36.0),
                                    )
                                    .clicked()
                                {
                                    self.settings.emplacements = !self.settings.emplacements;
                                }
                            });
                            ui.add_space(6.0);
                        }
                        if team1.is_some()
                            || team2.is_some()
                            || assets.is_some()
                            || !emplacement_summary.is_empty()
                        {
                            self.render_layer_intel(
                                ui,
                                has_dods,
                                team1.as_deref(),
                                team2.as_deref(),
                                assets.as_ref(),
                                &emplacement_summary,
                                colours,
                            );
                        } else {
                            ui.label(
                                RichText::new("NO LAYER INTEL")
                                    .monospace()
                                    .size(11.0)
                                    .color(colours.muted),
                            );
                        }
                    });
            });

        if let Some(inner) = shown {
            self.open_popup_rect = Some(inner.response.rect);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_layer_intel(
        &self,
        ui: &mut Ui,
        has_dods: bool,
        team1: Option<&str>,
        team2: Option<&str>,
        assets: Option<&pr_core::LayerAssets>,
        emplacement_summary: &[String],
        colours: &Palette,
    ) {
        if team1.is_some() || team2.is_some() {
            ui.horizontal_wrapped(|ui| {
                if let Some(t2) = team2 {
                    let prefix = if self.settings.dod && has_dods {
                        "BLUE DOD: "
                    } else {
                        "BLUE: "
                    };
                    ui.label(
                        RichText::new(format!("{prefix}{}", t2.to_ascii_uppercase()))
                            .family(semibold_family())
                            .size(10.0)
                            .color(colours.friendly),
                    );
                }
                if let Some(t1) = team1 {
                    let prefix = if self.settings.dod && has_dods {
                        "RED DOD: "
                    } else {
                        "RED: "
                    };
                    ui.label(
                        RichText::new(format!("{prefix}{}", t1.to_ascii_uppercase()))
                            .family(semibold_family())
                            .size(10.0)
                            .color(colours.danger),
                    );
                }
            });
        }
        if let Some(assets) = assets {
            let mortar_text = match assets.mortars {
                MortarStatus::Available => match assets.mortar_note.as_deref() {
                    Some(note) => format!("MORTARS: {}", note.to_ascii_uppercase()),
                    None => "MORTARS OK".to_owned(),
                },
                MortarStatus::DisabledByMapSize => "NO MORTARS (<2KM)".to_owned(),
                MortarStatus::DisabledByLayerConfig => match assets.mortar_note.as_deref() {
                    Some(note) => format!("NO MORTARS ({})", note.to_ascii_uppercase()),
                    None => "NO MORTARS".to_owned(),
                },
                MortarStatus::NoLogistics => "NO MORTARS (NO LOGI)".to_owned(),
                MortarStatus::Unknown => String::new(),
            };
            let vehicles_text: Vec<String> = assets
                .vehicles
                .iter()
                .map(|spawn| {
                    let short = self
                        .weapons
                        .by_id(&spawn.weapon_id)
                        .map_or(spawn.weapon_id.as_str(), |w| w.name.as_str());
                    format!("{short} ×{}", spawn.count).to_ascii_uppercase()
                })
                .collect();
            if !mortar_text.is_empty() || !vehicles_text.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    if !mortar_text.is_empty() {
                        let color = if assets.mortars == MortarStatus::Available {
                            colours.muted
                        } else {
                            colours.danger
                        };
                        ui.label(RichText::new(&mortar_text).monospace().size(10.5).color(color));
                    }
                    if !vehicles_text.is_empty() {
                        let sep = if mortar_text.is_empty() { "" } else { "·  " };
                        ui.label(
                            RichText::new(format!("{sep}{}", vehicles_text.join("  ·  ")))
                                .monospace()
                                .size(10.0)
                                .color(colours.text),
                        );
                    }
                });
            }
            if !emplacement_summary.is_empty() {
                ui.label(
                    RichText::new(format!("STATIC: {}", emplacement_summary.join(" · ")))
                        .monospace()
                        .size(10.0)
                        .color(colours.friendly),
                );
            }
        }
    }

    fn layer_picker(&mut self, ui: &mut Ui) {
        let Some(map_name) = self.map.as_ref().map(|m| m.name.clone()) else {
            return;
        };
        let layers = self.dod.layers_for(&map_name);
        if layers.is_empty() {
            return;
        }
        let active = self.dod.layer(&map_name, self.settings.layer.as_deref());
        let active_id = active.map(|l| l.id.clone()).unwrap_or_default();
        let active_label = active.map_or_else(|| "NONE".to_owned(), |l| l.label.clone());
        let (has_dods, emplacement_summary, team1, team2, assets) = extract_layer_intel(active);
        let colours = theme::palette(self.settings.dark);
        let narrow = ui.ctx().content_rect().width() < MOBILE_WIDTH;
        let safe_insets = self.safe_insets();
        let mut picked = None;
        let layer_entries: Vec<(String, String)> = layers
            .iter()
            .map(|layer| {
                let text = match (&layer.team1, &layer.team2) {
                    (Some(t1), Some(t2)) => format!(
                        "{}  ({} vs {})",
                        layer.label,
                        t1.to_ascii_uppercase(),
                        t2.to_ascii_uppercase()
                    ),
                    _ => layer.label.clone(),
                };
                (layer.id.clone(), text)
            })
            .collect();
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("LAYER")
                    .family(semibold_family())
                    .size(11.0)
                    .color(colours.muted),
            );
            safe_combo(
                ui,
                "dod-layer",
                SafeCombo {
                    selected_text: &active_label,
                    button_width: ui.available_width(),
                    popup_width: 280.0,
                    max_height: 320.0,
                    close_behavior: PopupCloseBehavior::CloseOnClick,
                    safe_insets,
                    colours,
                    narrow,
                },
                &mut self.open_popup_rect,
                |ui| {
                    for (id, text) in &layer_entries {
                        if popup_option(ui, *id == active_id, text.as_str(), narrow).clicked() {
                            picked = Some(id.clone());
                        }
                    }
                },
            );
        });
        self.render_layer_intel(
            ui,
            has_dods,
            team1.as_deref(),
            team2.as_deref(),
            assets.as_ref(),
            &emplacement_summary,
            colours,
        );
        if let Some(id) = picked {
            self.select_layer(&id);
        }
    }

    /// Switch category to its first weapon, preferring one available on this layer.
    fn choose_category(&mut self, category: WeaponCategory) {
        let info = self.map.as_ref().map(|m| &m.info);
        let layer = self
            .map
            .as_ref()
            .and_then(|m| self.dod.layer(&m.name, self.settings.layer.as_deref()));
        let weapons = &self.weapons.weapons;
        let first = offered_for_layer(weapons, info, layer, category, self.settings.all_factions)
            .first()
            .or(offered_for_layer(weapons, info, layer, category, true).first())
            .map(|w| w.id.clone());
        if let Some(id) = first {
            self.select_weapon(&id);
        }
    }

    fn weapon_picker(&mut self, ui: &mut Ui) {
        let colours = theme::palette(self.settings.dark);
        let current = self.weapon().clone();
        let narrow = ui.ctx().content_rect().width() < MOBILE_WIDTH;
        let tile_h = if narrow { 36.0 } else { 26.0 };
        let header = format!("BALLISTICS · {}", current.name);
        // Keep a stable id_salt so changing the active weapon name in the
        // header never resets the collapsible open/closed state.
        theme::collapsing_section(ui, "ballistics_section", &header, false, colours, |ui| {
            let mut category = current.category;
            let col_w =
                ((ui.available_width() - ui.spacing().item_spacing.x * 2.0) / 3.0).max(76.0);
            for row in CATEGORIES.chunks(3) {
                ui.horizontal(|ui| {
                    for &(value, label) in row {
                        let upper = label.to_ascii_uppercase();
                        if ui
                            .add(theme::tile(
                                category == value,
                                &upper,
                                colours,
                                vec2(col_w, tile_h),
                            ))
                            .clicked()
                        {
                            category = value;
                        }
                    }
                });
            }
            if category != current.category {
                self.choose_category(category);
                return;
            }
            ui.add_space(4.0);
            self.weapon_list(ui, &current);
            ui.add_space(2.0);
            ui.checkbox(&mut self.settings.all_factions, "All factions' weapons");
            let gravity = self.setup().base_gravity();
            if let Some((near, far)) = range_envelope(&current, gravity) {
                let specs = if current.is_guided() {
                    let top_speed = current.max_speed.max(current.velocity);
                    format!(
                        "MAX {top_speed:.0} M/S  |  RANGE {far:.0} M  |  TTL {:.0} S",
                        current.ttl_s
                    )
                } else if current.is_powered_ballistic() {
                    let top_speed = current.max_speed.max(current.velocity);
                    format!(
                        "MAX {top_speed:.0} M/S  |  {near:.0}–{far:.0} M  |  SPLASH {:.0} M",
                        current.splash_m
                    )
                } else {
                    format!(
                        "{:.0} M/S  |  {near:.0}–{far:.0} M  |  SPLASH {:.0} M",
                        current.velocity, current.splash_m
                    )
                };
                ui.label(
                    RichText::new(specs)
                        .monospace()
                        .size(12.0)
                        .color(colours.muted),
                );
            }
            ui.add_space(2.0);
            self.weapon_options(ui, &current);
        });
    }

    fn weapon_list(&mut self, ui: &mut Ui, current: &WeaponProfile) {
        let info = self.map.as_ref().map(|m| &m.info);
        let layer = self
            .map
            .as_ref()
            .and_then(|m| self.dod.layer(&m.name, self.settings.layer.as_deref()));
        let everything = self.settings.all_factions;
        let filtered = offered_for_layer(&self.weapons.weapons, info, layer, current.category, everything);
        // Never leave the selector empty if a layer disables every weapon in this category.
        let list = if filtered.is_empty() {
            offered_for_layer(&self.weapons.weapons, info, layer, current.category, true)
        } else {
            filtered
        };
        let colours = theme::palette(self.settings.dark);
        let narrow = ui.ctx().content_rect().width() < MOBILE_WIDTH;
        let safe_insets = self.safe_insets();
        let entries: Vec<(String, String, String)> = list
            .into_iter()
            .map(|weapon| {
                let available = layer.is_none_or(|l| l.is_weapon_available(weapon));
                let label = if available {
                    weapon.name.clone()
                } else {
                    format!("{}  [NOT ON LAYER]", weapon.name)
                };
                let factions: Vec<&str> = weapon
                    .factions
                    .iter()
                    .filter_map(|code| self.weapons.factions.get(code))
                    .map(String::as_str)
                    .collect();
                (weapon.id.clone(), label, factions.join("\n"))
            })
            .collect();
        let mut chosen = None;
        safe_combo(
            ui,
            "weapon",
            SafeCombo {
                selected_text: current.name.as_str(),
                button_width: ui.available_width(),
                popup_width: 300.0,
                max_height: 360.0,
                close_behavior: PopupCloseBehavior::CloseOnClick,
                safe_insets,
                colours,
                narrow,
            },
            &mut self.open_popup_rect,
            |ui| {
                for (id, label, factions) in &entries {
                    let row = popup_option(ui, *id == current.id, label.as_str(), narrow)
                        .on_hover_text(factions.as_str());
                    if row.clicked() {
                        chosen = Some(id.clone());
                    }
                }
            },
        );
        if let Some(id) = chosen {
            self.select_weapon(&id);
        }
    }

    fn weapon_options(&mut self, ui: &mut Ui, current: &WeaponProfile) {
        let colours = theme::palette(self.settings.dark);
        if let Some((primary_id, alt_id, primary_tag, alt_tag)) = self.ammo_pair() {
            let narrow = ui.ctx().content_rect().width() < MOBILE_WIDTH;
            let h = if narrow { 32.0 } else { 24.0 };
            let row_label = if primary_tag == "SAM" { "MOUNT" } else { "AMMO" };
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(row_label)
                        .family(semibold_family())
                        .size(11.0)
                        .color(colours.muted),
                );
                if ui
                    .add(theme::tile(
                        current.id == primary_id,
                        primary_tag,
                        colours,
                        vec2(52.0, h),
                    ))
                    .clicked()
                {
                    self.select_weapon(&primary_id);
                }
                if ui
                    .add(theme::tile(
                        current.id == alt_id,
                        alt_tag,
                        colours,
                        vec2(52.0, h),
                    ))
                    .clicked()
                {
                    self.select_weapon(&alt_id);
                }
            });
        }
        if let Some(emp) = self.snapped_emplacement().cloned() {
            let arc_text = match (current.yaw_min_deg, current.yaw_max_deg) {
                (Some(lo), Some(hi)) if current.has_limited_traverse() => {
                    format!("{lo:+.0}°..{hi:+.0}°")
                }
                _ => "360°".to_owned(),
            };
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "SNAPPED · HDG {:.0}° ({arc_text})",
                        emp.yaw_deg
                    ))
                    .monospace()
                    .size(11.0)
                    .color(colours.friendly),
                );
                if ui
                    .add(theme::action("UNSNAP", vec2(54.0, 20.0)))
                    .clicked()
                {
                    self.unsnap_emplacement();
                }
            });
        }
        if current.arcs.len() > 1 {
            let mut arc = self.setup().arc;
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("ARC")
                        .family(semibold_family())
                        .size(11.0)
                        .color(colours.muted),
                );
                let narrow = ui.ctx().content_rect().width() < MOBILE_WIDTH;
                let tile_h = if narrow { 36.0 } else { 24.0 };
                if ui
                    .add(theme::tile(arc == ArcMode::Low, "LOW", colours, vec2(52.0, tile_h)))
                    .clicked()
                {
                    arc = ArcMode::Low;
                }
                if ui
                    .add(theme::tile(arc == ArcMode::High, "HIGH", colours, vec2(52.0, tile_h)))
                    .clicked()
                {
                    arc = ArcMode::High;
                }
            });
            if arc != self.setup().arc {
                self.settings.arc = Some(arc);
            }
        }
        let narrow = ui.ctx().content_rect().width() < MOBILE_WIDTH;
        if current.category == WeaponCategory::Mortar && !narrow {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("GRAVITY")
                        .family(semibold_family())
                        .size(11.0)
                        .color(colours.muted),
                );
                let g = &mut self.settings.mortar_gravity;
                if ui
                    .add(theme::tile(
                        *g == MortarGravity::Project,
                        "14.86",
                        colours,
                        vec2(52.0, 24.0),
                    ))
                    .on_hover_text("As the original web calculator")
                    .clicked()
                {
                    *g = MortarGravity::Project;
                }
                if ui
                    .add(theme::tile(
                        *g == MortarGravity::Game,
                        "14.73 TABLE",
                        colours,
                        vec2(84.0, 24.0),
                    ))
                    .on_hover_text("Reproduces the game's own M252 range table")
                    .clicked()
                {
                    *g = MortarGravity::Game;
                }
            });
        }
        if current.follows_chassis() {
            ui.add(
                Slider::new(&mut self.inputs.pitch_offset_deg, -20.0..=20.0)
                    .text("extra tilt °"),
            )
            .on_hover_text("Added to the slope read from the terrain under you");
        }
        if !current.is_guided() && (current.follows_chassis() || self.settings.park_ring) {
            let narrow = ui.ctx().content_rect().width() < MOBILE_WIDTH;
            let h = if narrow { 32.0 } else { 24.0 };
            let steps = current.zero_steps();
            ui.add_space(2.0);
            ui.horizontal_wrapped(|ui| {
                if theme::toggle_tile(
                    ui,
                    self.settings.park_ring,
                    "FIRE FROM",
                    colours,
                    vec2(76.0, h),
                )
                .on_hover_text("Reverse-solve parking contour around T1 at locked angle (P)")
                .clicked()
                {
                    self.settings.park_ring = !self.settings.park_ring;
                }
                if self.settings.park_ring {
                    if !steps.is_empty() {
                        if ui
                            .add(theme::tile(
                                !self.settings.park_ring_use_zero,
                                "MAX ELEV",
                                colours,
                                vec2(68.0, h),
                            ))
                            .clicked()
                        {
                            self.settings.park_ring_use_zero = false;
                        }
                        let active_z = self
                            .inputs
                            .manual_zero_m
                            .filter(|z| steps.contains(z))
                            .or(current.zero_default_m)
                            .unwrap_or(steps[0]);
                        let z_label = format!("ZERO {active_z}M");
                        if ui
                            .add(theme::tile(
                                self.settings.park_ring_use_zero,
                                &z_label,
                                colours,
                                vec2(78.0, h),
                            ))
                            .clicked()
                        {
                            self.settings.park_ring_use_zero = true;
                        }
                        if self.settings.park_ring_use_zero {
                            let idx = steps.iter().position(|&z| z == active_z).unwrap_or(0);
                            if ui
                                .add_enabled(idx > 0, theme::action("-", vec2(26.0, h)))
                                .clicked()
                            {
                                self.inputs.manual_zero_m = Some(steps[idx - 1]);
                            }
                            if ui
                                .add_enabled(
                                    idx + 1 < steps.len(),
                                    theme::action("+", vec2(26.0, h)),
                                )
                                .clicked()
                            {
                                self.inputs.manual_zero_m = Some(steps[idx + 1]);
                            }
                        }
                    }
                    if current.follows_chassis() {
                        let slope_on = self.park_ring_include_slope();
                        if theme::toggle_tile(ui, slope_on, "SLOPE", colours, vec2(54.0, h))
                            .on_hover_text(
                                "Include chassis ground pitch along P -> T1 (turn off for flat roads)",
                            )
                            .clicked()
                        {
                            self.settings.park_ring_slope = Some(!slope_on);
                        }
                    }
                }
            });
        }
    }

    fn positions(&mut self, ui: &mut Ui) {
        let Some(size) = self.map.as_ref().map(|m| m.info.size) else {
            return;
        };
        let colours = theme::palette(self.settings.dark);
        theme::collapsing_section(ui, "coordinates_section", "COORDINATES", false, colours, |ui| {
            ui.label(
                RichText::new("YOU  (SHOOTER)")
                    .family(semibold_family())
                    .size(11.0)
                    .color(colours.friendly),
            );
            let safe_insets = self.safe_insets();
            let shooter = self.mission.launcher;
            let text = &mut self.inputs.shooter_grid;
            let mut popup_env = PopupEnv {
                safe_insets,
                colours,
                open_rect: &mut self.open_popup_rect,
            };
            match position_row(ui, "shooter", size, text, shooter, &mut popup_env) {
                Some(Ok(spot)) => {
                    self.mission.launcher = Some(spot);
                    self.snapped = None;
                    self.message = None;
                }
                Some(Err(reason)) => self.message = Some(reason),
                None => {}
            }
            if let (Some(spot), Some(map)) = (self.mission.launcher, &self.map) {
                let ground = map.ground.elevation_at(spot.x, spot.y);
                let roof = crate::buildings::roof_hint_at(map.dsm.as_ref(), spot);
                ui.push_id("shooter-height", |ui| {
                    height_row(
                        ui,
                        ground,
                        &mut self.mission.launcher_offset_m,
                        roof,
                        colours.muted,
                    );
                });
            }

            let number = self.mission.active + 1;
            ui.add_space(2.0);
            ui.label(
                RichText::new(format!("TARGET T{number}"))
                    .family(semibold_family())
                    .size(11.0)
                    .color(colours.danger),
            );
            let target = self.mission.active_target().map(|t| t.at);
            let text = &mut self.inputs.target_grid;
            let mut popup_env = PopupEnv {
                safe_insets,
                colours,
                open_rect: &mut self.open_popup_rect,
            };
            match position_row(ui, "target", size, text, target, &mut popup_env) {
                Some(Ok(spot)) => {
                    self.mission.aim_at(spot);
                    self.message = None;
                }
                Some(Err(reason)) => self.message = Some(reason),
                None => {}
            }
            if let (Some(target), Some(map)) =
                (self.mission.targets.get_mut(self.mission.active), &self.map)
            {
                let ground = map.ground.elevation_at(target.at.x, target.at.y);
                let roof = crate::buildings::roof_hint_at(map.dsm.as_ref(), target.at);
                ui.push_id("target-height", |ui| {
                    height_row(ui, ground, &mut target.offset_m, roof, colours.muted);
                });
            }
        });
        if self.mission.active_target().is_some() {
            ui.add_space(4.0);
            theme::collapsing_section(
                ui,
                "spotter_section",
                "SPOTTER CORRECTION",
                false,
                colours,
                |ui| {
                    self.spotter_pad(ui, false);
                    self.target_tags(ui, false);
                },
            );
        }
        self.obstacle_controls(ui);
    }

    /// Relative spotter corrections (`ADD`/`DROP`, `LEFT`/`RIGHT`) along the
    /// current launcher -> target firing line.
    fn spotter_pad(&mut self, ui: &mut Ui, touch: bool) {
        let Some(size) = self.map.as_ref().map(|m| m.info.size) else {
            return;
        };
        if self.mission.launcher.is_none() || self.mission.active_target().is_none() {
            return;
        }
        let h = if touch { 44.0 } else { 22.0 };
        let w = if touch { 68.0 } else { 58.0 };
        if touch {
            let colours = theme::palette(self.settings.dark);
            ui.add_space(4.0);
            theme::section_header(ui, "SPOTTER CORRECTION", colours);
        }
        ui.horizontal_wrapped(|ui| {
            for (label, add, right) in [
                ("DROP 50", -50.0, 0.0),
                ("DROP 25", -25.0, 0.0),
                ("ADD 25", 25.0, 0.0),
                ("ADD 50", 50.0, 0.0),
            ] {
                if ui.add(theme::action(label, vec2(w, h))).clicked() {
                    self.mission.shift_active_relative(add, right, size);
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (label, add, right) in [
                ("LEFT 50", 0.0, -50.0),
                ("LEFT 25", 0.0, -25.0),
                ("RIGHT 25", 0.0, 25.0),
                ("RIGHT 50", 0.0, 50.0),
            ] {
                if ui.add(theme::action(label, vec2(w, h))).clicked() {
                    self.mission.shift_active_relative(add, right, size);
                }
            }
        });
    }

    /// One-tap short labels (`FOB`, `HAB`, `TOW`, `ROOF`, `INF`) on active target.
    fn target_tags(&mut self, ui: &mut Ui, touch: bool) {
        let Some(current_tag) = self.mission.active_target().map(|t| t.tag) else {
            return;
        };
        let h = if touch { 44.0 } else { 22.0 };
        let w = if touch { 50.0 } else { 42.0 };
        let colours = theme::palette(self.settings.dark);
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("TAG")
                    .family(semibold_family())
                    .size(11.0)
                    .color(colours.muted),
            );
            for tag in TargetTag::ALL {
                let selected = current_tag == Some(tag);
                if ui
                    .add(theme::tile(selected, tag.label(), colours, vec2(w, h)))
                    .clicked()
                {
                    self.mission.toggle_active_tag(tag);
                }
            }
        });
    }

    /// Optional near-field obstacle (building/wall/treeline) clearance check.
    fn obstacle_controls(&mut self, ui: &mut Ui) {
        let colours = theme::palette(self.settings.dark);
        ui.add_space(4.0);
        theme::collapsing_section(
            ui,
            "obstacle_section",
            "NEAR OBSTACLE",
            self.inputs.obstacle_enabled,
            colours,
            |ui| {
            ui.checkbox(
                &mut self.inputs.obstacle_enabled,
                "Check building/wall in front of shooter",
            );
            if self.inputs.obstacle_enabled {
                ui.horizontal(|ui| {
                    ui.label("Height");
                    ui.add(
                        DragValue::new(&mut self.inputs.obstacle_height_m)
                            .range(1.0..=150.0)
                            .speed(0.5)
                            .suffix(" m"),
                    );
                    ui.label("at");
                    ui.add(
                        DragValue::new(&mut self.inputs.obstacle_distance_m)
                            .range(2.0..=300.0)
                            .speed(1.0)
                            .suffix(" m"),
                    );
                });
            }
        });
    }

    fn target_list(&mut self, ui: &mut Ui, shots: &[Shot]) {
        let colours = theme::palette(self.settings.dark);
        theme::collapsing_section(ui, "fire_mission_section", "FIRE MISSION", false, colours, |ui| {
            if self.mission.targets.is_empty() {
                ui.weak("Click map to designate target · Ctrl+click adds more");
                return;
            }
            ui.with_layout(
                eframe::egui::Layout::right_to_left(eframe::egui::Align::TOP),
                |ui| {
                    if ui.add(theme::action("CLEAR ALL", vec2(68.0, 22.0))).clicked() {
                        self.mission.clear_targets();
                    }
                },
            );
            let weapon = self.weapon().clone();
            let (mut select, mut remove) = (None, None);
            for (index, target) in self.mission.targets.iter().enumerate() {
                let code = target.code(index + 1);
                let grid = self.grid_label(target.at);
                let (az, elev, alert) = mission_row_cells(&weapon, shots.get(index));
                // Place `×` first in right_to_left so padded button width never widens Panel::right.
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), 24.0),
                    eframe::egui::Layout::right_to_left(eframe::egui::Align::Center),
                    |ui| {
                        if ui
                            .add(theme::action("×", vec2(22.0, 22.0)))
                            .on_hover_text("Remove (Delete)")
                            .clicked()
                        {
                            remove = Some(index);
                        }
                        let active = index == self.mission.active;
                        let row_w = ui.available_width().max(120.0);
                        if fire_mission_row(
                            ui,
                            MissionRow {
                                active,
                                code: &code,
                                grid: &grid,
                                az,
                                elev,
                                alert,
                            },
                            colours,
                            vec2(row_w, 24.0),
                        )
                        .clicked()
                        {
                            select = Some(index);
                        }
                    },
                );
            }
            if let Some(index) = select {
                self.mission.active = index;
            }
            if let Some(index) = remove {
                self.mission.remove(index);
            }
            self.line_builder(ui);
        });
    }

    fn line_builder(&mut self, ui: &mut Ui) {
        let count = self.mission.targets.len();
        if count < 2 {
            return;
        }
        let splash_m = self.weapon().splash_m;
        let narrow = ui.ctx().content_rect().width() < MOBILE_WIDTH;
        let btn_h = if narrow { 44.0 } else { 24.0 };
        ui.horizontal_wrapped(|ui| {
            ui.add(DragValue::new(&mut self.inputs.line_rounds).range(2..=MAX_TARGETS));
            let label = format!("BARRAGE T1–T{count}");
            if ui
                .add(theme::action(&label, vec2(118.0, btn_h)))
                .on_hover_text("Evenly spaced rounds between T1 and last target")
                .clicked()
            {
                self.mission.line(self.inputs.line_rounds);
            }
            if ui
                .add(theme::action("AUTO SHEAF", vec2(84.0, btn_h)))
                .on_hover_text(format!("Space rounds by splash radius ({splash_m:.0} m)"))
                .clicked()
            {
                self.mission.line_by_spacing(splash_m);
            }
        });
    }

    fn options(&mut self, ui: &mut Ui) {
        let colours = theme::palette(self.settings.dark);
        theme::collapsing_section(ui, "display_section", "DISPLAY", false, colours, |ui| {
            ui.checkbox(&mut self.settings.dod, "Dome of Death zones (D)");
            ui.checkbox(&mut self.settings.emplacements, "Static emplacements (E)");
            ui.checkbox(&mut self.settings.buildings, "Buildings overlay (B)");
            ui.checkbox(&mut self.settings.building_occlusion, "Building occlusion");
            ui.checkbox(&mut self.settings.park_ring, "Fire-From Ring around T1 (P)");
            ui.checkbox(&mut self.settings.grid, "Grid lines (G)");
            ui.checkbox(&mut self.settings.grid_labels, "Viewport grid labels (L)");
            ui.checkbox(&mut self.settings.rings, "Range rings");
            ui.checkbox(&mut self.settings.dispersion, "Dispersion ellipse");
            ui.checkbox(&mut self.settings.profile, "Elevation profile (wide)");
            ui.horizontal(|ui| {
                ui.label("Profile Y-axis");
                if ui
                    .add(theme::tile(
                        self.settings.profile_scale == crate::settings::ProfileScale::ShiftedLog,
                        "LOG",
                        colours,
                        vec2(54.0, 24.0),
                    ))
                    .clicked()
                {
                    self.settings.profile_scale = crate::settings::ProfileScale::ShiftedLog;
                }
                if ui
                    .add(theme::tile(
                        self.settings.profile_scale == crate::settings::ProfileScale::Linear,
                        "LINEAR",
                        colours,
                        vec2(64.0, 24.0),
                    ))
                    .clicked()
                {
                    self.settings.profile_scale = crate::settings::ProfileScale::Linear;
                }
            });
            ui.checkbox(&mut self.settings.sight_preview, "Sight preview");
            ui.checkbox(
                &mut self.settings.auto_sync_prspy,
                "Auto-sync top [ENG] PRSPY server on launch",
            );
            ui.checkbox(&mut self.settings.dark, "Dark smoked-glass theme");
            ui.add(
                Slider::new(&mut self.settings.contour_opacity, 0.15..=1.0)
                    .text("contour strength"),
            );
            #[cfg(all(not(target_arch = "wasm32"), not(target_os = "android")))]
            if ui
                .checkbox(&mut self.settings.always_on_top, "Always on top")
                .changed()
            {
                self.send_window_level(ui.ctx());
            }
        });
    }

    fn sidebar_footer(&mut self, ui: &mut Ui) {
        let colours = theme::palette(self.settings.dark);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            #[cfg(all(not(target_arch = "wasm32"), not(target_os = "android")))]
            if ui
                .add(theme::action("COMPACT VIEW", vec2(114.0, 26.0)))
                .on_hover_text("Floating HUD over the game with numbers only")
                .clicked()
            {
                self.set_compact(ui.ctx(), true);
            }
            let keys_resp = ui.add(theme::action("KEYS (?)", vec2(74.0, 26.0)));
            let popup_frame = Frame::NONE
                .fill(colours.popup_bg)
                .stroke(Stroke::new(1.0, colours.popup_border))
                .inner_margin(Margin::same(8))
                .corner_radius(CornerRadius::ZERO)
                .shadow(Shadow::NONE);
            Popup::menu(&keys_resp)
                .align(RectAlign::TOP_END)
                .gap(4.0)
                .width(264.0)
                .frame(popup_frame)
                .show(|ui| {
                    const SHORTCUTS: [(&str, &str); 16] = [
                        ("Shift+Click", "Shooter / snap"),
                        ("Ctrl+Click", "Add target"),
                        ("Right-Click", "Remove target"),
                        ("F", "Fit map"),
                        ("G", "Grid lines"),
                        ("L", "Grid labels"),
                        ("D", "DOD zones"),
                        ("E", "Static guns"),
                        ("P", "Fire-from ring"),
                        ("C", "Contours"),
                        ("B", "Buildings"),
                        ("O", "Opening flow"),
                        ("R", "Reticle drop"),
                        ("1–9 / [ ]", "Select target"),
                        ("Del / Backspace", "Remove active"),
                        ("Ctrl+C", "Copy call"),
                    ];
                    eframe::egui::Grid::new("shortcuts-grid")
                        .num_columns(2)
                        .spacing(vec2(10.0, 4.0))
                        .show(ui, |ui| {
                            for (key, desc) in SHORTCUTS {
                                theme::keycap(ui, key, colours);
                                ui.label(RichText::new(desc).size(11.0).color(colours.text));
                                ui.end_row();
                            }
                        });
                });
        });
    }

    /// Shared Opening Flow controls for desktop `side_panel` and mobile `DISPLAY` tab.
    fn opening_flow_section(&mut self, ui: &mut Ui) {
        let colours = theme::palette(self.settings.dark);
        let narrow = ui.ctx().content_rect().width() < MOBILE_WIDTH;
        let btn_h = if narrow { 44.0 } else { 22.0 };
        let safe_insets = self.safe_insets();
        let layer = self.active_dod_layer();
        let t1_label = crate::flow::team_label(DodTeam::Team1, layer);
        let t2_label = crate::flow::team_label(DodTeam::Team2, layer);
        let capturable_cps: Vec<(i32, String)> = layer
            .map(|l| {
                l.control_points
                    .iter()
                    .filter(|cp| !cp.fixed)
                    .map(|cp| {
                        let name = if cp.name.trim().is_empty() {
                            format!("Objective {}", cp.id)
                        } else {
                            cp.name.clone()
                        };
                        (cp.id, name)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let notices: Vec<String> = self
            .map
            .as_ref()
            .map(|map| {
                self.flow
                    .notices(map, layer, self.settings.flow_teams)
                    .into_iter()
                    .map(|n| n.message(layer))
                    .collect()
            })
            .unwrap_or_default();

        let mover_label = |kind: Option<MoverKind>| -> String {
            match kind {
                None => "Any asset".to_owned(),
                Some(k) => self
                    .movers
                    .by_kind(k)
                    .map(|p| p.label.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| k.label())
                    .to_owned(),
            }
        };
        let selected_mover_text = mover_label(self.settings.flow_mover);
        let mover_options: [(MoverKind, String, bool); MoverKind::COUNT] =
            MoverKind::ALL.map(|k| {
                let label = mover_label(Some(k));
                let enabled = self.flow.class_has_spawns(self.settings.flow_teams, k)
                    || self.settings.flow_mover == Some(k);
                (k, label, enabled)
            });

        theme::collapsing_section(
            ui,
            "opening_flow_section",
            "OPENING FLOW",
            self.settings.flow_enabled,
            colours,
            |ui| {
            ui.checkbox(&mut self.settings.flow_enabled, "Show opening flow (O)");

            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("TEAMS")
                        .family(semibold_family())
                        .size(10.5)
                        .color(colours.muted),
                );
                let gap = ui.spacing().item_spacing.x;
                let tile_w = ((ui.available_width() - gap * 2.0) / 3.0).max(48.0);
                for (team, label) in [
                    (FlowTeams::Team1, t1_label.as_str()),
                    (FlowTeams::Team2, t2_label.as_str()),
                    (FlowTeams::Both, "BOTH"),
                ] {
                    if ui
                        .add(theme::tile(
                            self.settings.flow_teams == team,
                            label,
                            colours,
                            vec2(tile_w, btn_h),
                        ))
                        .clicked()
                    {
                        self.settings.flow_teams = team;
                    }
                }
            });

            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("DOMAINS")
                        .family(semibold_family())
                        .size(10.5)
                        .color(colours.muted),
                );
                let gap = ui.spacing().item_spacing.x;
                let tile_w = ((ui.available_width() - gap * 2.0) / 3.0).max(42.0);
                for (domain, label, active) in [
                    (MoverDomain::Land, "LAND", self.settings.flow_land),
                    (MoverDomain::Sea, "SEA", self.settings.flow_sea),
                    (MoverDomain::Air, "AIR", self.settings.flow_air),
                ] {
                    if ui
                        .add(theme::tile(active, label, colours, vec2(tile_w, btn_h)))
                        .clicked()
                    {
                        let next = !active;
                        match domain {
                            MoverDomain::Land => self.settings.flow_land = next,
                            MoverDomain::Sea => self.settings.flow_sea = next,
                            MoverDomain::Air => self.settings.flow_air = next,
                        }
                        if !next
                            && self
                                .settings
                                .flow_mover
                                .is_some_and(|m| m.domain() == domain)
                        {
                            self.settings.flow_mover = None;
                        }
                        self.flow.set_domains(crate::flow::FlowDomains {
                            land: self.settings.flow_land,
                            sea: self.settings.flow_sea,
                            air: self.settings.flow_air,
                        });
                    }
                }
            });

            let max_horizon_s = crate::flow::MAX_HORIZON_S as u32;
            let mut sec = if self.settings.flow_horizon_min.is_finite() {
                (self.settings.flow_horizon_min * 60.0)
                    .round()
                    .clamp(0.0, max_horizon_s as f32) as u32
            } else {
                300
            };
            let horizon_changed = ui
                .scope(|ui| {
                    // Widen the track and raise rail contrast against smoked-glass panels
                    // so 5 s increments scrub predictably across 0..=450 s.
                    ui.spacing_mut().slider_width =
                        (ui.available_width() - 132.0).clamp(112.0, 168.0);
                    ui.visuals_mut().widgets.inactive.bg_fill = colours.popup_border;
                    ui.add(
                        Slider::new(&mut sec, 0..=max_horizon_s)
                            .step_by(5.0)
                            .clamping(eframe::egui::SliderClamping::Edits)
                            .trailing_fill(true)
                            .text("Horizon (s)"),
                    )
                    .changed()
                })
                .inner;
            if horizon_changed {
                self.settings.flow_horizon_min = sec as f32 / 60.0;
                self.flow.cursor_s = f64::from(sec);
                self.flow.playing = false;
            }

            ui.horizontal(|ui| {
                let play_label = if self.flow.playing { "PAUSE" } else { "PLAY" };
                if ui
                    .add(theme::tile(
                        self.flow.playing,
                        play_label,
                        colours,
                        vec2(54.0, btn_h),
                    ))
                    .clicked()
                {
                    self.flow.playing = !self.flow.playing;
                }
                for (speed, label) in [(1.0_f32, "1X"), (2.0_f32, "2X"), (4.0_f32, "4X")] {
                    let selected = (self.flow.speed_x - speed).abs() < 0.01;
                    if ui
                        .add(theme::tile(selected, label, colours, vec2(32.0, btn_h)))
                        .clicked()
                    {
                        self.flow.speed_x = speed;
                    }
                }
                ui.label(
                    RichText::new(crate::readout::format_mm_ss(self.flow.cursor_s))
                        .monospace()
                        .size(11.5)
                        .color(colours.muted),
                );
            });

            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("ASSET")
                        .family(semibold_family())
                        .size(10.5)
                        .color(colours.muted),
                );
                let current_mover = self.settings.flow_mover;
                let mut picked: Option<Option<MoverKind>> = None;
                let combo_w = ui.available_width().clamp(120.0, 210.0);
                safe_combo(
                    ui,
                    "opening-flow-mover",
                    SafeCombo {
                        selected_text: &selected_mover_text,
                        button_width: combo_w,
                        popup_width: 220.0,
                        max_height: 320.0,
                        close_behavior: PopupCloseBehavior::CloseOnClick,
                        safe_insets,
                        colours,
                        narrow,
                    },
                    &mut self.open_popup_rect,
                    |ui| {
                        if popup_option(ui, current_mover.is_none(), "Any asset", narrow).clicked()
                        {
                            picked = Some(None);
                            ui.close();
                        }
                        for (kind, label, enabled) in &mover_options {
                            let is_selected = current_mover == Some(*kind);
                            ui.add_enabled_ui(*enabled, |ui| {
                                if popup_option(ui, is_selected, label.as_str(), narrow).clicked()
                                {
                                    picked = Some(Some(*kind));
                                    ui.close();
                                }
                            });
                        }
                    },
                );
                if let Some(choice) = picked {
                    self.settings.flow_mover = choice;
                    if let Some(kind) = choice {
                        match kind.domain() {
                            MoverDomain::Land => self.settings.flow_land = true,
                            MoverDomain::Sea => self.settings.flow_sea = true,
                            MoverDomain::Air => self.settings.flow_air = true,
                        }
                        self.flow.set_domains(crate::flow::FlowDomains {
                            land: self.settings.flow_land,
                            sea: self.settings.flow_sea,
                            air: self.settings.flow_air,
                        });
                    }
                }
            });

            ui.checkbox(&mut self.settings.flow_likelihood, "Heuristic likelihood");
            if self.settings.flow_likelihood {
                ui.add(
                    Slider::new(&mut self.settings.flow_exponent, 0.5..=16.0).text("Exponent"),
                );
            }

            if !capturable_cps.is_empty() {
                ui.add_space(2.0);
                ui.label(
                    RichText::new("Toward nearest selected objective")
                        .size(11.0)
                        .color(colours.muted),
                );
                for (cp_id, cp_name) in capturable_cps {
                    ui.push_id(cp_id, |ui| {
                        let mut checked = self
                            .flow
                            .selected_objectives
                            .get(&cp_id)
                            .copied()
                            .unwrap_or(true);
                        if ui.checkbox(&mut checked, cp_name).changed() {
                            self.flow.selected_objectives.insert(cp_id, checked);
                            self.flow.mark_objectives_dirty();
                        }
                    });
                }
            }

            if self.flow.is_busy() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    let msg = match self.flow.progress() {
                        Some((done, total)) => format!("Computing opening flow… ({done}/{total})"),
                        None => "Computing opening flow…".to_owned(),
                    };
                    ui.label(RichText::new(msg).size(11.0).color(colours.muted));
                });
            }

            if self.settings.flow_enabled && !notices.is_empty() {
                let notice_color = if colours.background.r() > 128 {
                    Color32::from_rgb(0x9A, 0x5B, 0x00)
                } else {
                    Color32::from_rgb(0xF5, 0xA6, 0x23)
                };
                for msg in notices {
                    ui.label(RichText::new(msg).size(11.0).color(notice_color));
                }
            }

            ui.label(
                RichText::new("PR-derived estimate · Likelihood is heuristic")
                    .size(10.5)
                    .color(colours.muted),
            );
        });
    }
}

fn extract_layer_intel(
    active: Option<&pr_core::DodLayer>,
) -> (
    bool,
    Vec<String>,
    Option<String>,
    Option<String>,
    Option<pr_core::LayerAssets>,
) {
    let has_dods = active.is_some_and(pr_core::DodLayer::has_dods);
    let emplacement_summary: Vec<String> = active.map_or_else(Vec::new, |layer| {
        let mut counts = std::collections::BTreeMap::<&str, usize>::new();
        for emp in &layer.emplacements {
            *counts
                .entry(crate::overlay::short_emplacement_tag(&emp.weapon_id))
                .or_insert(0) += 1;
        }
        counts
            .into_iter()
            .map(|(tag, n)| format!("{tag} ×{n}"))
            .collect()
    });
    let team1 = active.and_then(|l| l.team1.clone());
    let team2 = active.and_then(|l| l.team2.clone());
    let assets = active.map(|l| l.assets.clone());
    (has_dods, emplacement_summary, team1, team2, assets)
}

fn mobile_height_row(
    ui: &mut Ui,
    ground_m: f64,
    offset_m: &mut f64,
    roof_agl: Option<f64>,
    muted: eframe::egui::Color32,
) {
    const H: f32 = 44.0;
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!("GND {ground_m:.1} M +"))
                .monospace()
                .size(12.0)
                .color(muted),
        );
        ui.add(
            DragValue::new(offset_m)
                .range(-30.0..=150.0)
                .speed(0.5)
                .suffix(" m"),
        );
        if ui.add(theme::action("+FLOOR", vec2(62.0, H))).clicked() {
            *offset_m = (*offset_m + FLOOR_M).clamp(-30.0, 150.0);
        }
        if ui.add(theme::action("-FLOOR", vec2(62.0, H))).clicked() {
            *offset_m = (*offset_m - FLOOR_M).clamp(-30.0, 150.0);
        }
        if let Some(roof) = roof_agl {
            let label = format!("SET ROOF (+{roof:.1} M)");
            if ui.add(theme::action(&label, vec2(148.0, H))).clicked() {
                *offset_m = roof.clamp(-30.0, 150.0);
            }
        }
    });
}
