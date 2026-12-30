//! Cores e estilo: cinza neutro escuro, destaque em ferrugem.

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, Response, RichText, Stroke, TextStyle,
    Ui, vec2,
};

pub const BG: Color32 = Color32::from_rgb(0x1c, 0x1c, 0x1c);
pub const CARD: Color32 = Color32::from_rgb(0x28, 0x28, 0x28);
pub const FIELD: Color32 = Color32::from_rgb(0x12, 0x12, 0x12);
pub const RAISED: Color32 = Color32::from_rgb(0x36, 0x36, 0x36);
pub const HOVER: Color32 = Color32::from_rgb(0x46, 0x46, 0x46);
pub const TEXT: Color32 = Color32::from_rgb(0xf2, 0xf2, 0xf2);
pub const MUTED: Color32 = Color32::from_rgb(0xa8, 0xa8, 0xa8);
pub const RUST: Color32 = Color32::from_rgb(0xf0, 0x6a, 0x35);
pub const ON_RUST: Color32 = Color32::from_rgb(0x1f, 0x0b, 0x02);
pub const PATINA: Color32 = Color32::from_rgb(0x4c, 0xc3, 0x8a);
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
        // Títulos e textos não viram seleção ao arrastar o dedo.
        s.interaction.selectable_labels = false;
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
        v.window_corner_radius = CornerRadius::same(6);
        v.menu_corner_radius = CornerRadius::same(4);
        v.selection.bg_fill = RUST.gamma_multiply(0.45);
        v.selection.stroke = Stroke::new(1.0, TEXT);
        v.hyperlink_color = PATINA;
        let r = CornerRadius::same(4);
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
        v.widgets.inactive.fg_stroke = Stroke::new(1.6, TEXT);
        v.widgets.hovered.fg_stroke = Stroke::new(1.6, TEXT);
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, PATINA.gamma_multiply(0.6));
    });
}

pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(CARD)
        .corner_radius(4)
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// Moldura das janelas por cima da tela.
pub fn modal() -> egui::Frame {
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, HOVER))
        .corner_radius(6)
        .inner_margin(Margin::same(20))
}

/// Limita a janela ao que cabe na tela, com uma folga nas laterais.
pub fn modal_width(ui: &mut Ui, max: f32) {
    let screen = ui.ctx().content_rect().width();
    ui.set_max_width(max.min(screen - 64.0));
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

/// Botão só com ícone, sem fundo até o mouse passar.
pub fn icon(ui: &mut Ui, glyph: &str, size: f32, hint: &str) -> Response {
    let b = egui::Button::new(RichText::new(glyph).size(size)).frame_when_inactive(false);
    ui.add(b).on_hover_text(hint)
}

/// Retângulo com degradê na diagonal.
pub fn gradient(p: &egui::Painter, r: egui::Rect, from: Color32, to: Color32) {
    let mid = from.lerp_to_gamma(to, 0.5);
    let mut m = egui::Mesh::default();
    for (pos, c) in [
        (r.left_top(), from),
        (r.right_top(), mid),
        (r.right_bottom(), to),
        (r.left_bottom(), mid),
    ] {
        m.colored_vertex(pos, c);
    }
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(egui::Shape::mesh(m));
}
