//! Barra de título própria, com as abas das sessões.

use eframe::egui::{
    self, Align, Color32, CursorIcon, Layout, Margin, RichText, Sense, Ui, ViewportCommand, pos2,
    vec2, viewport::ResizeDirection,
};

use super::{
    App,
    theme::{self, MUTED, RUST, TEXT},
};

const DESKTOP: bool = cfg!(not(target_os = "android"));
const HEIGHT: f32 = 34.0;

impl App {
    pub(super) fn title_bar(&mut self, ui: &mut Ui) {
        // No celular só há abas quando há sessões abertas.
        if !DESKTOP && self.sessions.is_empty() {
            return;
        }
        let ctx = ui.ctx().clone();
        egui::Panel::top("título")
            .exact_size(if DESKTOP { HEIGHT } else { 46.0 })
            .frame(
                egui::Frame::new()
                    .fill(theme::FIELD)
                    .inner_margin(Margin::ZERO),
            )
            .show_separator_line(false)
            .show(ui, |ui| {
                let bar = ui.max_rect();
                // Primeiro, para ficar por baixo dos botões.
                let drag = ui.interact(bar, egui::Id::unique("arrastar"), Sense::click_and_drag());
                if DESKTOP {
                    if drag.drag_started_by(egui::PointerButton::Primary) {
                        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                    }
                    if drag.double_clicked() {
                        toggle_max(&ctx);
                    }
                }
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.horizontal_centered(|ui| {
                    if DESKTOP {
                        ui.add_space(8.0);
                        logo(ui, 18.0);
                        ui.add_space(6.0);
                        if ui.available_width() > 560.0 {
                            ui.label(RichText::new("AnyRust").strong());
                        }
                        ui.add_space(12.0);
                    }
                    let buttons = if DESKTOP { 3.0 * 46.0 } else { 0.0 };
                    let room = ui.available_width() - buttons - 40.0;
                    let n = self.sessions.len() as f32 + 1.0;
                    let w = (room / n).clamp(44.0, 190.0);
                    if tab(ui, self.active.is_none(), "🖥", "Nova sessão", None, w).0 {
                        self.go_home();
                    }
                    let (mut open, mut close) = (None, None);
                    for (i, s) in self.sessions.iter().enumerate() {
                        let name = s.title();
                        let (a, b) = tab(
                            ui,
                            self.active == Some(i),
                            s.glyph(),
                            &name,
                            Some(s.color()),
                            w,
                        );
                        if a {
                            open = Some(i);
                        }
                        if b {
                            close = Some(i);
                        }
                    }
                    if let Some(i) = open {
                        self.open_tab(i);
                    }
                    if let Some(i) = close {
                        self.close_tab(i);
                    }
                    if !self.sessions.is_empty()
                        && theme::icon(ui, "➕", 13.0, "Nova sessão").clicked()
                    {
                        self.go_home();
                    }
                    if DESKTOP {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            window_buttons(ui);
                        });
                    }
                });
            });
    }
}

