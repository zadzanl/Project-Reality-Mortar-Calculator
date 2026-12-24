//! BF5 control column and mobile bottom-sheet controls.

use eframe::egui::{
    vec2, Button, CollapsingHeader, ComboBox, DragValue, PopupCloseBehavior, RichText, ScrollArea,
    Slider, TextEdit, Ui,
};
use pr_assets::pretty_map_name;
use pr_core::{
    grid_to_xy, parse_grid_ref, range_envelope, xy_to_grid, ArcMode, GridRef, MortarStatus, Vec2,
    WeaponAvailability, WeaponCategory, WeaponProfile, GRID_COLUMNS,
};

use crate::app::CalcApp;
use crate::arsenal::{offered_for_layer, CATEGORIES};
use crate::canvas::ClickMode;
use crate::fire::{elevation_text, MortarGravity, Shot};
use crate::keypad::PickerTarget;
use crate::mission::{TargetTag, MAX_TARGETS};
use crate::prspy::{is_english_server, match_map_and_layer, rank_servers, select_top_english_server};
use crate::theme::{self, semibold_family};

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
        }
    }
}

/// `fallujah_west` as `Fallujah West`.
pub(crate) fn pretty_name(map: &str) -> String {
    pretty_map_name(map)
}

/// Column, row and keypad lists. Sets `picked` when one is chosen.
fn grid_lists(ui: &mut Ui, salt: &str, picked: &mut Option<GridRef>) {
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
    ComboBox::from_id_salt((salt, "column"))
        .width(34.0)
        .selected_text(shown(column.to_string()))
        .show_ui(ui, |ui| {
            for letter in GRID_COLUMNS {
                if ui.selectable_label(column == letter, letter.to_string()).clicked() {
                    (column, touched) = (letter, true);
                }
            }
        });
    ComboBox::from_id_salt((salt, "row"))
        .width(34.0)
        .selected_text(shown(row.to_string()))
        .show_ui(ui, |ui| {
            for number in 1..=13 {
                if ui.selectable_label(row == number, number.to_string()).clicked() {
                    (row, touched) = (number, true);
                }
            }
        });
    ComboBox::from_id_salt((salt, "keypad"))
        .width(46.0)
        .selected_text(shown(format!("KP {keypad}")))
        .show_ui(ui, |ui| {
            for number in [7, 8, 9, 4, 5, 6, 1, 2, 3] {
                if ui.selectable_label(keypad == number, number.to_string()).clicked() {
                    (keypad, touched) = (number, true);
                }
            }
        });
    if touched {
        *picked = GridRef::new(column, row, keypad).ok();
    }
}

/// Grid text and lists. Returns a new position when the user names another
/// square, or why the typed one is not a square.
fn position_row(
    ui: &mut Ui,
    salt: &str,
    size: f64,
    text: &mut String,
    current: Option<Vec2>,
) -> Option<Result<Vec2, String>> {
    let grid = current.and_then(|p| xy_to_grid(p.x, p.y, size).ok());
    let mut picked = grid;
    let mut error = None;
    ui.horizontal(|ui| {
        let id = ui.make_persistent_id((salt, "text"));
        if !ui.memory(|memory| memory.has_focus(id)) {
            *text = grid.map(|g| g.to_string()).unwrap_or_default();
        }
        let field = ui.add(
            TextEdit::singleline(text)
                .id(id)
                .hint_text("D6-7")
                .desired_width(68.0),
        );
        if field.lost_focus() && !text.trim().is_empty() {
            match parse_grid_ref(text) {
                Ok(typed) => picked = Some(typed),
                Err(reason) => error = Some(reason.to_string()),
            }
        }
        grid_lists(ui, salt, &mut picked);
    });
    if let Some(error) = error {
        return Some(Err(error));
    }
    let moved = picked.filter(|&p| Some(p) != grid)?;
    Some(grid_to_xy(moved, size).map_err(|e| e.to_string()))
}

fn height_row(ui: &mut Ui, ground_m: f64, offset_m: &mut f64, muted: eframe::egui::Color32) {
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
            *offset_m += FLOOR_M;
        }
        if ui.add(theme::action("-FLOOR", vec2(52.0, 22.0))).clicked() {
            *offset_m -= FLOOR_M;
        }
    });
}

