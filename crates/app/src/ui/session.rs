//! Tela da sessão: a imagem remota ocupa tudo, com uma barra por cima.

use std::time::Instant;

use anyrust_core::{
    gestures::{self, Action, Gestures, Mode, v2},
    protocol::{Button, HostInfo, Input, Key, Nav, Platform, Quality},
    viewer::{Phase, Viewer},
};
use eframe::egui::{
    self, Align, Align2, Color32, ColorImage, Event, Layout, Margin, MouseWheelUnit, Pos2,
    Rect, RichText, Sense, Stroke, TextureHandle, TextureOptions, TouchPhase, Ui, pos2, vec2,
};

use super::{
    keys::Keys,
    theme::{self, MUTED, PATINA, RUST, TEXT, WARN},
};
use crate::shell::{Shell, Typed};

pub struct SessionView {
    pub viewer: Viewer,
    pub target: String,
    pub password: String,
    texture: Option<TextureHandle>,
    size: egui::Vec2,
    gestures: Gestures,
    mode_chosen: bool,
    direct_touch: bool,
    keys: Keys,
    keyboard: bool,
    more_keys: bool,
    touched: bool,
    bar: bool,
    focused: bool,
    was_dragging: bool,
    pub remembered: bool,
}

#[derive(PartialEq)]
pub enum Outcome {
    Stay,
    Leave,
    Retry,
}

impl SessionView {
    pub fn new(viewer: Viewer, target: String, password: String, direct_touch: bool) -> Self {
        Self {
            viewer,
            target,
            password,
            texture: None,
            size: vec2(16.0, 9.0),
            gestures: Gestures::new(Mode::Trackpad, Instant::now()),
            mode_chosen: false,
            direct_touch,
            keys: Keys::default(),
            keyboard: false,
            more_keys: false,
            // A variável serve para ver a tela do celular num computador.
            touched: cfg!(target_os = "android") || std::env::var_os("ANYRUST_TOUCH").is_some(),
            bar: true,
            focused: true,
            was_dragging: false,
            remembered: false,
        }
    }

    pub fn direct_touch(&self) -> bool {
        self.direct_touch
    }

    fn send(&self, v: Vec<Input>) {
        for i in v {
            self.viewer.input(i);
        }
    }

