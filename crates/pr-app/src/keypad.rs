//! Built-in BF5 touch Grid/Keypad picker (`A–M`, `1–13`, `KP 1–9`) so mobile
//! and tablet users can enter exact PR coordinates without an OS soft keyboard.

use eframe::egui::{vec2, Align, Layout, RichText, Ui};
use pr_core::{grid_to_xy, xy_to_grid, GridRef, GRID_COLUMNS};

use crate::app::CalcApp;
use crate::theme;

/// Which pin the built-in Grid/Keypad picker is editing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PickerTarget {
    Launcher,
    #[default]
    Target,
}

/// Active step inside the 3-step touch grid picker.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PickerStep {
    #[default]
    Column,
    Row,
    Keypad,
}

/// Pure state machine for the touch Grid/Keypad picker (testable headless).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct GridPicker {
    pub open: bool,
    pub target: PickerTarget,
    pub step: PickerStep,
    pub column: Option<char>,
    pub row: Option<u8>,
    pub keypad: Option<u8>,
    pub sub: Option<u8>,
    /// When true, tapping a numpad key fills the optional 2nd-level sub-keypad.
    pub editing_sub: bool,
}

impl GridPicker {
    pub fn open_for(&mut self, target: PickerTarget, current: Option<GridRef>) {
        self.open = true;
        self.target = target;
        self.step = PickerStep::Column;
        self.editing_sub = false;
        self.load(current);
    }

    pub fn load(&mut self, current: Option<GridRef>) {
        if let Some(grid) = current {
            self.column = Some(grid.column);
            self.row = Some(grid.row);
            self.keypad = Some(grid.keypad);
            self.sub = grid.sub;
        } else {
            self.column = None;
            self.row = None;
            self.keypad = None;
            self.sub = None;
        }
        self.editing_sub = false;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.editing_sub = false;
    }

    pub fn pick_column(&mut self, column: char) -> Option<GridRef> {
        let upper = column.to_ascii_uppercase();
        if GRID_COLUMNS.contains(&upper) {
            self.column = Some(upper);
            self.step = PickerStep::Row;
        }
        self.current_grid()
    }

    pub fn pick_row(&mut self, row: u8) -> Option<GridRef> {
        if (1..=13).contains(&row) {
            self.row = Some(row);
            self.step = PickerStep::Keypad;
            self.editing_sub = false;
        }
        self.current_grid()
    }

    pub fn pick_keypad(&mut self, key: u8) -> Option<GridRef> {
        if !(1..=9).contains(&key) {
            return None;
        }
        if self.editing_sub && self.keypad.is_some() {
            self.sub = Some(key);
            self.editing_sub = false;
        } else {
            self.keypad = Some(key);
            self.sub = None;
        }
        self.current_grid()
    }

    pub fn clear_sub(&mut self) -> Option<GridRef> {
        self.sub = None;
        self.editing_sub = false;
        self.current_grid()
    }

    pub fn current_grid(&self) -> Option<GridRef> {
        let mut grid = GridRef::new(self.column?, self.row?, self.keypad?).ok()?;
        grid.sub = self.sub.filter(|s| (1..=9).contains(s));
        Some(grid)
    }

    pub fn preview(&self) -> String {
        let col = self.column.map_or("_".to_owned(), |c| c.to_string());
        let row = self.row.map_or("_".to_owned(), |r| r.to_string());
        let kp = self.keypad.map_or("_".to_owned(), |k| k.to_string());
        match self.sub {
            Some(sub) => format!("{col}{row}-{kp}-{sub}"),
            None => format!("{col}{row}-{kp}"),
        }
    }

    /// Preferred vertical height (points) for the current picker step, derived from
    /// `TOUCH_H`, row counts, and whether the optional `SUB-KP` row is visible.
    pub(crate) fn preferred_height(&self) -> f32 {
        let grid_rows: f32 = match self.step {
            PickerStep::Column | PickerStep::Row => 3.0,
            PickerStep::Keypad => {
                if self.keypad.is_some() {
                    4.0
                } else {
                    3.0
                }
            }
        };
        // Header + step tabs + grid rows + vertical spacing.
        (2.0 + grid_rows) * TOUCH_H + (1.0 + grid_rows) * 4.0 + 16.0
    }
}

/// Real PR numpad layout: 7-8-9 on top, 1-2-3 on bottom.
const NUMPAD_ROWS: [[u8; 3]; 3] = [[7, 8, 9], [4, 5, 6], [1, 2, 3]];

const TOUCH_H: f32 = 44.0;

impl CalcApp {
    pub(crate) fn open_grid_picker(&mut self, target: PickerTarget) {
        let current = self.grid_for_picker(target);
        self.keypad.open_for(target, current);
        self.mobile_tab = Some(crate::app::MobileTab::Keypad);
    }

    fn grid_for_picker(&self, target: PickerTarget) -> Option<GridRef> {
        let size = self.map.as_ref()?.info.size;
        let spot = match target {
            PickerTarget::Launcher => self.mission.launcher?,
            PickerTarget::Target => self.mission.active_target()?.at,
        };
        xy_to_grid(spot.x, spot.y, size).ok()
    }

    fn apply_picker_grid(&mut self, grid: GridRef) {
        let Some(size) = self.map.as_ref().map(|m| m.info.size) else {
            return;
        };
        let Ok(spot) = grid_to_xy(grid, size) else {
            return;
        };
        match self.keypad.target {
            PickerTarget::Launcher => {
                self.mission.launcher = Some(spot);
                self.snapped = None;
            }
            PickerTarget::Target => self.mission.aim_at(spot),
        }
        self.message = None;
    }

