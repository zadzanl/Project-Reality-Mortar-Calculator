//! Battlefield V (BF5) Deploy-Map design system:
//! cold smoked glass, strictly 0px corners, 1px crisp hairlines, geometric
//! Jost + Barlow Semi Condensed typography, monochrome white-on-black active
//! inversion, and strict semantic accents (Friendly Blue / Enemy Crimson).

use std::hash::Hash;
use std::sync::Arc;

use eframe::egui::collapsing_header::CollapsingState;
use eframe::egui::{
    pos2, vec2, Button, Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily,
    FontId, Frame, Margin, Response, RichText, Role, Sense, Shadow, Shape, Stroke, StrokeKind,
    TextStyle, Theme, Ui, Vec2, Visuals, WidgetInfo,
};

const JOST_REGULAR: &[u8] = include_bytes!("../assets/fonts/Jost-Regular.ttf");
const JOST_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Jost-SemiBold.ttf");
const BARLOW_NUM: &[u8] = include_bytes!("../assets/fonts/BarlowSemiCondensed-SemiBold.ttf");

/// Custom font family for uppercase BF5 headers, tabs, and inverted tiles.
pub fn semibold_family() -> FontFamily {
    FontFamily::Name("semibold".into())
}

#[derive(Clone, Copy)]
pub struct Palette {
    /// Deep canvas backdrop.
    pub background: Color32,
    /// Smoked-glass panel fill.
    pub panel: Color32,
    /// 100% opaque dropdown / popup backdrop (zero bleed-through).
    pub popup_bg: Color32,
    /// Crisp 1px popup border stroke (`#3A434E` on dark).
    pub popup_border: Color32,
    /// Recessed profile / well fill.
    pub inset: Color32,
    /// Idle control tile fill.
    pub idle_fill: Color32,
    /// Crisp 1px panel/section hairline.
    pub hairline: Color32,
    /// Idle control border stroke.
    pub border: Color32,
    /// Stark inverted active/hover tile fill.
    pub inverted_bg: Color32,
    /// Stark inverted active/hover text color.
    pub inverted_fg: Color32,
    /// Primary text and stark hero firing numbers.
    pub text: Color32,
    /// Uppercase cool-grey secondary labels.
    pub muted: Color32,
    /// Shooter / friendly telemetry ONLY (`#4DB8FF`).
    pub friendly: Color32,
    /// Target / danger / dispersion / `BLOCKED` ink & strokes (`#E84545` on dark).
    pub danger: Color32,
    /// Solid WCAG AA fill for danger banners/badges (`#C92A2A`, 5.08:1 with `on_danger`).
    pub danger_bg: Color32,
    /// High-contrast light foreground placed on top of `danger_bg` fills.
    pub on_danger: Color32,
    /// Trajectory vector and crisp map reticles.
    pub vector: Color32,
}

/// Primary BF5 Deploy-Map dark smoked-glass palette.
pub const DARK: Palette = Palette {
    background: Color32::from_rgb(0x08, 0x0B, 0x0E),
    panel: Color32::from_rgba_premultiplied(10, 14, 18, 232),
    popup_bg: Color32::from_rgb(0x08, 0x0B, 0x0E),
    popup_border: Color32::from_rgb(0x3A, 0x43, 0x4E),
    inset: Color32::from_rgb(0x06, 0x08, 0x0C),
    idle_fill: Color32::from_rgba_premultiplied(13, 13, 13, 13),
    hairline: Color32::from_rgba_premultiplied(20, 20, 20, 20),
    border: Color32::from_rgba_premultiplied(31, 31, 31, 31),
    inverted_bg: Color32::from_rgb(0xF5, 0xF7, 0xFA),
    inverted_fg: Color32::from_rgb(0x0A, 0x0D, 0x11),
    text: Color32::from_rgb(0xF5, 0xF7, 0xFA),
    muted: Color32::from_rgb(0x8A, 0x96, 0xA3),
    friendly: Color32::from_rgb(0x4D, 0xB8, 0xFF),
    danger: Color32::from_rgb(0xE8, 0x45, 0x45),
    danger_bg: Color32::from_rgb(0xC9, 0x2A, 0x2A),
    on_danger: Color32::from_rgb(0xF5, 0xF7, 0xFA),
    vector: Color32::from_rgba_premultiplied(208, 210, 213, 217),
};