    pub fn show(&mut self, ui: &mut Ui, shell: &dyn Shell) -> Outcome {
        let ctx = ui.ctx().clone();
        // Nenhum botão da barra pode roubar Tab, Espaço ou Enter.
        ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
        if let Some(f) = self.viewer.take_frame() {
            self.size = vec2(f.width as f32, f.height as f32);
            let img = ColorImage::from_rgba_premultiplied([f.width, f.height], &f.data);
            match &mut self.texture {
                Some(t) => t.set(img, TextureOptions::LINEAR),
                None => {
                    self.texture = Some(ctx.load_texture("remoto", img, TextureOptions::LINEAR));
                }
            }
        }
        if let Some(t) = self.viewer.take_clipboard() {
            ctx.copy_text(t.clone());
            shell.copy(&t);
        }

        let phase = self.viewer.phase();
        let info = self.viewer.info();
        if let (false, Some(i)) = (self.mode_chosen, &info) {
            self.mode_chosen = true;
            self.gestures.mode = self.mode_for(i);
        }
        let mut outcome = Outcome::Stay;
        if self.bar {
            egui::Panel::top("barra")
                .frame(egui::Frame::new().fill(theme::CARD).inner_margin(Margin::symmetric(10, 6)))
                .show(ui, |ui| self.toolbar(ui, info.as_ref(), shell, &mut outcome));
        }
        if self.touched && phase == Phase::Active {
            egui::Panel::bottom("teclas")
                .frame(egui::Frame::new().fill(theme::CARD).inner_margin(Margin::symmetric(8, 6)))
                .show(ui, |ui| self.key_rows(ui, info.as_ref(), shell));
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(Color32::BLACK))
            .show(ui, |ui| match &phase {
                Phase::Active | Phase::Reconnecting => {
                    self.canvas(ui, shell, phase == Phase::Active);
                    if phase == Phase::Reconnecting {
                        overlay(ui, "A conexão caiu. Reconectando…");
                    }
                }
                Phase::Connecting => waiting(ui, "Conectando…", &self.target, &mut outcome),
                Phase::WaitingApproval => waiting(
                    ui,
                    "Aguardando a pessoa do outro lado aceitar",
                    &self.target,
                    &mut outcome,
                ),
                Phase::Ended(why) => ended(ui, why, &mut outcome),
            });
        if let Some(n) = self.viewer.notice() {
            egui::Area::new(egui::Id::unique("aviso"))
                .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -90.0))
                .interactable(false)
                .show(&ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| ui.label(n));
                });
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
        if outcome != Outcome::Stay {
            self.viewer.close();
            shell.show_keyboard(false);
        }
        outcome
    }

    fn mode_for(&self, i: &HostInfo) -> Mode {
        if i.platform.is_phone() {
            Mode::Phone
        } else if self.direct_touch {
            Mode::Touch
        } else {
            Mode::Trackpad
        }
    }

    fn toolbar(
        &mut self,
        ui: &mut Ui,
        info: Option<&HostInfo>,
        shell: &dyn Shell,
        outcome: &mut Outcome,
    ) {
        ui.horizontal(|ui| {
            let end = egui::Button::new(RichText::new("Sair").color(theme::ON_RUST)).fill(RUST);
            if ui.add(end).clicked() {
                *outcome = Outcome::Leave;
            }
            let Some(info) = info else {
                ui.label(theme::muted(&self.target));
                return;
            };
            if !self.touched {
                ui.label(RichText::new(&info.name).strong());
            }
            self.latency(ui);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                egui::containers::menu::MenuButton::new("Opções").ui(ui, |ui| {
                    ui.set_min_width(230.0);
                    self.options(ui, info, shell);
                });
                if info.displays.len() > 1 && !self.touched {
                    self.displays(ui, info);
                }
                if info.platform.is_phone() && !self.touched {
                    self.nav(ui);
                }
                if !info.can_control {
                    ui.label(RichText::new("Só visualização").color(WARN));
                }
            });
        });
    }

    fn latency(&self, ui: &mut Ui) {
        let s = self.viewer.stats();
        let ms = s.latency.as_secs_f32() * 1e3;
        let color = match ms {
            m if m < 60.0 => PATINA,
            m if m < 140.0 => WARN,
            _ => RUST,
        };
        let path = if s.relayed { "pelo servidor" } else { "direta" };
        ui.label(RichText::new(format!("{ms:.0} ms")).color(color))
            .on_hover_text(format!(
                "Atraso estimado da imagem: {ms:.0} ms\nRede (ida e volta): {:.1} ms\nCodificar: {:.1} ms\nDecodificar: {:.1} ms\n{:.0} quadros por segundo, {:.1} Mb/s\nConexão {path}",
                s.rtt.as_secs_f32() * 1e3,
                s.encode.as_secs_f32() * 1e3,
                s.decode.as_secs_f32() * 1e3,
                s.fps,
                s.kbps as f32 / 1e3,
            ));
    }

    fn displays(&self, ui: &mut Ui, info: &HostInfo) {
        for (i, d) in info.displays.iter().enumerate().rev() {
            let on = self.viewer.display() == i as u8;
            if ui.selectable_label(on, &d.name).clicked() && !on {
                self.viewer.set_display(i as u8);
            }
        }
    }

    fn nav(&self, ui: &mut Ui) {
        for (label, n) in [
            ("Recentes", Nav::Recents),
            ("Início", Nav::Home),
            ("Voltar", Nav::Back),
        ] {
            if ui.button(label).clicked() {
                self.viewer.input(Input::Nav(n));
            }
        }
    }

    fn options(&mut self, ui: &mut Ui, info: &HostInfo, shell: &dyn Shell) {
        ui.label(theme::muted("Imagem"));
        for (q, name) in [
            (Quality::Fast, "Mais rápida (720p)"),
            (Quality::Balanced, "Equilibrada (1080p)"),
            (Quality::Sharp, "Mais nítida (original)"),
        ] {
            let on = self.viewer.quality() == q;
            if ui.selectable_label(on, name).clicked() && !on {
                self.viewer.set_quality(q);
            }
        }
        if self.touched {
            if info.displays.len() > 1 {
                ui.separator();
                self.displays(ui, info);
            }
            if !info.platform.is_phone() {
                ui.separator();
                ui.label(theme::muted("Toque"));
                for (direct, name) in [(false, "Trackpad"), (true, "Tocar direto no alvo")] {
                    if ui.selectable_label(self.direct_touch == direct, name).clicked() {
                        self.direct_touch = direct;
                        self.gestures.mode = self.mode_for(info);
                    }
                }
            }
        }
        ui.separator();
        if info.platform.is_phone() {
            for (n, name) in [
                (Nav::Notifications, "Abrir notificações"),
                (Nav::Lock, "Bloquear a tela"),
            ] {
                if ui.button(name).clicked() {
                    self.viewer.input(Input::Nav(n));
                    ui.close();
                }
            }
        } else {
            let combo = |ui: &mut Ui, name: &str, mods: &[Key], k: Key| {
                if ui.button(name).clicked() {
                    for m in mods {
                        self.viewer.input(Input::Key { key: *m, down: true });
                    }
                    for down in [true, false] {
                        self.viewer.input(Input::Key { key: k, down });
                    }
                    for m in mods.iter().rev() {
                        self.viewer.input(Input::Key {
                            key: *m,
                            down: false,
                        });
                    }
                    ui.close();
                }
            };
            if info.platform == Platform::Windows {
                combo(ui, "Menu Iniciar", &[], Key::Meta);
                combo(ui, "Mostrar a área de trabalho", &[Key::Meta], Key::Char('d'));
                combo(
                    ui,
                    "Gerenciador de Tarefas",
                    &[Key::Ctrl, Key::Shift],
                    Key::Escape,
                );
            }
            combo(ui, "Trocar de janela (Alt+Tab)", &[Key::Alt], Key::Tab);
        }
        if !self.touched {
            ui.separator();
            if ui.button("Tela cheia (F11 sai)").clicked() {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
                self.bar = false;
                ui.close();
            }
            ui.label(theme::muted("Arraste um arquivo para a janela para enviá-lo."));
        } else if ui.button("Ajustar o zoom").clicked() {
            self.gestures.reset_zoom();
            ui.close();
        }
        let _ = shell;
    }

    /// Barra de baixo no celular: teclado e teclas que ele não tem.
    fn key_rows(&mut self, ui: &mut Ui, info: Option<&HostInfo>, shell: &dyn Shell) {
        let phone = info.is_some_and(|i| i.platform.is_phone());
        egui::ScrollArea::horizontal()
            .id_salt("teclas-1")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui.selectable_label(self.keyboard, "Teclado").clicked() {
                        self.keyboard = !self.keyboard;
                        shell.show_keyboard(self.keyboard);
                    }
                    if phone {
                        self.nav(ui);
                        return;
                    }
                    if ui.selectable_label(self.more_keys, "Mais").clicked() {
                        self.more_keys = !self.more_keys;
                    }
                    for (name, k) in [("Esc", Key::Escape), ("Tab", Key::Tab)] {
                        self.key_button(ui, name, k);
                    }
                    for (name, k) in [
                        ("Ctrl", Key::Ctrl),
                        ("Alt", Key::Alt),
                        ("Shift", Key::Shift),
                        ("Win", Key::Meta),
                    ] {
                        let on = self.keys.sticky.contains(&k);
                        if ui.selectable_label(on, name).clicked() {
                            if !on {
                                self.keys.sticky.push(k);
                            } else {
                                self.keys.sticky.retain(|s| *s != k);
                                // Win sozinho abre o menu Iniciar.
                                if k == Key::Meta {
                                    let v = self.keys.tap(k);
                                    self.send(v);
                                }
                            }
                        }
                    }
                    for (name, k) in [
                        ("←", Key::Left),
                        ("↑", Key::Up),
                        ("↓", Key::Down),
                        ("→", Key::Right),
                    ] {
                        self.key_button(ui, name, k);
                    }
                });
            });
        if self.more_keys && !phone {
            egui::ScrollArea::horizontal()
                .id_salt("teclas-2")
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (name, k) in [
                            ("Del", Key::Delete),
                            ("Home", Key::Home),
                            ("End", Key::End),
                            ("PgUp", Key::PageUp),
                            ("PgDn", Key::PageDown),
                            ("Enter", Key::Enter),
                            ("PrtSc", Key::PrintScreen),
                        ] {
                            self.key_button(ui, name, k);
                        }
                        for n in 1..=12 {
                            self.key_button(ui, &format!("F{n}"), Key::F(n));
                        }
                    });
                });
        }
    }

    fn key_button(&mut self, ui: &mut Ui, name: &str, k: Key) {
        // A fonte comum não tem setas; a monoespaçada tem.
        let label = match k {
            Key::Left | Key::Right | Key::Up | Key::Down => RichText::new(name).monospace(),
            _ => name.into(),
        };
        if ui.button(label).clicked() {
            let v = self.keys.tap(k);
            self.send(v);
        }
    }

    fn canvas(&mut self, ui: &mut Ui, shell: &dyn Shell, active: bool) {
        let (area, resp) =
            ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        self.gestures.set_layout(
            v2(area.width(), area.height()),
            v2(self.size.x, self.size.y),
        );
        let (o, s) = self.gestures.image_rect();
        let rect = Rect::from_min_size(area.min + vec2(o.x, o.y), vec2(s.x, s.y));
        let painter = ui.painter_at(area);
        match &self.texture {
            Some(t) => {
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                painter.image(t.id(), rect, uv, Color32::WHITE);
            }
            None => overlay(ui, "Aguardando a primeira imagem…"),
        }
        if self.touched && self.gestures.mode == Mode::Trackpad {
            let c = self.gestures.to_local(self.gestures.cursor);
            draw_cursor(&painter, area.min + vec2(c.x, c.y));
        }
        if !active {
            return;
        }
        // Um menu aberto fica por cima da imagem e recebe os cliques.
        let menu = egui::Popup::is_any_open(ui.ctx());
        let over = resp.contains_pointer() && !menu;
        self.pointer(ui, area, rect, over, shell);
        self.keyboard_events(ui, shell);
        for f in ui.input(|i| i.raw.dropped_files.clone()) {
            self.viewer.send_file(f.path().to_path_buf());
        }
    }

    fn pointer(&mut self, ui: &Ui, area: Rect, image: Rect, over: bool, shell: &dyn Shell) {
        let now = Instant::now();
        let events = ui.input(|i| i.events.clone());
        let to_remote = |p: Pos2| {
            let q = |v: f32, a: f32, l: f32| (((v - a) / l).clamp(0.0, 1.0) * 65535.0) as u16;
            (
                q(p.x, image.left(), image.width()),
                q(p.y, image.top(), image.height()),
            )
        };
        let mut actions = Vec::new();
        for e in &events {
            match e {
                Event::Touch { id, phase, pos, .. } => {
                    self.touched = true;
                    let p = match phase {
                        TouchPhase::Start if over || self.gestures.is_active() => {
                            gestures::Phase::Start
                        }
                        TouchPhase::Start => continue,
                        TouchPhase::Move => gestures::Phase::Move,
                        TouchPhase::End => gestures::Phase::End,
                        TouchPhase::Cancel => gestures::Phase::Cancel,
                    };
                    if p == gestures::Phase::Start && !area.contains(*pos) {
                        continue;
                    }
                    let at = v2(pos.x - area.left(), pos.y - area.top());
                    actions.extend(self.gestures.touch(id.0, p, at, now));
                }
                // O egui repete cada toque como se fosse o mouse.
                _ if self.gestures.is_active() || ui.input(|i| i.any_touches()) => {}
                Event::PointerMoved(p) if over => {
                    let (x, y) = to_remote(*p);
                    self.viewer.pointer_move(x, y);
                }
                Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    ..
                } if (over || !pressed) && !self.touched => {
                    let b = match button {
                        egui::PointerButton::Primary => Button::Left,
                        egui::PointerButton::Secondary => Button::Right,
                        egui::PointerButton::Middle => Button::Middle,
                        _ => continue,
                    };
                    let (x, y) = to_remote(*pos);
                    let v = self.keys.before_pointer();
                    self.send(v);
                    self.viewer.button(b, *pressed, x, y);
                }
                Event::MouseWheel { unit, delta, .. } if over => {
                    let k = match unit {
                        MouseWheelUnit::Line => 120.0,
                        MouseWheelUnit::Point => 2.4,
                        MouseWheelUnit::Page => 1200.0,
                    };
                    let v = self.keys.before_pointer();
                    self.send(v);
                    self.viewer.input(Input::Scroll {
                        dx: (delta.x * k) as i32,
                        dy: (delta.y * k) as i32,
                    });
                }
                _ => {}
            }
        }
        actions.extend(self.gestures.tick(now));
        let q = |v: f32| (v * 65535.0) as u16;
        for a in actions {
            match a {
                Action::Move(p) => self.viewer.pointer_move(q(p.x), q(p.y)),
                Action::Button(b, down, p) => {
                    let v = self.keys.before_pointer();
                    self.send(v);
                    self.viewer.button(b, down, q(p.x), q(p.y));
                }
                Action::Scroll { dx, dy } => self.viewer.input(Input::Scroll {
                    dx: (dx * 6.0) as i32,
                    dy: (dy * 6.0) as i32,
                }),
            }
        }
        let dragging = self.gestures.is_dragging();
        if dragging && !self.was_dragging && self.gestures.mode == Mode::Trackpad {
            shell.haptic();
        }
        self.was_dragging = dragging;
        if self.gestures.is_active() {
            // O toque longo depende do relógio, não de eventos.
            ui.ctx().request_repaint();
        }
    }

    fn keyboard_events(&mut self, ui: &Ui, shell: &dyn Shell) {
        for t in shell.take_typed() {
            let v = match t {
                Typed::Text(t) => self.keys.text(&t),
                Typed::Backspace => self.keys.tap(Key::Backspace),
                Typed::Enter => self.keys.tap(Key::Enter),
            };
            self.send(v);
        }
        let events = ui.input(|i| i.events.clone());
        for e in &events {
            if let Event::Key {
                key: egui::Key::F11,
                pressed,
                ..
            } = e
                && !self.bar
            {
                if *pressed {
                    self.bar = true;
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
                }
                continue;
            }
            let v = self.keys.event(e);
            self.send(v);
        }
        let focused = ui.input(|i| i.focused);
        if self.focused && !focused {
            let v = self.keys.release_all();
            self.send(v);
        }
        self.focused = focused;
    }
}