    pub(crate) fn grid_picker_ui(&mut self, ui: &mut Ui) {
        let colours = theme::palette(self.settings.dark);
        let active_num = self.mission.active + 1;

        ui.horizontal(|ui| {
            let launcher_btn = theme::tile(
                self.keypad.target == PickerTarget::Launcher,
                "SHOOTER",
                colours,
                vec2(78.0, TOUCH_H),
            );
            if ui.add(launcher_btn).clicked() && self.keypad.target != PickerTarget::Launcher {
                let current = self.grid_for_picker(PickerTarget::Launcher);
                self.keypad.open_for(PickerTarget::Launcher, current);
            }
            let target_label = format!("TARGET T{active_num}");
            let target_btn = theme::tile(
                self.keypad.target == PickerTarget::Target,
                &target_label,
                colours,
                vec2(84.0, TOUCH_H),
            );
            if ui.add(target_btn).clicked() && self.keypad.target != PickerTarget::Target {
                let current = self.grid_for_picker(PickerTarget::Target);
                self.keypad.open_for(PickerTarget::Target, current);
            }

            let preview_color = match self.keypad.target {
                PickerTarget::Launcher => colours.friendly,
                PickerTarget::Target => colours.danger,
            };
            ui.label(
                RichText::new(self.keypad.preview())
                    .monospace()
                    .size(17.0)
                    .color(preview_color),
            );

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(theme::action("DONE", vec2(58.0, TOUCH_H))).clicked() {
                    self.close_grid_picker();
                }
            });
        });

        ui.add_space(4.0);

        let col_label = match self.keypad.column {
            Some(c) => format!("COL {c}"),
            None => "COL".to_owned(),
        };
        let row_label = match self.keypad.row {
            Some(r) => format!("ROW {r}"),
            None => "ROW".to_owned(),
        };
        let kp_label = match (self.keypad.keypad, self.keypad.sub) {
            (Some(k), Some(s)) => format!("KP {k}-{s}"),
            (Some(k), None) => format!("KP {k}"),
            _ => "KP".to_owned(),
        };
        let tab_w = ((ui.available_width() - 12.0) / 3.0).max(70.0);
        ui.horizontal(|ui| {
            if ui
                .add(theme::tile(
                    self.keypad.step == PickerStep::Column,
                    &col_label,
                    colours,
                    vec2(tab_w, TOUCH_H),
                ))
                .clicked()
            {
                self.keypad.step = PickerStep::Column;
            }
            if ui
                .add(theme::tile(
                    self.keypad.step == PickerStep::Row,
                    &row_label,
                    colours,
                    vec2(tab_w, TOUCH_H),
                ))
                .clicked()
            {
                self.keypad.step = PickerStep::Row;
            }
            if ui
                .add(theme::tile(
                    self.keypad.step == PickerStep::Keypad,
                    &kp_label,
                    colours,
                    vec2(tab_w, TOUCH_H),
                ))
                .clicked()
            {
                self.keypad.step = PickerStep::Keypad;
            }
        });

        ui.add_space(4.0);

        let mut applied = None;
        match self.keypad.step {
            PickerStep::Column => {
                let cell_w = ((ui.available_width() - 24.0) / 5.0).max(44.0);
                for chunk in GRID_COLUMNS.chunks(5) {
                    ui.horizontal(|ui| {
                        for &letter in chunk {
                            let selected = self.keypad.column == Some(letter);
                            let btn = theme::mono_tile(
                                selected,
                                letter.to_string(),
                                17.0,
                                colours,
                                vec2(cell_w, TOUCH_H),
                            );
                            if ui.add(btn).clicked() {
                                applied = self.keypad.pick_column(letter);
                            }
                        }
                    });
                }
            }
            PickerStep::Row => {
                let rows: Vec<u8> = (1..=13).collect();
                let cell_w = ((ui.available_width() - 24.0) / 5.0).max(44.0);
                for chunk in rows.chunks(5) {
                    ui.horizontal(|ui| {
                        for &number in chunk {
                            let selected = self.keypad.row == Some(number);
                            let btn = theme::mono_tile(
                                selected,
                                number.to_string(),
                                17.0,
                                colours,
                                vec2(cell_w, TOUCH_H),
                            );
                            if ui.add(btn).clicked() {
                                applied = self.keypad.pick_row(number);
                            }
                        }
                    });
                }
            }
            PickerStep::Keypad => {
                let cell_w = ((ui.available_width() - 12.0) / 3.0).max(64.0);
                for row in NUMPAD_ROWS {
                    ui.horizontal(|ui| {
                        for key in row {
                            let selected = if self.keypad.editing_sub {
                                self.keypad.sub == Some(key)
                            } else {
                                self.keypad.keypad == Some(key)
                            };
                            let btn = theme::mono_tile(
                                selected,
                                key.to_string(),
                                19.0,
                                colours,
                                vec2(cell_w, TOUCH_H),
                            );
                            if ui.add(btn).clicked() {
                                applied = self.keypad.pick_keypad(key);
                            }
                        }
                    });
                }
                if self.keypad.keypad.is_some() {
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        let sub_label = if self.keypad.editing_sub {
                            "TAP SUB-KP 1-9"
                        } else {
                            "SUB-KP"
                        };
                        if ui
                            .add(theme::tile(
                                self.keypad.editing_sub,
                                sub_label,
                                colours,
                                vec2(124.0, TOUCH_H),
                            ))
                            .clicked()
                        {
                            self.keypad.editing_sub = !self.keypad.editing_sub;
                        }
                        if self.keypad.sub.is_some()
                            && ui
                                .add(theme::action("CLEAR SUB", vec2(88.0, TOUCH_H)))
                                .clicked()
                        {
                            applied = self.keypad.clear_sub();
                        }
                    });
                }
            }
        }

        if let Some(grid) = applied {
            self.apply_picker_grid(grid);
        }
    }
}