/// One line per target: where it is and what to dial.
fn summary(code: &str, grid: &str, weapon: &WeaponProfile, shot: Option<&Shot>) -> String {
    match shot.map(|s| &s.solution) {
        None => format!("{code}  {grid}"),
        Some(Err(_)) => format!("{code}  {grid}  NO SHOT"),
        Some(Ok(solution)) => {
            let blocked = if solution.collision.is_some()
                || shot.and_then(|s| s.obstacle).is_some_and(|o| !o.clears)
            {
                "  BLOCKED"
            } else {
                ""
            };
            format!(
                "{code}  {grid}  {:.0}°  {}{blocked}",
                solution.azimuth_deg,
                elevation_text(weapon, solution).0.to_ascii_uppercase()
            )
        }
    }
}

impl CalcApp {
    pub(crate) fn side_panel(&mut self, ui: &mut Ui, shots: &[Shot]) {
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.notice(ui);
                self.map_picker(ui);
                ui.separator();
                self.weapon_picker(ui);
                ui.separator();
                self.readout(ui, shots);
                ui.separator();
                self.positions(ui);
                ui.separator();
                self.target_list(ui, shots);
                ui.separator();
                self.options(ui);
            });
    }

    /// Scrollable body of the mobile (`< 720 pt`) bottom sheet.
    pub(crate) fn mobile_sheet_body(&mut self, ui: &mut Ui, shots: &[Shot], max_height: f32) {
        ScrollArea::vertical()
            .min_scrolled_height(max_height)
            .max_height(max_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.notice(ui);
                self.map_picker(ui);
                ui.separator();
                self.weapon_picker(ui);
                ui.separator();
                self.readout(ui, shots);
                if self.settings.profile && shots.get(self.mission.active).is_some() {
                    ui.add_space(4.0);
                    ui.allocate_ui(vec2(ui.available_width(), 110.0), |ui| {
                        self.side_view(ui, shots);
                    });
                }
                ui.separator();
                self.mobile_positions(ui);
                self.spotter_pad(ui, true);
                self.target_tags(ui, true);
                self.obstacle_controls(ui);
                ui.separator();
                self.mobile_targets(ui, shots);
                ui.separator();
                self.mobile_display_options(ui);
            });
    }

    fn mobile_positions(&mut self, ui: &mut Ui) {
        const H: f32 = 40.0;
        if self.map.is_none() {
            return;
        }
        let colours = theme::palette(self.settings.dark);
        theme::section_header(ui, "COORDINATES", colours);
        let launcher_grid = self
            .mission
            .launcher
            .map_or_else(|| "NOT SET".to_owned(), |p| self.grid_label(p));
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("YOU")
                    .family(semibold_family())
                    .size(12.0)
                    .color(colours.friendly),
            );
            if ui
                .add(
                    Button::new(RichText::new(format!("{launcher_grid}  PICK")).monospace())
                        .min_size(vec2(132.0, H)),
                )
                .clicked()
            {
                self.open_grid_picker(PickerTarget::Launcher);
            }
        });
        if let (Some(spot), Some(map)) = (self.mission.launcher, &self.map) {
            let ground = map.ground.elevation_at(spot.x, spot.y);
            ui.push_id("mobile-shooter-height", |ui| {
                mobile_height_row(ui, ground, &mut self.mission.launcher_offset_m, colours.muted);
            });
        }

        let number = self.mission.active + 1;
        let target_grid = self
            .mission
            .active_target()
            .map_or_else(|| "NOT SET".to_owned(), |t| self.grid_label(t.at));
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("T{number}"))
                    .family(semibold_family())
                    .size(12.0)
                    .color(colours.danger),
            );
            if ui
                .add(
                    Button::new(RichText::new(format!("{target_grid}  PICK")).monospace())
                        .min_size(vec2(132.0, H)),
                )
                .clicked()
            {
                self.open_grid_picker(PickerTarget::Target);
            }
        });
        if let (Some(target), Some(map)) = (self.mission.targets.get_mut(self.mission.active), &self.map)
        {
            let ground = map.ground.elevation_at(target.at.x, target.at.y);
            ui.push_id("mobile-target-height", |ui| {
                mobile_height_row(ui, ground, &mut target.offset_m, colours.muted);
            });
        }
    }

    fn mobile_targets(&mut self, ui: &mut Ui, shots: &[Shot]) {
        const H: f32 = 40.0;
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
            ui.weak("Use SET TARGET or KEYPAD to designate a target.");
            return;
        }
        let weapon = self.weapon().clone();
        let (mut select, mut remove) = (None, None);
        for (index, target) in self.mission.targets.iter().enumerate() {
            let grid = self.grid_label(target.at);
            let line = summary(&target.code(index + 1), &grid, &weapon, shots.get(index));
            ui.horizontal(|ui| {
                let active = index == self.mission.active;
                if ui
                    .add(theme::mono_tile(active, line, 13.5, colours, vec2(220.0, H)))
                    .clicked()
                {
                    select = Some(index);
                }
                if ui.add(theme::action("×", vec2(40.0, H))).clicked() {
                    remove = Some(index);
                }
            });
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
        const H: f32 = 40.0;
        let colours = theme::palette(self.settings.dark);
        theme::section_header(ui, "DISPLAY", colours);
        ui.horizontal_wrapped(|ui| {
            let mut toggle = |value: &mut bool, label: &str| {
                if ui.add(theme::tile(*value, label, colours, vec2(68.0, H))).clicked() {
                    *value = !*value;
                }
            };
            toggle(&mut self.settings.grid, "GRID");
            toggle(&mut self.settings.grid_labels, "LABELS");
            toggle(&mut self.settings.dod, "DOD");
            toggle(&mut self.settings.contours, "CONTOURS");
            toggle(&mut self.settings.rings, "RINGS");
            toggle(&mut self.settings.dispersion, "SPREAD");
            toggle(&mut self.settings.dark, "DARK");
        });
        if self.settings.contours {
            ui.add(
                Slider::new(&mut self.settings.contour_opacity, 0.2..=1.0)
                    .text("contour strength"),
            );
        }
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
        let now_s = ui.input(|i| i.time);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("MAP")
                    .family(semibold_family())
                    .size(11.0)
                    .color(colours.muted),
            );
            ui.with_layout(eframe::egui::Layout::right_to_left(eframe::egui::Align::Center), |ui| {
                let label = if self.prspy.in_flight { "SYNC..." } else { "LIVE" };
                if ui
                    .add(theme::tile(self.prspy.open, label, colours, vec2(52.0, 20.0)))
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
        ui.separator();
        if self.prspy.open {
            self.prspy_drawer(ui, now_s);
        }
        let current = self.settings.map.clone().unwrap_or_default();
        let mut chosen = None;
        ui.horizontal(|ui| {
            let title = if current.is_empty() {
                "NONE".to_owned()
            } else {
                pretty_name(&current)
            };
            ComboBox::from_id_salt("map")
                .selected_text(title)
                .width(210.0)
                .height(420.0)
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .show_ui(ui, |ui| {
                    let filter = TextEdit::singleline(&mut self.inputs.map_filter)
                        .hint_text("Filter maps...");
                    ui.add(filter);
                    let wanted = self.inputs.map_filter.trim().to_lowercase();
                    for name in &self.maps {
                        let title = pretty_name(name);
                        if title.to_lowercase().contains(&wanted)
                            && ui.selectable_label(*name == current, title).clicked()
                        {
                            chosen = Some(name.clone());
                            ui.close();
                        }
                    }
                });
            if self.loader.is_loading() {
                ui.spinner();
            } else if let Some(map) = &self.map {
                ui.label(
                    RichText::new(format!("{:.0} M", map.info.size))
                        .monospace()
                        .size(12.5)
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
                        .add(theme::action("TOP [ENG]", vec2(74.0, 22.0)))
                        .on_hover_text("Load the most populated English PvP server")
                        .clicked()
                    {
                        sync_top_clicked = true;
                    }
                    let refresh_label = if self.prspy.in_flight {
                        "..."
                    } else if cooldown > 0.5 && !self.prspy.servers.is_empty() {
                        "WAIT"
                    } else {
                        "REFRESH"
                    };
                    let can_refresh =
                        !self.prspy.in_flight && (self.prspy.servers.is_empty() || cooldown <= 0.0);
                    if ui
                        .add_enabled(can_refresh, theme::action(refresh_label, vec2(62.0, 22.0)))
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
                    let top_id = select_top_english_server(&self.prspy.servers, self.prspy.include_coop)
                        .map(|s| s.id.clone());
                    let ranked: Vec<_> = rank_servers(&self.prspy.servers, self.prspy.include_coop)
                        .into_iter()
                        .cloned()
                        .collect();
                    if ranked.is_empty() {
                        ui.label(
                            RichText::new("No populated servers matched.")
                                .size(11.5)
                                .color(colours.muted),
                        );
                    } else {
                        ScrollArea::vertical()
                            .id_salt("prspy-servers")
                            .max_height(155.0)
                            .show(ui, |ui| {
                                for server in &ranked {
                                    let is_top = top_id.as_deref() == Some(server.id.as_str())
                                        && is_english_server(server);
                                    let has_pack = match_map_and_layer(
                                        server,
                                        &self.maps,
                                        &self.catalog,
                                        &self.dod,
                                    )
                                    .is_some();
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
                                    let color = if !has_pack {
                                        colours.muted
                                    } else if is_top {
                                        colours.friendly
                                    } else {
                                        colours.text
                                    };
                                    let label = RichText::new(row_text).monospace().size(11.0).color(color);
                                    if ui
                                        .add_enabled(
                                            has_pack,
                                            eframe::egui::Button::new(label)
                                                .frame(false)
                                                .truncate(),
                                        )
                                        .clicked()
                                    {
                                        chosen_server = Some(server.clone());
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
        let has_dods = active.is_some_and(pr_core::DodLayer::has_dods);
        let team1 = active.and_then(|l| l.team1.clone());
        let team2 = active.and_then(|l| l.team2.clone());
        let assets = active.map(|l| l.assets.clone());
        let colours = theme::palette(self.settings.dark);
        let mut picked = None;
        ui.add_space(3.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("LAYER")
                    .family(semibold_family())
                    .size(11.0)
                    .color(colours.muted),
            );
            ComboBox::from_id_salt("dod-layer")
                .selected_text(active_label)
                .width(172.0)
                .height(320.0)
                .show_ui(ui, |ui| {
                    for layer in layers {
                        let text = match (&layer.team1, &layer.team2) {
                            (Some(t1), Some(t2)) => format!(
                                "{}  ({} vs {})",
                                layer.label,
                                t1.to_ascii_uppercase(),
                                t2.to_ascii_uppercase()
                            ),
                            _ => layer.label.clone(),
                        };
                        if ui.selectable_label(layer.id == active_id, text).clicked() {
                            picked = Some(layer.id.clone());
                        }
                    }
                });
            if has_dods
                && ui
                    .add(theme::tile(self.settings.dod, "DOD", colours, vec2(42.0, 22.0)))
                    .on_hover_text("Toggle Dome of Death overlay (D)")
                    .clicked()
            {
                self.settings.dod = !self.settings.dod;
            }
        });
        if team1.is_some() || team2.is_some() {
            ui.horizontal_wrapped(|ui| {
                if let Some(t2) = &team2 {
                    let prefix = if self.settings.dod && has_dods {
                        "BLUE DOD: "
                    } else {
                        "BLUE: "
                    };
                    ui.label(
                        RichText::new(format!("{prefix}{}", t2.to_ascii_uppercase()))
                            .family(semibold_family())
                            .size(10.5)
                            .color(colours.friendly),
                    );
                }
                if let Some(t1) = &team1 {
                    let prefix = if self.settings.dod && has_dods {
                        "RED DOD: "
                    } else {
                        "RED: "
                    };
                    ui.label(
                        RichText::new(format!("{prefix}{}", t1.to_ascii_uppercase()))
                            .family(semibold_family())
                            .size(10.5)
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
                                .size(10.5)
                                .color(colours.text),
                        );
                    }
                });
            }
        }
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
        theme::section_header(ui, "BALLISTICS", colours);
        let current = self.weapon().clone();
        let mut category = current.category;
        ui.horizontal_wrapped(|ui| {
            for (value, label) in CATEGORIES {
                let upper = label.to_ascii_uppercase();
                let width = match value {
                    WeaponCategory::Grenadier => 66.0,
                    WeaponCategory::Vehicle => 52.0,
                    WeaponCategory::Mortar => 50.0,
                    WeaponCategory::Rocket => 48.0,
                    WeaponCategory::Atgm => 42.0,
                };
                if ui
                    .add(theme::tile(category == value, &upper, colours, vec2(width, 26.0)))
                    .clicked()
                {
                    category = value;
                }
            }
        });
        if category != current.category {
            self.choose_category(category);
            return;
        }
        self.weapon_list(ui, &current);
        ui.checkbox(&mut self.settings.all_factions, "All factions' weapons");
        if let WeaponAvailability::Unavailable { reason, .. } = self.active_weapon_availability() {
            ui.label(
                RichText::new(reason)
                    .family(semibold_family())
                    .size(11.0)
                    .color(colours.danger),
            );
        }
        let gravity = self.setup().base_gravity();
        if let Some((near, far)) = range_envelope(&current, gravity) {
            let specs = if current.is_guided() {
                let top_speed = current.max_speed.max(current.velocity);
                format!(
                    "MAX {top_speed:.0} M/S  |  RANGE {far:.0} M  |  TTL {:.0} S",
                    current.ttl_s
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
        self.weapon_options(ui, &current);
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
        let mut chosen = None;
        ComboBox::from_id_salt("weapon")
            .selected_text(current.name.as_str())
            .width(268.0)
            .height(360.0)
            .show_ui(ui, |ui| {
                for weapon in list {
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
                    let row = ui
                        .selectable_label(weapon.id == current.id, label)
                        .on_hover_text(factions.join("\n"));
                    if row.clicked() {
                        chosen = Some(weapon.id.clone());
                    }
                }
            });
        if let Some(id) = chosen {
            self.select_weapon(&id);
        }
    }

    fn weapon_options(&mut self, ui: &mut Ui, current: &WeaponProfile) {
        let colours = theme::palette(self.settings.dark);
        if current.arcs.len() > 1 {
            let mut arc = self.setup().arc;
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("ARC")
                        .family(semibold_family())
                        .size(11.0)
                        .color(colours.muted),
                );
                if ui
                    .add(theme::tile(arc == ArcMode::Low, "LOW", colours, vec2(52.0, 24.0)))
                    .clicked()
                {
                    arc = ArcMode::Low;
                }
                if ui
                    .add(theme::tile(arc == ArcMode::High, "HIGH", colours, vec2(52.0, 24.0)))
                    .clicked()
                {
                    arc = ArcMode::High;
                }
            });
            if arc != self.setup().arc {
                self.settings.arc = Some(arc);
            }
        }
        if current.category == WeaponCategory::Mortar {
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
    }

    fn positions(&mut self, ui: &mut Ui) {
        let Some(size) = self.map.as_ref().map(|m| m.info.size) else {
            return;
        };
        let colours = theme::palette(self.settings.dark);
        theme::section_header(ui, "COORDINATES", colours);
        ui.label(
            RichText::new("YOU  (SHOOTER)")
                .family(semibold_family())
                .size(11.5)
                .color(colours.friendly),
        );
        let shooter = self.mission.launcher;
        let text = &mut self.inputs.shooter_grid;
        match position_row(ui, "shooter", size, text, shooter) {
            Some(Ok(spot)) => {
                self.mission.launcher = Some(spot);
                self.message = None;
            }
            Some(Err(reason)) => self.message = Some(reason),
            None => {}
        }
        if let (Some(spot), Some(map)) = (self.mission.launcher, &self.map) {
            let ground = map.ground.elevation_at(spot.x, spot.y);
            ui.push_id("shooter-height", |ui| {
                height_row(ui, ground, &mut self.mission.launcher_offset_m, colours.muted);
            });
        }

        let number = self.mission.active + 1;
        ui.add_space(2.0);
        ui.label(
            RichText::new(format!("TARGET T{number}"))
                .family(semibold_family())
                .size(11.5)
                .color(colours.danger),
        );
        let target = self.mission.active_target().map(|t| t.at);
        let text = &mut self.inputs.target_grid;
        match position_row(ui, "target", size, text, target) {
            Some(Ok(spot)) => {
                self.mission.aim_at(spot);
                self.message = None;
            }
            Some(Err(reason)) => self.message = Some(reason),
            None => {}
        }
        if let (Some(target), Some(map)) = (self.mission.targets.get_mut(self.mission.active), &self.map)
        {
            let ground = map.ground.elevation_at(target.at.x, target.at.y);
            ui.push_id("target-height", |ui| {
                height_row(ui, ground, &mut target.offset_m, colours.muted);
            });
        }
        self.spotter_pad(ui, false);
        self.target_tags(ui, false);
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
        let h = if touch { 36.0 } else { 22.0 };
        let w = if touch { 68.0 } else { 58.0 };
        let colours = theme::palette(self.settings.dark);
        ui.add_space(4.0);
        theme::section_header(ui, "SPOTTER CORRECTION", colours);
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
        let h = if touch { 36.0 } else { 22.0 };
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
        ui.add_space(4.0);
        CollapsingHeader::new(
            RichText::new("NEAR OBSTACLE")
                .family(semibold_family())
                .size(11.0),
        )
        .default_open(self.inputs.obstacle_enabled)
        .show(ui, |ui| {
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
        ui.horizontal(|ui| {
            theme::section_header(ui, "FIRE MISSION", colours);
            if !self.mission.targets.is_empty()
                && ui.add(theme::action("CLEAR ALL", vec2(68.0, 22.0))).clicked()
            {
                self.mission.clear_targets();
            }
        });
        if self.mission.targets.is_empty() {
            ui.weak("Click map to designate target. Ctrl+click adds more.");
            return;
        }
        let weapon = self.weapon().clone();
        let (mut select, mut remove) = (None, None);
        for (index, target) in self.mission.targets.iter().enumerate() {
            let grid = self.grid_label(target.at);
            let line = summary(&target.code(index + 1), &grid, &weapon, shots.get(index));
            ui.horizontal(|ui| {
                let active = index == self.mission.active;
                if ui
                    .add(theme::mono_tile(active, line, 13.0, colours, vec2(220.0, 24.0)))
                    .clicked()
                {
                    select = Some(index);
                }
                if ui
                    .add(theme::action("×", vec2(22.0, 22.0)))
                    .on_hover_text("Remove (Delete)")
                    .clicked()
                {
                    remove = Some(index);
                }
            });
        }
        if let Some(index) = select {
            self.mission.active = index;
        }
        if let Some(index) = remove {
            self.mission.remove(index);
        }
        self.line_builder(ui);
    }

    fn line_builder(&mut self, ui: &mut Ui) {
        let count = self.mission.targets.len();
        if count < 2 {
            return;
        }
        let splash_m = self.weapon().splash_m;
        ui.horizontal_wrapped(|ui| {
            ui.add(DragValue::new(&mut self.inputs.line_rounds).range(2..=MAX_TARGETS));
            let label = format!("BARRAGE T1–T{count}");
            if ui
                .add(theme::action(&label, vec2(118.0, 24.0)))
                .on_hover_text("Evenly spaced rounds between T1 and last target")
                .clicked()
            {
                self.mission.line(self.inputs.line_rounds);
            }
            if ui
                .add(theme::action("AUTO SHEAF", vec2(84.0, 24.0)))
                .on_hover_text(format!("Space rounds by splash radius ({splash_m:.0} m)"))
                .clicked()
            {
                self.mission.line_by_spacing(splash_m);
            }
        });
    }

    fn options(&mut self, ui: &mut Ui) {
        CollapsingHeader::new(
            RichText::new("DISPLAY")
                .family(semibold_family())
                .size(11.5),
        )
        .show(ui, |ui| {
            ui.checkbox(&mut self.settings.dod, "Dome of Death zones (D)");
            ui.checkbox(&mut self.settings.grid_labels, "Viewport grid labels (L)");
            ui.checkbox(&mut self.settings.rings, "Range rings");
            ui.checkbox(&mut self.settings.dispersion, "Dispersion ellipse");
            ui.checkbox(&mut self.settings.profile, "Elevation profile (wide)");
            ui.checkbox(&mut self.settings.sight_preview, "Sight preview");
            ui.checkbox(
                &mut self.settings.auto_sync_prspy,
                "Auto-sync top [ENG] PRSPY server on launch",
            );
            ui.checkbox(&mut self.settings.dark, "Dark smoked-glass theme");
            ui.add(
                Slider::new(&mut self.settings.contour_opacity, 0.2..=1.0)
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
        #[cfg(all(not(target_arch = "wasm32"), not(target_os = "android")))]
        if ui
            .add(theme::action("COMPACT VIEW", vec2(114.0, 26.0)))
            .on_hover_text("Floating HUD over the game with numbers only")
            .clicked()
        {
            self.set_compact(ui.ctx(), true);
        }
        ui.weak(
            "Shift+click: shooter · Ctrl+click: add · Right-click: remove · \
             F fit · G grid · L labels · D dod · C contours · R reticle · 1-9/[ ] target · Ctrl+C copy",
        );
    }
}

fn mobile_height_row(
    ui: &mut Ui,
    ground_m: f64,
    offset_m: &mut f64,
    muted: eframe::egui::Color32,
) {
    const H: f32 = 40.0;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("GND {ground_m:.1} M +"))
                .monospace()
                .size(12.5)
                .color(muted),
        );
        ui.add(
            DragValue::new(offset_m)
                .range(-30.0..=150.0)
                .speed(0.5)
                .suffix(" m"),
        );
        if ui.add(theme::action("+FLOOR", vec2(62.0, H))).clicked() {
            *offset_m += FLOOR_M;
        }
        if ui.add(theme::action("-FLOOR", vec2(62.0, H))).clicked() {
            *offset_m -= FLOOR_M;
        }
    });
}