/// Crisp Swiss-blueprint light counterpart (monochrome black-on-white inversion).
pub const LIGHT: Palette = Palette {
    background: Color32::from_rgb(0xEA, 0xEE, 0xF2),
    panel: Color32::from_rgb(0xF7, 0xF9, 0xFB),
    popup_bg: Color32::from_rgb(0xF7, 0xF9, 0xFB),
    popup_border: Color32::from_rgb(0x8A, 0x96, 0xA3),
    inset: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    idle_fill: Color32::from_black_alpha(13),
    hairline: Color32::from_black_alpha(38),
    border: Color32::from_black_alpha(52),
    inverted_bg: Color32::from_rgb(0x0A, 0x0D, 0x11),
    inverted_fg: Color32::from_rgb(0xF5, 0xF7, 0xFA),
    text: Color32::from_rgb(0x0A, 0x0D, 0x11),
    muted: Color32::from_rgb(0x52, 0x5E, 0x6B),
    friendly: Color32::from_rgb(0x00, 0x72, 0xC6),
    danger: Color32::from_rgb(0xC9, 0x2A, 0x2A),
    danger_bg: Color32::from_rgb(0xC9, 0x2A, 0x2A),
    on_danger: Color32::from_rgb(0xF5, 0xF7, 0xFA),
    vector: Color32::from_rgba_premultiplied(9, 11, 15, 217),
};

pub fn palette(dark: bool) -> &'static Palette {
    if dark {
        &DARK
    } else {
        &LIGHT
    }
}

fn install_fonts(context: &Context) {
    let mut fonts = FontDefinitions::empty();
    fonts
        .font_data
        .insert("jost_regular".to_owned(), Arc::new(FontData::from_static(JOST_REGULAR)));
    fonts
        .font_data
        .insert("jost_semibold".to_owned(), Arc::new(FontData::from_static(JOST_SEMIBOLD)));
    fonts
        .font_data
        .insert("barlow_num".to_owned(), Arc::new(FontData::from_static(BARLOW_NUM)));

    fonts.families.insert(
        FontFamily::Proportional,
        vec!["jost_regular".to_owned(), "jost_semibold".to_owned()],
    );
    fonts.families.insert(
        FontFamily::Monospace,
        vec!["barlow_num".to_owned(), "jost_semibold".to_owned()],
    );
    fonts.families.insert(
        semibold_family(),
        vec!["jost_semibold".to_owned(), "barlow_num".to_owned()],
    );
    context.set_fonts(fonts);
}

fn visuals(colours: &Palette, mut base: Visuals) -> Visuals {
    base.panel_fill = colours.panel;
    // Popups, dropdown menus, and tooltips use a 100% opaque fill + crisp 1px border
    // so underlying controls never bleed through.
    base.window_fill = colours.popup_bg;
    base.extreme_bg_color = colours.inset;
    base.faint_bg_color = colours.idle_fill;
    // Leave `override_text_color` unset so active/hovered tiles invert text cleanly to near-black.
    base.override_text_color = None;

    // Strictly 0px Swiss-military corners and flat hairline borders everywhere.
    base.window_corner_radius = CornerRadius::ZERO;
    base.menu_corner_radius = CornerRadius::ZERO;
    base.window_stroke = Stroke::new(1.0, colours.popup_border);
    base.window_shadow = Shadow::NONE;
    base.popup_shadow = Shadow::NONE;

    // Signature BF5 stark white fill + near-black text for active/selected states.
    base.selection.bg_fill = colours.inverted_bg;
    base.selection.stroke = Stroke::new(1.0, colours.inverted_fg);

    let w = &mut base.widgets;
    w.noninteractive.corner_radius = CornerRadius::ZERO;
    w.noninteractive.bg_fill = colours.panel;
    w.noninteractive.weak_bg_fill = colours.panel;
    w.noninteractive.bg_stroke = Stroke::new(1.0, colours.hairline);
    w.noninteractive.fg_stroke = Stroke::new(1.0, colours.text);

    w.inactive.corner_radius = CornerRadius::ZERO;
    w.inactive.bg_fill = colours.idle_fill;
    w.inactive.weak_bg_fill = colours.idle_fill;
    w.inactive.bg_stroke = Stroke::new(1.0, colours.border);
    w.inactive.fg_stroke = Stroke::new(1.0, colours.text);

    w.hovered.corner_radius = CornerRadius::ZERO;
    w.hovered.bg_fill = colours.inverted_bg;
    w.hovered.weak_bg_fill = colours.inverted_bg;
    w.hovered.bg_stroke = Stroke::new(1.0, colours.inverted_bg);
    w.hovered.fg_stroke = Stroke::new(1.0, colours.inverted_fg);
    w.hovered.expansion = 0.0;

    w.active.corner_radius = CornerRadius::ZERO;
    w.active.bg_fill = colours.inverted_bg;
    w.active.weak_bg_fill = colours.inverted_bg;
    w.active.bg_stroke = Stroke::new(1.0, colours.inverted_bg);
    w.active.fg_stroke = Stroke::new(1.0, colours.inverted_fg);
    w.active.expansion = 0.0;

    w.open.corner_radius = CornerRadius::ZERO;
    w.open.bg_fill = colours.inverted_bg;
    w.open.weak_bg_fill = colours.inverted_bg;
    w.open.bg_stroke = Stroke::new(1.0, colours.inverted_bg);
    w.open.fg_stroke = Stroke::new(1.0, colours.inverted_fg);

    base
}

