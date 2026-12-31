//! Tela da sessão: a imagem remota ocupa tudo, com uma barra por cima.

use std::time::Instant;

use anyrust_core::{
    gestures::{self, Action, Gestures, Mode, v2},
    protocol::{Button, Cursor, HostInfo, Input, Key, Nav, Platform, Quality},
    viewer::{Phase, Viewer},
};
use eframe::egui::{
    self, Align, Align2, Color32, ColorImage, Event, Layout, Margin, MouseWheelUnit, Pos2, Rect,
    RichText, Sense, Stroke, TextureHandle, TextureOptions, TouchPhase, Ui, pos2, vec2,
};

use super::{
    keys::Keys,
    theme::{self, MUTED, PATINA, RUST, TEXT, WARN},
    thumbs::{self, Thumb},
};
use crate::shell::{Shell, Typed};

pub struct SessionView {
    pub viewer: Viewer,
    pub target: String,
    /// Nome dado por quem usa este aparelho.
    pub alias: String,
    /// Miniatura da última imagem.
    pub thumb: Option<Thumb>,
    thumb_at: Option<Instant>,
    password: String,
    remember: bool,
    texture: Option<TextureHandle>,
    size: egui::Vec2,
    gestures: Gestures,
    mode_chosen: bool,
    direct_touch: bool,
    keys: Keys,
    keyboard: bool,
    more_keys: bool,
    /// Barra de teclas aberta, no celular.
    show_keys: bool,
    /// Centro do botão flutuante, em fração da tela.
    float: egui::Vec2,
    float_open: bool,
    /// O que está por cima da imagem e não pode virar toque remoto.
    covered: Vec<Rect>,
    touched: bool,
    /// Aparência do cursor remoto. `None` enquanto ele não a contou.
    cursor: Option<Cursor>,
    cursor_texture: Option<TextureHandle>,
    /// Último movimento feito aqui.
    moved: Instant,
    bar: bool,
    focused: bool,
    was_dragging: bool,
    pub remembered: bool,
}

#[derive(PartialEq)]
pub enum Outcome {
    Stay,
    /// Volta à tela inicial sem encerrar.
    Home,
    Leave,
    Retry,
}

impl SessionView {
    pub fn new(viewer: Viewer, target: String, direct_touch: bool) -> Self {
        Self {
            viewer,
            target,
            alias: String::new(),
            thumb: None,
            thumb_at: None,
            password: String::new(),
            remember: false,
            texture: None,
            size: vec2(16.0, 9.0),
            gestures: Gestures::new(Mode::Trackpad, Instant::now()),
            mode_chosen: false,
            direct_touch,
            keys: Keys::default(),
            keyboard: false,
            more_keys: false,
            show_keys: false,
            float: vec2(1.0, 0.2),
            float_open: false,
            covered: Vec::new(),
            // A variável serve para ver a tela do celular num computador.
            touched: cfg!(target_os = "android") || std::env::var_os("ANYRUST_TOUCH").is_some(),
            cursor: None,
            cursor_texture: None,
            moved: Instant::now(),
            bar: true,
            focused: true,
            was_dragging: false,
            remembered: false,
        }
    }

    pub fn direct_touch(&self) -> bool {
        self.direct_touch
    }

    /// A imagem remota está na tela e recebe teclado e mouse.
    pub fn is_live(&self) -> bool {
        matches!(self.viewer.phase(), Phase::Active | Phase::Reconnecting)
    }

    pub fn title(&self) -> String {
        if !self.alias.is_empty() {
            return self.alias.clone();
        }
        self.viewer.info().map_or(self.target.clone(), |i| i.name)
    }