/// Seta clássica com contorno, visível sobre qualquer fundo.
fn draw_cursor(p: &egui::Painter, at: Pos2) {
    let pts: Vec<Pos2> = [
        (0.0, 0.0),
        (0.0, 17.0),
        (4.2, 13.2),
        (7.0, 19.5),
        (9.8, 18.2),
        (7.1, 12.2),
        (12.6, 12.0),
    ]
    .iter()
    .map(|(x, y)| at + vec2(*x, *y))
    .collect();
    // Polígono côncavo: a ponta e a haste são preenchidas separadamente.
    p.add(egui::Shape::convex_polygon(
        vec![pts[0], pts[1], pts[2], pts[5], pts[6]],
        Color32::WHITE,
        Stroke::NONE,
    ));
    p.add(egui::Shape::convex_polygon(
        vec![pts[2], pts[3], pts[4], pts[5]],
        Color32::WHITE,
        Stroke::NONE,
    ));
    p.add(egui::Shape::closed_line(
        pts,
        Stroke::new(1.4, Color32::BLACK),
    ));
}

fn overlay(ui: &Ui, text: &str) {
    let r = ui.max_rect();
    ui.painter().text(
        r.center(),
        Align2::CENTER_CENTER,
        text,
        egui::TextStyle::Heading.resolve(ui.style()),
        TEXT,
    );
}

fn waiting(ui: &mut Ui, title: &str, target: &str, outcome: &mut Outcome) {
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.35);
        ui.spinner();
        ui.heading(title);
        ui.label(RichText::new(target).color(MUTED));
        ui.add_space(8.0);
        if ui.button("Cancelar").clicked() {
            *outcome = Outcome::Leave;
        }
    });
}

fn ended(ui: &mut Ui, why: &str, outcome: &mut Outcome) {
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.35);
        ui.heading(why);
        ui.add_space(12.0);
        if theme::primary(ui, true, "Tentar de novo").clicked() {
            *outcome = Outcome::Retry;
        }
        if ui.button("Voltar").clicked() {
            *outcome = Outcome::Leave;
        }
    });
}

