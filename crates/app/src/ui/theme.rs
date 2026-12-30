//! Cores e estilo: petróleo e verdete de cobre oxidado, ação em ferrugem.

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, Response, RichText, Stroke, TextStyle,
    Ui, vec2,
};

pub const BG: Color32 = Color32::from_rgb(0x0f, 0x1f, 0x1f);
pub const CARD: Color32 = Color32::from_rgb(0x17, 0x2b, 0x2b);
pub const FIELD: Color32 = Color32::from_rgb(0x0b, 0x17, 0x17);
pub const RAISED: Color32 = Color32::from_rgb(0x22, 0x3b, 0x3a);
pub const HOVER: Color32 = Color32::from_rgb(0x2c, 0x4a, 0x48);
pub const TEXT: Color32 = Color32::from_rgb(0xe8, 0xf1, 0xed);
pub const MUTED: Color32 = Color32::from_rgb(0x9a, 0xb5, 0xae);
pub const RUST: Color32 = Color32::from_rgb(0xe8, 0x72, 0x45);
pub const ON_RUST: Color32 = Color32::from_rgb(0x23, 0x0e, 0x06);
pub const PATINA: Color32 = Color32::from_rgb(0x7f, 0xcf, 0xb2);
pub const WARN: Color32 = Color32::from_rgb(0xf0, 0xc0, 0x6a);

pub fn apply(ctx: &egui::Context, touch: bool) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        let base = if touch { 16.5 } else { 14.5 };
        let f = |size| FontId::new(size, FontFamily::Proportional);
        s.text_styles = [
            (TextStyle::Small, f(base - 2.0)),
            (TextStyle::Body, f(base)),
            (TextStyle::Button, f(base)),
            (TextStyle::Heading, f(base + 5.0)),
            (TextStyle::Monospace, FontId::monospace(base)),
        ]
        .into();
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = if touch {
            vec2(14.0, 10.0)
        } else {
            vec2(12.0, 7.0)
        };
        s.spacing.interact_size.y = if touch { 44.0 } else { 30.0 };
        let v = &mut s.visuals;
        v.override_text_color = Some(TEXT);
        v.panel_fill = BG;
        v.window_fill = CARD;
        v.extreme_bg_color = FIELD;
        v.window_stroke = Stroke::new(1.0, RAISED);
        v.window_corner_radius = CornerRadius::same(12);
        v.menu_corner_radius = CornerRadius::same(8);
        v.selection.bg_fill = RUST.gamma_multiply(0.45);
        v.selection.stroke = Stroke::new(1.0, TEXT);
        v.hyperlink_color = PATINA;
        let r = CornerRadius::same(7);
        for (w, fill) in [
            (&mut v.widgets.noninteractive, CARD),
            (&mut v.widgets.inactive, RAISED),
            (&mut v.widgets.hovered, HOVER),
            (&mut v.widgets.active, HOVER),
            (&mut v.widgets.open, HOVER),
        ] {
            w.bg_fill = fill;
            w.weak_bg_fill = fill;
            w.corner_radius = r;
            w.bg_stroke = Stroke::NONE;
            w.expansion = 0.0;
        }
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, RAISED);
        // Caixas de seleção usam só esta cor e sumiriam no cartão.
        v.widgets.inactive.bg_fill = HOVER;
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, PATINA.gamma_multiply(0.6));
    });
}

pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(CARD)
        .corner_radius(14)
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

pub fn primary(ui: &mut Ui, enabled: bool, text: &str) -> Response {
    let b = egui::Button::new(RichText::new(text).color(ON_RUST).strong()).fill(RUST);
    ui.add_enabled(enabled, b)
}

pub fn muted(text: impl Into<String>) -> RichText {
    RichText::new(text).color(MUTED)
}

/// Campo de texto alto o bastante para o dedo.
pub fn field<'a>(text: &'a mut String, hint: &str) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(text)
        .hint_text(RichText::new(hint).color(MUTED.gamma_multiply(0.8)))
        .margin(Margin::symmetric(12, 10))
        .desired_width(f32::INFINITY)
}