    pub fn glyph(&self) -> &'static str {
        super::home::glyph(self.viewer.info().map(|i| i.platform))
    }

    pub fn color(&self) -> Color32 {
        match self.viewer.phase() {
            Phase::Active => PATINA,
            Phase::Ended(_) => MUTED,
            _ => WARN,
        }
    }

    /// Outra aba foi aberta: nada pode ficar apertado do outro lado.
    pub fn blur(&mut self, shell: &dyn Shell) {
        let v = self.keys.release_all();
        self.send(v);
        self.viewer.input(Input::ReleaseAll);
        self.gestures = Gestures::new(self.gestures.mode, Instant::now());
        self.float_open = false;
        self.keyboard = false;
        shell.show_keyboard(false);
    }

    fn send(&self, v: Vec<Input>) {
        for i in v {
            self.viewer.input(i);
        }
    }

    pub fn show(&mut self, ui: &mut Ui, shell: &dyn Shell, edge: bool) -> Outcome {
        let ctx = ui.ctx().clone();
        // Nenhum botão da barra pode roubar Tab, Espaço ou Enter.
        if self.is_live() {
            ctx.memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
        }
        if let Some(f) = self.viewer.take_frame() {
            self.size = vec2(f.width as f32, f.height as f32);
            if self.thumb_at.is_none_or(|t| t.elapsed().as_secs() >= 5) {
                self.thumb_at = Some(Instant::now());
                self.thumb = thumbs::shrink(&f);
            }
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

        if let Some(c) = self.viewer.take_cursor() {
            if let Cursor::Shape {
                width,
                height,
                rgba,
                ..
            } = &c
            {
                let size = [usize::from(*width), usize::from(*height)];
                let img = ColorImage::from_rgba_unmultiplied(size, rgba);
                self.cursor_texture =
                    Some(ctx.load_texture("cursor remoto", img, TextureOptions::LINEAR));
            }
            self.cursor = Some(c);
        }

        let phase = self.viewer.phase();
        let info = self.viewer.info();
        if let (false, Some(i)) = (self.mode_chosen, &info) {
            self.mode_chosen = true;
            self.gestures.mode = self.mode_for(i);
        }
        let mut outcome = Outcome::Stay;
        if self.keyboard && !self.is_live() {
            self.keyboard = false;
            shell.show_keyboard(false);
        }
        self.covered.clear();
        // No celular, a imagem ocupa tudo e as opções ficam no botão flutuante.
        if self.bar && !self.touched && self.is_live() {
            egui::Panel::top("barra")
                .frame(
                    egui::Frame::new()
                        .fill(theme::BG)
                        .inner_margin(Margin::symmetric(10, 4)),
                )
                .show(ui, |ui| self.toolbar(ui, info.as_ref(), &mut outcome));
        }
        if self.touched && phase == Phase::Active && (self.show_keys || self.keyboard) {
            egui::Panel::bottom("teclas")
                .frame(
                    egui::Frame::new()
                        .fill(theme::BG)
                        .inner_margin(Margin::symmetric(6, 4)),
                )
                .show(ui, |ui| self.key_rows(ui, info.as_ref()));
        }
        let live = self.is_live();
        let fill = if live { Color32::BLACK } else { theme::BG };
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(fill))
            .show(ui, |ui| match &phase {
                Phase::Active | Phase::Reconnecting => {
                    let area = ui.max_rect();
                    if self.touched {
                        // Antes da imagem, para ela saber o que está coberto.
                        self.floating(ui, area, info.as_ref(), shell, &mut outcome);
                    }
                    self.canvas(ui, shell, phase == Phase::Active && !edge);
                    if phase == Phase::Reconnecting {
                        overlay(ui, "A conexão caiu. Reconectando…");
                    }
                }
                Phase::Connecting => waiting(ui, "Conectando…", &self.target, &mut outcome),
                Phase::WaitingApproval { password } => self.asking(ui, *password, &mut outcome),
                Phase::Password { wrong } => self.password_form(ui, *wrong, &mut outcome),
                Phase::Ended(why) => ended(ui, why, &mut outcome),
            });
        if let Some(n) = self.viewer.notice() {
            egui::Area::new(egui::Id::unique("aviso"))
                .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -90.0))
                .interactable(false)
                .show(&ctx, |ui| {
                    theme::modal().inner_margin(12).show(ui, |ui| ui.label(n));
                });
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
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

    fn toolbar(&mut self, ui: &mut Ui, info: Option<&HostInfo>, outcome: &mut Outcome) {
        ui.horizontal(|ui| {
            let Some(info) = info else {
                ui.label(theme::muted(&self.target));
                return;
            };
            ui.label(RichText::new(self.title()).strong());
            ui.label(theme::muted(&self.target).small());
            self.latency(ui);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let end = egui::Button::new(RichText::new("Desconectar").color(theme::ON_RUST));
                if ui.add(end.fill(RUST)).clicked() {
                    *outcome = Outcome::Leave;
                }
                egui::containers::menu::MenuButton::new("☰  Opções").ui(ui, |ui| {
                    ui.set_min_width(230.0);
                    self.options(ui, info);
                });
                if info.displays.len() > 1 {
                    self.displays(ui, info);
                }
                if info.platform.is_phone() {
                    self.nav(ui);
                }
                if !info.can_control {
                    ui.label(RichText::new("👁 Só visualização").color(WARN));
                }
                if !info.perms.clipboard {
                    ui.label(theme::muted("📋 bloqueada"))
                        .on_hover_text("A área de transferência não foi liberada.");
                }
            });
        });
    }

    fn floating(
        &mut self,
        ui: &Ui,
        area: Rect,
        info: Option<&HostInfo>,
        shell: &dyn Shell,
        outcome: &mut Outcome,
    ) {
        let ctx = ui.ctx().clone();
        let size = 46.0;
        let span = area.shrink(size / 2.0 + 6.0);
        let c = span.min + self.float * span.size();
        let r = egui::Area::new(egui::Id::unique("flutuante"))
            .order(egui::Order::Foreground)
            .fixed_pos(c - vec2(size, size) / 2.0)
            .show(&ctx, |ui| {
                let (r, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click_and_drag());
                let busy = self.float_open || resp.dragged();
                let a = if busy { 1.0 } else { 0.72 };
                ui.painter().circle(
                    r.center(),
                    size / 2.0 - 2.0,
                    RUST.gamma_multiply(a),
                    Stroke::new(1.5, Color32::from_white_alpha(110)),
                );
                ui.painter().text(
                    r.center(),
                    Align2::CENTER_CENTER,
                    if self.float_open { "✖" } else { "☰" },
                    egui::FontId::proportional(22.0),
                    Color32::WHITE,
                );
                resp
            })
            .inner;
        self.covered.push(r.rect.expand(4.0));
        if r.dragged() {
            let d = r.drag_delta() / span.size();
            self.float = (self.float + d).clamp(vec2(0.0, 0.0), vec2(1.0, 1.0));
        }
        if r.drag_stopped() {
            // Encosta na lateral mais próxima.
            self.float.x = if self.float.x < 0.5 { 0.0 } else { 1.0 };
        }
        if r.clicked() {
            self.float_open = !self.float_open;
        }
        let (true, Some(info)) = (self.float_open, info) else {
            return;
        };
        let right = self.float.x > 0.5;
        let (pivot, x) = if right {
            (Align2::RIGHT_CENTER, r.rect.left() - 8.0)
        } else {
            (Align2::LEFT_CENTER, r.rect.right() + 8.0)
        };
        let m = egui::Area::new(egui::Id::unique("menu flutuante"))
            .order(egui::Order::Foreground)
            .pivot(pivot)
            .fixed_pos(pos2(x, c.y))
            .constrain_to(area.shrink(4.0))
            .show(&ctx, |ui| {
                theme::modal().inner_margin(12).show(ui, |ui| {
                    ui.set_max_width((area.width() - size - 40.0).min(330.0));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(self.title()).strong());
                        self.latency(ui);
                    });
                    if !info.can_control {
                        ui.label(RichText::new("👁 Só visualização").color(WARN));
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.set_max_width(300.0);
                        if ui.selectable_label(self.keyboard, "⌨ Teclado").clicked() {
                            self.keyboard = !self.keyboard;
                            shell.show_keyboard(self.keyboard);
                            self.float_open = false;
                        }
                        if ui.selectable_label(self.show_keys, "Teclas").clicked() {
                            self.show_keys = !self.show_keys;
                        }
                        if ui.button("🏠 Início").clicked() {
                            *outcome = Outcome::Home;
                        }
                        let b =
                            egui::Button::new(RichText::new("Desconectar").color(theme::ON_RUST));
                        if ui.add(b.fill(RUST)).clicked() {
                            *outcome = Outcome::Leave;
                        }
                    });
                    if info.platform.is_phone() {
                        ui.horizontal_wrapped(|ui| self.nav(ui));
                    }
                    let h = (area.height() - 230.0).max(110.0);
                    egui::ScrollArea::vertical().max_height(h).show(ui, |ui| {
                        self.options(ui, info);
                    });
                })
            });
        self.covered.push(m.response.rect);
    }

    /// Esperando a pessoa do outro lado, com a senha como atalho.
    fn asking(&mut self, ui: &mut Ui, password: bool, outcome: &mut Outcome) {
        dialog(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.heading("Aguardando resposta");
            });
            ui.label(RichText::new(&self.target).size(18.0).color(RUST));
            ui.label(theme::muted(
                "Alguém precisa aceitar na tela do outro aparelho.",
            ));
            if password {
                ui.separator();
                ui.label("Ou entre com a senha dele:");
                self.password_fields(ui);
            }
            ui.add_space(6.0);
            if ui.button("Cancelar").clicked() {
                *outcome = Outcome::Leave;
            }
        });
    }

    fn password_form(&mut self, ui: &mut Ui, wrong: bool, outcome: &mut Outcome) {
        dialog(ui, |ui| {
            ui.heading("Digite a senha");
            ui.label(RichText::new(&self.target).size(18.0).color(RUST));
            if wrong {
                ui.label(RichText::new("Senha incorreta. Tente de novo.").color(WARN));
            } else {
                ui.label(theme::muted("Esse aparelho só aceita conexões com senha."));
            }
            self.password_fields(ui);
            ui.add_space(6.0);
            if ui.button("Cancelar").clicked() {
                *outcome = Outcome::Leave;
            }
        });
    }

    fn password_fields(&mut self, ui: &mut Ui) {
        let r = ui.add(theme::field(&mut self.password, "Senha").password(true));
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        ui.checkbox(&mut self.remember, "Não pedir mais a senha");
        let ok = !self.password.is_empty();
        if theme::primary(ui, ok, "Entrar").clicked() || (enter && ok) {
            self.viewer.use_password(&self.password, self.remember);
            self.password.clear();
        }
    }

    fn latency(&self, ui: &mut Ui) {
        let s = self.viewer.stats();
        let ms = s.latency.as_secs_f32() * 1e3;
        let color = match ms {
            m if m < 60.0 => PATINA,
            m if m < 140.0 => WARN,
            _ => RUST,
        };
        let path = if s.relayed {
            "por um servidor, com imagem menor se ele for público"
        } else {
            "direta"
        };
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

    fn options(&mut self, ui: &mut Ui, info: &HostInfo) {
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
                    if ui
                        .selectable_label(self.direct_touch == direct, name)
                        .clicked()
                    {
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
                        self.viewer.input(Input::Key {
                            key: *m,
                            down: true,
                        });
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
                combo(
                    ui,
                    "Mostrar a área de trabalho",
                    &[Key::Meta],
                    Key::Char('d'),
                );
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
            if ui.button("⛶  Tela cheia (F11 sai)").clicked() {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
                self.bar = false;
                ui.close();
            }
            if info.perms.files {
                #[cfg(windows)]
                if ui.button("Enviar arquivos…").clicked() {
                    let v = self.viewer.clone();
                    // A janela de escolha bloqueia até a resposta.
                    std::thread::spawn(move || {
                        for f in crate::desktop::pick_files() {
                            v.send_file(f);
                        }
                    });
                    ui.close();
                }
                #[cfg(not(windows))]
                ui.label(theme::muted(
                    "Arraste um arquivo para a janela para enviá-lo.",
                ));
            }
        } else if ui.button("Ajustar o zoom").clicked() {
            self.gestures.reset_zoom();
            ui.close();
        }
    }

    /// Barra de baixo no celular: teclado e teclas que ele não tem.
    fn key_rows(&mut self, ui: &mut Ui, info: Option<&HostInfo>) {
        // Baixas, para sobrar imagem.
        ui.spacing_mut().interact_size.y = 34.0;
        ui.spacing_mut().button_padding = vec2(11.0, 6.0);
        let phone = info.is_some_and(|i| i.platform.is_phone());
        egui::ScrollArea::horizontal()
            .id_salt("teclas-1")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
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
        let (area, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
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
        if self.touched && self.gestures.mode != Mode::Phone {
            self.remote_cursor(&painter, area.min, rect);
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

    /// Desenha o cursor do outro aparelho, com a aparência que ele tem lá.
    fn remote_cursor(&mut self, p: &egui::Painter, origin: Pos2, image: Rect) {
        // Durante o gesto, a posição daqui é a mais nova. Depois vale a de lá,
        // que pode ser outra se alguém mexeu no mouse ou o clique foi barrado.
        let mine = self.moved.elapsed() < SETTLE;
        match self.viewer.cursor_at() {
            Some((x, y)) if !mine => {
                self.gestures.cursor = v2(f32::from(x) / 65535.0, f32::from(y) / 65535.0);
            }
            _ if mine => p
                .ctx()
                .request_repaint_after(SETTLE.saturating_sub(self.moved.elapsed())),
            _ => {}
        }
        let c = self.gestures.to_local(self.gestures.cursor);
        let at = origin + vec2(c.x, c.y);
        match (&self.cursor, &self.cursor_texture) {
            (Some(Cursor::Hidden | Cursor::InImage), _) => {}
            (Some(Cursor::Shape { hot_x, hot_y, .. }), Some(t)) => {
                let info = self.viewer.info();
                let real = info
                    .as_ref()
                    .and_then(|i| i.displays.get(usize::from(self.viewer.display())))
                    .map_or(self.size.x, |d| d.width as f32);
                let size = t.resolution_vec2();
                // Na escala da imagem, mas nunca pequeno demais para achar.
                let k = (image.width() / real.max(1.0)).max(MIN_CURSOR / size.max_elem());
                let min = at - vec2(f32::from(*hot_x), f32::from(*hot_y)) * k;
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                p.image(
                    t.id(),
                    Rect::from_min_size(min, size * k),
                    uv,
                    Color32::WHITE,
                );
            }
            // Só o toque indireto precisa de um cursor inventado.
            _ if self.gestures.mode == Mode::Trackpad => draw_cursor(p, at),
            _ => {}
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
                    let blocked = self.covered.iter().any(|r| r.contains(*pos));
                    if p == gestures::Phase::Start && (blocked || !area.contains(*pos)) {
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
            if !matches!(a, Action::Scroll { .. }) {
                self.moved = now;
            }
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

/// Quanto a posição daqui vale mais que a contada pelo outro lado.
const SETTLE: std::time::Duration = std::time::Duration::from_millis(350);
/// Menor tamanho do cursor remoto na tela, em pontos.
const MIN_CURSOR: f32 = 20.0;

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

/// Cartão no meio da aba.
fn dialog(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() * 0.18).min(140.0));
                ui.set_max_width((ui.available_width() - 24.0).min(440.0));
                theme::card(ui, |ui| ui.with_layout(Layout::top_down(Align::Min), add));
            });
        });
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
        if ui.button("Fechar a aba").clicked() {
            *outcome = Outcome::Leave;
        }
    });
}
