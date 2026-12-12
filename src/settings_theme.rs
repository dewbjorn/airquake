use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle, Theme, Vec2};

// taken from the app icon: its navy body and the sky blue of its terminal window
pub const ACCENT: Color32 = Color32::from_rgb(0x7c, 0xc8, 0xf5);
pub const ON_ACCENT: Color32 = Color32::from_rgb(0x0d, 0x14, 0x24);
pub const BACKGROUND: Color32 = Color32::from_rgb(0x14, 0x1a, 0x2b);
pub const SIDEBAR: Color32 = Color32::from_rgb(0x0f, 0x14, 0x24);
pub const CARD: Color32 = Color32::from_rgb(0x1b, 0x23, 0x38);
pub const BORDER: Color32 = Color32::from_rgb(0x2c, 0x37, 0x52);
pub const TEXT: Color32 = Color32::from_rgb(0xe6, 0xeb, 0xf5);
pub const MUTED: Color32 = Color32::from_rgb(0x8a, 0x96, 0xb0);
pub const SELECTED: Color32 = Color32::from_rgb(0x22, 0x3a, 0x57);
pub const ERROR: Color32 = Color32::from_rgb(0xff, 0x6b, 0x6b);
pub const WARN: Color32 = Color32::from_rgb(0xf0, 0xb8, 0x60);

const INPUT: Color32 = Color32::from_rgb(0x0e, 0x13, 0x22);
const BUTTON: Color32 = Color32::from_rgb(0x25, 0x30, 0x49);
const BUTTON_HOVER: Color32 = Color32::from_rgb(0x2e, 0x3b, 0x5a);
const BUTTON_ACTIVE: Color32 = Color32::from_rgb(0x36, 0x45, 0x6a);

pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(Theme::Dark);
    ctx.style_mut_of(Theme::Dark, |style| {
        style.text_styles = [
            (TextStyle::Heading, FontId::new(20.0, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(14.0, FontFamily::Proportional)),
            (TextStyle::Small, FontId::new(11.5, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(13.5, FontFamily::Monospace)),
        ]
        .into();

        let spacing = &mut style.spacing;
        spacing.item_spacing = Vec2::new(10.0, 8.0);
        spacing.button_padding = Vec2::new(12.0, 5.0);
        spacing.interact_size.y = 24.0;
        spacing.slider_width = 220.0;
        spacing.combo_width = 260.0;
        spacing.text_edit_width = 320.0;

        let v = &mut style.visuals;
        v.dark_mode = true;
        v.override_text_color = Some(TEXT);
        v.panel_fill = BACKGROUND;
        v.window_fill = CARD;
        v.window_stroke = Stroke::new(1.0, BORDER);
        v.window_corner_radius = CornerRadius::same(8);
        v.menu_corner_radius = CornerRadius::same(6);
        v.extreme_bg_color = INPUT;
        v.faint_bg_color = CARD;
        v.error_fg_color = ERROR;
        v.warn_fg_color = WARN;
        v.hyperlink_color = ACCENT;
        v.slider_trailing_fill = true;
        v.selection.bg_fill = SELECTED;
        v.selection.stroke = Stroke::new(1.0, ACCENT);

        let radius = CornerRadius::same(4);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = BACKGROUND;
        w.noninteractive.weak_bg_fill = BACKGROUND;
        w.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
        w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        w.noninteractive.corner_radius = radius;
        for (state, fill) in [(&mut w.inactive, BUTTON), (&mut w.hovered, BUTTON_HOVER), (&mut w.active, BUTTON_ACTIVE), (&mut w.open, BUTTON_HOVER)] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.corner_radius = radius;
            state.expansion = 0.0;
        }
        w.inactive.bg_stroke = Stroke::new(1.0, BORDER);
        w.inactive.fg_stroke = Stroke::new(1.0, TEXT);
        w.hovered.bg_stroke = Stroke::new(1.0, BORDER);
        w.hovered.fg_stroke = Stroke::new(1.5, TEXT);
        w.active.bg_stroke = Stroke::new(1.0, ACCENT);
        w.active.fg_stroke = Stroke::new(1.5, TEXT);
        w.open.bg_stroke = Stroke::new(1.0, BORDER);
        w.open.fg_stroke = Stroke::new(1.0, TEXT);
    });
}

/// A rounded panel that groups related settings under a small title.
pub fn card<R>(ui: &mut egui::Ui, title: &str, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new(title.to_uppercase()).size(11.5).strong().color(ACCENT));
            ui.add_space(2.0);
            add_contents(ui)
        })
        .inner
}

pub fn hint(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).small().color(MUTED));
}

// one size for buttons that replace each other, like Record and Cancel, so the form does not move
pub const BUTTON_SIZE: Vec2 = Vec2::new(88.0, 26.0);

pub fn primary_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(text.to_string()).strong().color(ON_ACCENT)).fill(ACCENT).min_size(BUTTON_SIZE)
}

pub fn secondary_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(text.to_string()).min_size(BUTTON_SIZE)
}

/// One option of a row of buttons that picks one value. Drawn as a plain button, because egui
/// draws a selected selectable a pixel larger on each side, which makes the row jump.
pub fn segment(text: &str, selected: bool) -> egui::Button<'static> {
    let button = egui::Button::new(text.to_string()).min_size(Vec2::new(72.0, 26.0));
    if selected {
        button.fill(SELECTED).stroke(Stroke::new(1.0, ACCENT))
    } else {
        button
    }
}