/// Install custom SIL-OFL BF5 fonts and both themes once.
pub fn install(context: &Context) {
    install_fonts(context);
    context.set_visuals_of(Theme::Dark, visuals(&DARK, Visuals::dark()));
    context.set_visuals_of(Theme::Light, visuals(&LIGHT, Visuals::light()));
    context.all_styles_mut(|style| {
        style.spacing.item_spacing = vec2(8.0, 4.0);
        style.spacing.button_padding = vec2(8.0, 4.0);
        style.spacing.combo_height = 360.0;
        // Disable soft edge-fade gradients inside scroll areas so BF5 tiles stay razor-flat.
        style.spacing.scroll.fade.strength = 0.0;
        style
            .text_styles
            .insert(TextStyle::Small, FontId::proportional(11.0));
        style
            .text_styles
            .insert(TextStyle::Body, FontId::proportional(14.0));
        style
            .text_styles
            .insert(TextStyle::Button, FontId::new(12.0, semibold_family()));
        style
            .text_styles
            .insert(TextStyle::Monospace, FontId::monospace(14.0));
        style
            .text_styles
            .insert(TextStyle::Heading, FontId::new(14.0, semibold_family()));
    });
}

/// Sharp 0px BF5 selectable tile: smoked glass + 1px hairline when idle,
/// stark white fill + near-black uppercase semibold text when active/hovered.
pub fn tile(selected: bool, label: &str, colours: &Palette, min_size: Vec2) -> Button<'static> {
    if selected {
        let text = RichText::new(label.to_owned())
            .family(semibold_family())
            .size(12.0)
            .color(colours.inverted_fg);
        Button::new(text)
            .fill(colours.inverted_bg)
            .stroke(Stroke::new(1.0, colours.inverted_bg))
            .min_size(min_size)
    } else {
        let text = RichText::new(label.to_owned())
            .family(semibold_family())
            .size(12.0);
        Button::new(text).min_size(min_size)
    }
}

/// Sharp 0px BF5 monospace selectable cell (target list rows & keypad grid).
pub fn mono_tile(
    selected: bool,
    label: String,
    size: f32,
    colours: &Palette,
    min_size: Vec2,
) -> Button<'static> {
    if selected {
        let text = RichText::new(label)
            .monospace()
            .size(size)
            .color(colours.inverted_fg);
        Button::new(text)
            .fill(colours.inverted_bg)
            .stroke(Stroke::new(1.0, colours.inverted_bg))
            .min_size(min_size)
    } else {
        let text = RichText::new(label).monospace().size(size);
        Button::new(text).min_size(min_size)
    }
}

/// Sharp 0px BF5 action button (uppercase semibold, white-invert on hover).
pub fn action(label: &str, min_size: Vec2) -> Button<'static> {
    let text = RichText::new(label.to_owned())
        .family(semibold_family())
        .size(12.0);
    Button::new(text).min_size(min_size)
}

/// Independent boolean layer toggle tile: reserves full white inversion strictly
/// for mutually exclusive selections, marking active flags with a 2px bottom bar.
pub fn toggle_tile(
    ui: &mut Ui,
    active: bool,
    label: &str,
    colours: &Palette,
    min_size: Vec2,
) -> Response {
    let font = FontId::new(12.0, semibold_family());
    // Pass PLACEHOLDER so `painter.galley(..., fg)` applies dynamic hover/inactive colors
    // instead of ignoring `fg` behind a baked-in text color.
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, Color32::PLACEHOLDER);
    let size = vec2(min_size.x.max(galley.size().x + 16.0), min_size.y);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(Role::Button, ui.is_enabled(), active, label)
    });
    if ui.is_rect_visible(rect) {
        let hovered = response.hovered() || response.is_pointer_button_down_on();
        let (fill, stroke, fg) = if hovered {
            (
                colours.inverted_bg,
                Stroke::new(1.0, colours.inverted_bg),
                colours.inverted_fg,
            )
        } else if active {
            (
                colours.idle_fill,
                Stroke::new(1.0, colours.border),
                colours.text,
            )
        } else {
            (
                colours.idle_fill,
                Stroke::new(1.0, colours.hairline),
                colours.muted,
            )
        };
        let painter = ui.painter();
        painter.rect(rect, CornerRadius::ZERO, fill, stroke, StrokeKind::Inside);
        if active && !hovered {
            let bar = eframe::egui::Rect::from_min_max(
                pos2(rect.left() + 1.0, rect.bottom() - 2.0),
                pos2(rect.right() - 1.0, rect.bottom()),
            );
            painter.rect_filled(bar, CornerRadius::ZERO, colours.inverted_bg);
        }
        let text_pos = rect.center() - galley.size() * 0.5;
        painter.galley(text_pos, galley, fg);
    }
    response
}