pub(super) fn logo(ui: &mut Ui, size: f32) {
    let (r, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let p = ui.painter();
    p.rect_stroke(
        r.shrink(1.5),
        3.0,
        egui::Stroke::new(1.8, RUST),
        egui::StrokeKind::Middle,
    );
    let at = |x: f32, y: f32| pos2(r.left() + x * size, r.top() + y * size);
    p.add(egui::Shape::convex_polygon(
        vec![
            at(0.42, 0.40),
            at(1.0, 0.66),
            at(0.72, 0.74),
            at(0.62, 1.02),
        ],
        RUST,
        egui::Stroke::new(1.2, theme::FIELD),
    ));
}

/// Devolve (escolhida, fechada).
fn tab(
    ui: &mut Ui,
    on: bool,
    glyph: &str,
    text: &str,
    dot: Option<Color32>,
    w: f32,
) -> (bool, bool) {
    let h = ui.available_height();
    let (r, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    let fill = match (on, resp.hovered()) {
        (true, _) => theme::BG,
        (_, true) => theme::CARD,
        _ => theme::FIELD,
    };
    let p = ui.painter();
    p.rect_filled(r, 0.0, fill);
    if on {
        let mut top = r;
        top.max.y = top.min.y + 2.0;
        p.rect_filled(top, 0.0, RUST);
    }
    let color = if on { TEXT } else { MUTED };
    let mut x = r.left() + 10.0;
    p.text(
        pos2(x, r.center().y),
        egui::Align2::LEFT_CENTER,
        glyph,
        egui::FontId::proportional(14.0),
        dot.unwrap_or(color),
    );
    x += 22.0;
    let closable = dot.is_some();
    let end = r.right() - if closable { 26.0 } else { 8.0 };
    if end > x {
        let mut job = egui::text::LayoutJob::simple_singleline(
            text.into(),
            egui::FontId::proportional(13.5),
            color,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(end - x);
        let g = ui.fonts_mut(|f| f.layout_job(job));
        ui.painter()
            .galley(pos2(x, r.center().y - g.size().y / 2.0), g, color);
    }
    let mut closed = closable && resp.middle_clicked();
    if closable {
        let c =
            egui::Rect::from_center_size(pos2(r.right() - 14.0, r.center().y), vec2(20.0, 20.0));
        let cr = ui.interact(c, resp.id.with("fechar"), Sense::click());
        if cr.hovered() {
            ui.painter().rect_filled(c, 3.0, theme::HOVER);
        }
        ui.painter().text(
            c.center(),
            egui::Align2::CENTER_CENTER,
            "✖",
            egui::FontId::proportional(11.0),
            color,
        );
        closed |= cr.clicked();
    }
    let resp = resp.on_hover_text(text);
    (resp.clicked() && !closed, closed)
}

fn toggle_max(ctx: &egui::Context) {
    let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    ctx.send_viewport_cmd(ViewportCommand::Maximized(!max));
}

fn window_buttons(ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    let mut button = |kind: u8, hover: Color32| {
        let (r, resp) = ui.allocate_exact_size(vec2(46.0, HEIGHT), Sense::click());
        if resp.hovered() {
            ui.painter().rect_filled(r, 0.0, hover);
        }
        let (c, p, s) = (r.center(), ui.painter(), egui::Stroke::new(1.0, TEXT));
        match kind {
            0 => {
                p.line_segment([c + vec2(-5.0, -5.0), c + vec2(5.0, 5.0)], s);
                p.line_segment([c + vec2(-5.0, 5.0), c + vec2(5.0, -5.0)], s);
            }
            1 => {
                let k = if max { 4.0 } else { 5.0 };
                let sq = egui::Rect::from_center_size(c, vec2(2.0 * k, 2.0 * k));
                p.rect_stroke(sq, 0.0, s, egui::StrokeKind::Middle);
                if max {
                    let q = sq.translate(vec2(2.5, -2.5));
                    p.line_segment([q.left_top(), q.right_top()], s);
                    p.line_segment([q.right_top(), q.right_bottom()], s);
                }
            }
            _ => {
                p.line_segment([c - vec2(5.0, 0.0), c + vec2(5.0, 0.0)], s);
            }
        }
        resp.clicked()
    };
    if button(0, Color32::from_rgb(0xc4, 0x2b, 0x1c)) {
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }
    if button(1, theme::RAISED) {
        toggle_max(&ctx);
    }
    if button(2, theme::RAISED) {
        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
    }
}

/// Sem a moldura do sistema, as bordas de redimensionar são por nossa conta.
/// Devolve `true` quando o mouse está numa borda.
pub(super) fn resize_edges(ctx: &egui::Context) -> bool {
    if !DESKTOP {
        return false;
    }
    let (fixed, pos, pressed) = ctx.input(|i| {
        let v = i.viewport();
        (
            v.maximized.unwrap_or(false) || v.fullscreen.unwrap_or(false),
            i.pointer.latest_pos(),
            i.pointer.primary_pressed(),
        )
    });
    let (false, Some(p)) = (fixed, pos) else {
        return false;
    };
    let r = ctx.viewport_rect();
    let b = 5.0;
    let (w, e) = (p.x < r.left() + b, p.x > r.right() - b);
    let (n, s) = (p.y < r.top() + b, p.y > r.bottom() - b);
    let (dir, cursor) = match (n, s, w, e) {
        (true, _, true, _) => (ResizeDirection::NorthWest, CursorIcon::ResizeNorthWest),
        (true, _, _, true) => (ResizeDirection::NorthEast, CursorIcon::ResizeNorthEast),
        (_, true, true, _) => (ResizeDirection::SouthWest, CursorIcon::ResizeSouthWest),
        (_, true, _, true) => (ResizeDirection::SouthEast, CursorIcon::ResizeSouthEast),
        (true, ..) => (ResizeDirection::North, CursorIcon::ResizeNorth),
        (_, true, ..) => (ResizeDirection::South, CursorIcon::ResizeSouth),
        (_, _, true, _) => (ResizeDirection::West, CursorIcon::ResizeWest),
        (_, _, _, true) => (ResizeDirection::East, CursorIcon::ResizeEast),
        _ => return false,
    };
    ctx.set_cursor_icon(cursor);
    if pressed {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
    }
    true
}