/// Sharp 0px bordered keycap badge for shortcut popovers.
pub fn keycap(ui: &mut Ui, key: &str, colours: &Palette) {
    Frame::NONE
        .fill(colours.inset)
        .stroke(Stroke::new(1.0, colours.border))
        .inner_margin(Margin::symmetric(4, 1))
        .corner_radius(CornerRadius::ZERO)
        .show(ui, |ui| {
            ui.label(
                RichText::new(key)
                    .monospace()
                    .size(10.0)
                    .color(colours.text),
            );
        });
}

/// Tracked uppercase section label + crisp 1px right-extending horizontal hairline.
pub fn section_header(ui: &mut Ui, title: &str, colours: &Palette) {
    let available = ui.available_width();
    let line_right = ui.cursor().left() + available;
    let resp = ui.label(
        RichText::new(title)
            .family(semibold_family())
            .size(11.0)
            .color(colours.muted),
    );
    let line_left = resp.rect.right() + 8.0;
    if line_right > line_left {
        let y = resp.rect.center().y;
        ui.painter()
            .hline(line_left..=line_right, y, Stroke::new(1.0, colours.hairline));
    }
}

/// BF5 collapsible section header with crisp 1px right-extending hairline and
/// hover-safe foreground contrast (avoiding egui's default CollapsingHeader
/// dark-on-dark hover inversion when `hovered.fg_stroke` is inverted).
pub fn collapsing_section(
    ui: &mut Ui,
    id_salt: impl Hash + std::fmt::Debug,
    title: &str,
    default_open: bool,
    colours: &Palette,
    add_body: impl FnOnce(&mut Ui),
) {
    let id = ui.make_persistent_id(id_salt);
    let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, default_open);
    let narrow = ui.ctx().content_rect().width() < 720.0;
    let row_h = if narrow { 32.0 } else { 22.0 };
    let width = ui.available_width().max(64.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, row_h), Sense::click());
    if response.clicked() {
        state.toggle(ui);
    }
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), title));

    if ui.is_rect_visible(rect) {
        let open = state.is_open();
        let hovered = response.hovered() || response.is_pointer_button_down_on();
        let painter = ui.painter();
        if hovered {
            painter.rect_filled(rect, CornerRadius::ZERO, colours.border);
        }
        let fg = if open || hovered {
            colours.text
        } else {
            colours.muted
        };

        // Crisp vector disclosure triangle (no font-glyph dependency).
        let cx = rect.left() + 6.0;
        let cy = rect.center().y;
        let r = 3.5;
        let tri = if open {
            vec![
                pos2(cx - r, cy - r * 0.6),
                pos2(cx + r, cy - r * 0.6),
                pos2(cx, cy + r * 0.8),
            ]
        } else {
            vec![
                pos2(cx - r * 0.6, cy - r),
                pos2(cx + r * 0.8, cy),
                pos2(cx - r * 0.6, cy + r),
            ]
        };
        painter.add(Shape::convex_polygon(tri, fg, Stroke::NONE));

        let text_left = rect.left() + 16.0;
        let max_text_w = (rect.right() - text_left - 4.0).max(20.0);
        let font = FontId::new(11.0, semibold_family());
        let galley = painter.layout(title.to_owned(), font, Color32::PLACEHOLDER, max_text_w);
        let text_pos = pos2(text_left, rect.center().y - galley.size().y * 0.5);
        let text_right = text_left + galley.size().x;
        painter.galley(text_pos, galley, fg);

        let line_left = text_right + 8.0;
        let line_right = rect.right();
        if line_right > line_left && !hovered {
            painter.hline(
                line_left..=line_right,
                cy,
                Stroke::new(1.0, colours.hairline),
            );
        }
    }

    state.show_body_indented(&response, ui, |ui| {
        ui.add_space(2.0);
        add_body(ui);
    });
}
