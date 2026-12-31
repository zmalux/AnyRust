//! Tela inicial: barra de endereço, este dispositivo e a lista de aparelhos.

use std::sync::atomic::Ordering;

use anyrust_core::{
    node::{InternetStatus, ServerStatus},
    protocol::Platform,
};
use eframe::egui::{
    self, Align, Align2, Color32, FontId, Layout, Margin, Rect, RichText, Sense, Stroke, Ui, pos2,
    vec2,
};

use super::{
    App, Help, Page,
    settings_page::Section,
    theme::{self, MUTED, PATINA, RUST, TEXT, WARN, muted},
};
use crate::settings::{Recent, key_of};

#[derive(Clone, Copy, PartialEq)]
pub enum HomeTab {
    Start,
    Favorites,
    Recents,
    Found,
}

/// Um quadradinho ou uma linha da lista de aparelhos.
struct Device {
    target: String,
    title: String,
    platform: Option<Platform>,
    known: bool,
    favorite: bool,
    nearby: bool,
}

enum Act {
    Connect(String),
    Star(String, String, Option<Platform>),
    Rename(String),
    Forget(String),
    Copy(String),
}

pub fn glyph(p: Option<Platform>) -> &'static str {
    match p {
        Some(Platform::Android) => "📱",
        _ => "🖥",
    }
}

fn colors(p: Option<Platform>) -> (Color32, Color32) {
    match p {
        Some(Platform::Android) => (
            Color32::from_rgb(0x2f, 0x7d, 0x5b),
            Color32::from_rgb(0x17, 0x3f, 0x38),
        ),
        Some(Platform::Windows) => (
            Color32::from_rgb(0x2f, 0x6f, 0xa8),
            Color32::from_rgb(0x1b, 0x36, 0x5c),
        ),
        Some(Platform::Linux) => (
            Color32::from_rgb(0x9a, 0x6a, 0x25),
            Color32::from_rgb(0x4e, 0x33, 0x1a),
        ),
        _ => (
            Color32::from_rgb(0x55, 0x5c, 0x63),
            Color32::from_rgb(0x30, 0x34, 0x38),
        ),
    }
}

impl App {
    pub(super) fn home(&mut self, ui: &mut Ui) {
        self.address_bar(ui);
        self.server_strip(ui);
        let narrow = ui.available_width() < 620.0;
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BG).inner_margin(Margin {
                left: if narrow { 14 } else { 28 },
                right: if narrow { 10 } else { 18 },
                top: 0,
                bottom: 0,
            }))
            .show(ui, |ui| {
                if let Page::Settings(s) = self.page {
                    self.settings_page(ui, s);
                    return;
                }
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    // A barra de rolagem não pode cobrir a última coluna.
                    ui.set_max_width(ui.available_width() - 10.0);
                    self.this_device(ui, narrow);
                    self.phone_steps(ui);
                    self.tabs(ui, narrow);
                    match self.tab {
                        HomeTab::Start => self.start(ui),
                        HomeTab::Favorites => {
                            let d = self.devices(|r| r.favorite);
                            self.list(ui, d, "Nenhum favorito ainda. Toque na estrela de um aparelho para guardá-lo aqui.");
                        }
                        HomeTab::Recents => {
                            let d = self.devices(|_| true);
                            self.list(ui, d, "Os aparelhos que você acessar aparecem aqui.");
                        }
                        HomeTab::Found => {
                            let d = self.nearby();
                            self.list(ui, d, "Procurando na sua rede… Abra o AnyRust no outro aparelho, na mesma rede, e ele aparece aqui.");
                        }
                    }
                    ui.add_space(20.0);
                });
            });
    }

    fn address_bar(&mut self, ui: &mut Ui) {
        egui::Panel::top("endereço")
            .frame(
                egui::Frame::new()
                    .fill(theme::BG)
                    .inner_margin(Margin::symmetric(8, 6)),
            )
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let (color, text) = self.status();
                    let (r, resp) = ui.allocate_exact_size(vec2(18.0, 32.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 6.0, color);
                    resp.on_hover_text(text);
                    let buttons = 82.0;
                    let field = egui::TextEdit::singleline(&mut self.target)
                        .hint_text(RichText::new("Digite o endereço remoto").color(MUTED))
                        .font(FontId::proportional(16.0))
                        .align(Align2::LEFT_CENTER)
                        .margin(Margin::symmetric(12, 7))
                        .desired_width(ui.available_width() - buttons - 24.0);
                    let r = ui.add(field);
                    if self.focus_address {
                        self.focus_address = false;
                        r.request_focus();
                    }
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let ready = !self.target.trim().is_empty();
                    let go = ui
                        .add_enabled(
                            ready,
                            egui::Button::new(RichText::new("➡").size(16.0)).fill(if ready {
                                RUST
                            } else {
                                theme::CARD
                            }),
                        )
                        .on_hover_text("Conectar")
                        .clicked();
                    if go || (enter && ready) {
                        let t = self.target.trim().to_string();
                        self.connect(ui.ctx(), &t);
                    }
                    egui::containers::menu::MenuButton::new(RichText::new("☰").size(18.0)).ui(
                        ui,
                        |ui| {
                            ui.set_min_width(220.0);
                            if ui.button("⚙  Configurações").clicked() {
                                self.page = Page::Settings(Section::General);
                                ui.close();
                            }
                            if ui.button("🔑  Acesso com senha").clicked() {
                                self.page = Page::Settings(Section::Security);
                                ui.close();
                            }
                            if ui.button("❓  Como se conectar").clicked() {
                                self.help = Some(Help::Connect);
                                ui.close();
                            }
                            if ui.button("📱  Gestos no celular").clicked() {
                                self.help = Some(Help::Gestures);
                                ui.close();
                            }
                            ui.separator();
                            ui.label(
                                muted(format!("AnyRust {}", env!("CARGO_PKG_VERSION"))).small(),
                            );
                        },
                    );
                });
                if let Some(e) = &self.connect_error {
                    ui.label(RichText::new(e).color(WARN));
                }
            });
    }

    /// Faixa de aviso, só quando falta algo para acessar de fora.
    fn server_strip(&mut self, ui: &mut Ui) {
        let text = match (self.internet, &self.server) {
            (InternetStatus::Online, _) | (_, ServerStatus::Online) => return,
            (InternetStatus::Off, ServerStatus::Off) => {
                "Funcionando só na sua rede. Toque aqui para ligar o acesso pela internet."
            }
            (InternetStatus::Off, ServerStatus::Failed(_)) => {
                "O servidor não respondeu. Por enquanto, só na sua rede."
            }
            _ => return,
        };
        egui::Panel::top("faixa")
            .frame(
                egui::Frame::new()
                    .fill(RUST)
                    .inner_margin(Margin::symmetric(12, 7)),
            )
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    let t = RichText::new(text).color(theme::ON_RUST).size(13.5);
                    let r = ui
                        .add(egui::Label::new(t).wrap().sense(Sense::click()))
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if r.clicked() {
                        self.page = Page::Settings(Section::General);
                    }
                });
            });
    }

    fn this_device(&mut self, ui: &mut Ui, narrow: bool) {
        let id = self.node.id().to_string();
        let text = if narrow { "" } else { "Este dispositivo" };
        ui.add_space(if narrow { 12.0 } else { 14.0 });
        if narrow {
            ui.vertical_centered(|ui| ui.label(RichText::new("Este dispositivo").size(16.0)));
        }
        // Mede antes para centralizar a linha toda.
        let size = if narrow { 34.0 } else { 44.0 };
        let measure = |s: &str, f: f32| {
            ui.fonts_mut(|x| {
                x.layout_no_wrap(s.into(), FontId::proportional(f), TEXT)
                    .size()
                    .x
            })
        };
        let invite = "📋 Convidar";
        // Numa tela estreita, o convite vai para a linha de baixo.
        let w = if narrow {
            measure(&id, size) + 40.0
        } else {
            measure(text, 18.0) + measure(&id, size) + measure(invite, 15.0) + 110.0
        };
        ui.horizontal(|ui| {
            ui.set_min_height(size + 14.0);
            ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
            if !narrow {
                ui.label(RichText::new(text).size(18.0));
                ui.add_space(8.0);
            }
            let r = ui
                .add(
                    egui::Label::new(RichText::new(&id).size(size).color(RUST))
                        .sense(Sense::click())
                        .extend(),
                )
                .on_hover_text("Copiar o ID")
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if r.clicked() {
                self.copy(ui.ctx(), &id, "ID copiado.");
            }
            if theme::icon(ui, "ℹ", 17.0, "Quem pode entrar neste aparelho").clicked() {
                self.page = Page::Settings(Section::Security);
            }
            if !narrow {
                self.invite(ui, invite, &id);
            }
        });
        if narrow {
            ui.vertical_centered(|ui| self.invite(ui, invite, &id));
        }
        if !self.settings.sharing {
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("As conexões a este aparelho estão desligadas.").color(WARN),
                );
            });
        }
        ui.add_space(10.0);
    }

    fn invite(&mut self, ui: &mut Ui, text: &str, id: &str) {
        let b = egui::Button::new(RichText::new(text).size(15.0).color(RUST))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.0, RUST));
        if ui
            .add(b)
            .on_hover_text("Copia uma mensagem com o seu ID para mandar a alguém")
            .clicked()
        {
            let msg = format!(
                "Acesse meu aparelho pelo AnyRust: abra o programa, digite {id} e aperte Enter. Eu aceito por aqui."
            );
            self.copy(ui.ctx(), &msg, "Convite copiado. Cole em uma conversa.");
        }
    }

    /// No Android, a captura e o toque precisam de duas autorizações.
    fn phone_steps(&mut self, ui: &mut Ui) {
        let Some(p) = self.shell.permissions() else {
            return;
        };
        if !self.settings.sharing || (p.control && !p.capture) {
            // A captura é pedida ao aceitar a conexão.
            return;
        }
        theme::card(ui, |ui| {
            if !p.can_control {
                ui.label("Este celular controla outros aparelhos e pode mostrar a própria tela. Para ele também ser controlado, use a versão de controle total.");
            } else if !p.control {
                ui.label("Para controlarem este celular, ative o AnyRust em Acessibilidade. Sem isso, quem se conectar só vê a tela.");
                if theme::primary(ui, true, "Abrir Acessibilidade").clicked() {
                    self.shell.open_control_settings();
                }
            }
            if p.capture {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Tela compartilhada").color(PATINA));
                    if ui.button("Parar").clicked() {
                        self.shell.stop_capture();
                    }
                });
            }
        });
    }

    fn tabs(&mut self, ui: &mut Ui, narrow: bool) {
        egui::ScrollArea::horizontal()
            .id_salt("abas")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = if narrow { 18.0 } else { 28.0 };
                    let found = self.found.lock().unwrap().len();
                    let found = if found > 0 {
                        format!("Encontrados ({found})")
                    } else {
                        "Encontrados".into()
                    };
                    for (t, name) in [
                        (HomeTab::Start, "Início"),
                        (HomeTab::Favorites, "Favoritos"),
                        (HomeTab::Recents, "Sessões recentes"),
                        (HomeTab::Found, &found),
                    ] {
                        let on = self.tab == t;
                        let text =
                            RichText::new(name)
                                .size(15.5)
                                .color(if on { RUST } else { MUTED });
                        let text = if on { text.strong() } else { text };
                        let r = ui
                            .add(egui::Label::new(text).sense(Sense::click()).extend())
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        if on {
                            let y = r.rect.bottom() + 4.0;
                            ui.painter()
                                .hline(r.rect.x_range(), y, Stroke::new(2.0, RUST));
                        }
                        if r.clicked() {
                            self.tab = t;
                        }
                    }
                    if !narrow {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for (list, hint) in [(true, "Lista"), (false, "Miniaturas")] {
                                let on = self.settings.list_view == list;
                                if view_button(ui, list, on).on_hover_text(hint).clicked() {
                                    self.settings.list_view = list;
                                }
                            }
                        });
                    }
                });
            });
        ui.add_space(8.0);
    }

    fn start(&mut self, ui: &mut Ui) {
        section(ui, "🏠", "Início");
        let nearby = self.found.lock().unwrap().len();
        let rgb = Color32::from_rgb;
        let near = match nearby {
            0 => "Aparelhos com o AnyRust aberto na sua rede aparecem sozinhos.".to_string(),
            1 => "1 aparelho encontrado na sua rede.".into(),
            n => format!("{n} aparelhos encontrados na sua rede."),
        };
        let has_pw = !self.settings.fixed_password.is_empty();
        let pw = if has_pw {
            "A senha está definida. Quem a souber entra sem ninguém aceitar."
        } else {
            "Crie uma senha para entrar neste aparelho sem ninguém por perto."
        };
        let cards = [
            (
                "Encontrar na rede",
                near.as_str(),
                "Ver aparelhos",
                "🔍",
                rgb(0x3b, 0x86, 0x9c),
                rgb(0x35, 0x51, 0x91),
            ),
            (
                "Acesso com senha",
                pw,
                "Configurar",
                "🔑",
                rgb(0xe0, 0x5a, 0x36),
                rgb(0x8c, 0x2a, 0x1e),
            ),
            (
                "Como se conectar",
                "Digite o ID do outro aparelho. A pessoa de lá aceita, e pronto.",
                "Saiba mais",
                "🔗",
                rgb(0x6b, 0x74, 0x7b),
                rgb(0x3b, 0x42, 0x47),
            ),
            (
                "Usar o PC pelo celular",
                "Os gestos que movem o mouse, clicam, rolam e ampliam.",
                "Ver gestos",
                "📱",
                rgb(0x4f, 0x9a, 0x62),
                rgb(0x24, 0x58, 0x4a),
            ),
        ];
        let mut hit = None;
        grid(ui, cards.len(), |ui, i, size| {
            let (title, text, link, icon, a, b) = cards[i];
            if card(ui, size, title, text, link, icon, a, b) {
                hit = Some(i);
            }
        });
        match hit {
            Some(0) => self.tab = HomeTab::Found,
            Some(1) => self.page = Page::Settings(Section::Security),
            Some(2) => self.help = Some(Help::Connect),
            Some(3) => self.help = Some(Help::Gestures),
            _ => {}
        }
        let fav = self.devices(|r| r.favorite);
        if !fav.is_empty() {
            section(ui, "★", "Favoritos");
            self.list(ui, fav, "");
        }
        let mut rec = self.devices(|r| !r.favorite);
        rec.truncate(8);
        if !rec.is_empty() {
            section(ui, "🔁", "Sessões recentes");
            self.list(ui, rec, "");
        }
        let near: Vec<_> = self.nearby().into_iter().filter(|d| !d.known).collect();
        if !near.is_empty() {
            section(ui, "📡", "Encontrados na sua rede");
            self.list(ui, near, "");
        }
    }

    fn devices(&self, keep: impl Fn(&Recent) -> bool) -> Vec<Device> {
        let near = self.found.lock().unwrap();
        self.settings
            .recents
            .iter()
            .filter(|r| keep(r))
            .map(|r| Device {
                target: r.target.clone(),
                title: r.title().into(),
                platform: r.platform,
                known: true,
                favorite: r.favorite,
                nearby: near
                    .iter()
                    .any(|f| key_of(&f.id.to_string()) == key_of(&r.target)),
            })
            .collect()
    }

    fn nearby(&self) -> Vec<Device> {
        self.found
            .lock()
            .unwrap()
            .iter()
            .map(|f| {
                let target = f.id.to_string();
                let r = self.settings.recent(&target);
                Device {
                    title: r.map_or(f.name.as_str(), |r| r.title()).into(),
                    platform: Some(f.platform),
                    known: r.is_some(),
                    favorite: r.is_some_and(|r| r.favorite),
                    nearby: true,
                    target,
                }
            })
            .collect()
    }

    fn list(&mut self, ui: &mut Ui, devices: Vec<Device>, empty: &str) {
        if devices.is_empty() {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.set_max_width(420.0);
                ui.label(muted(empty));
            });
            return;
        }
        let mut act = None;
        if self.settings.list_view && ui.available_width() > 560.0 {
            for d in &devices {
                row(ui, d, &mut act);
            }
        } else {
            let ctx = ui.ctx().clone();
            grid(ui, devices.len(), |ui, i, size| {
                let d = &devices[i];
                let t = self
                    .settings
                    .thumbnails
                    .then(|| self.thumbs.get(&ctx, &d.target))
                    .flatten();
                tile(ui, size, d, t.as_ref(), &mut act);
            });
        }
        match act {
            Some(Act::Connect(t)) => self.connect(ui.ctx(), &t),
            Some(Act::Star(target, name, platform)) => {
                if self.settings.recent(&target).is_none() {
                    self.settings.remember(
                        &target,
                        &name,
                        platform.unwrap_or(Platform::Windows),
                        None,
                    );
                }
                let k = key_of(&target);
                if let Some(r) = self
                    .settings
                    .recents
                    .iter_mut()
                    .find(|r| key_of(&r.target) == k)
                {
                    r.favorite = !r.favorite;
                }
            }
            Some(Act::Rename(t)) => {
                let now = self.settings.recent(&t).map(|r| r.title().to_string());
                self.rename = Some((t, now.unwrap_or_default()));
            }
            Some(Act::Forget(t)) => {
                let k = key_of(&t);
                self.settings.recents.retain(|r| key_of(&r.target) != k);
                self.thumbs.forget(&t);
            }
            Some(Act::Copy(t)) => self.copy(ui.ctx(), &t, "Endereço copiado."),
            None => {}
        }
    }

    pub(super) fn status(&self) -> (Color32, String) {
        match self.internet {
            InternetStatus::Online => {
                return (PATINA, "Pronto para conexões de qualquer lugar.".into());
            }
            InternetStatus::Connecting if self.server != ServerStatus::Online => {
                return (
                    WARN,
                    "Pronto na sua rede local. Conectando à internet…".into(),
                );
            }
            _ => {}
        }
        match &self.server {
            ServerStatus::Off => (PATINA, "Pronto para conexões na sua rede local.".into()),
            ServerStatus::Connecting => (WARN, "Conectando ao servidor…".into()),
            ServerStatus::Online => (PATINA, "Pronto para conexões de qualquer lugar.".into()),
            ServerStatus::Failed(e) => (
                WARN,
                format!("Só na rede local: o servidor não respondeu ({e})."),
            ),
        }
    }

    /// Liga a busca na rede só enquanto alguém pode ver o resultado.
    pub(super) fn update_scan(&self, visible: bool) {
        self.scanning.store(visible, Ordering::Relaxed);
    }
}

fn section(ui: &mut Ui, icon: &str, title: &str) {
    ui.add_space(8.0);
    ui.label(muted(format!("{icon}  {title}")).size(14.0));
    let r = ui.available_rect_before_wrap();
    ui.painter().hline(
        r.x_range(),
        ui.cursor().top() - 3.0,
        Stroke::new(1.0, theme::HOVER),
    );
    ui.add_space(4.0);
}

/// Distribui `n` blocos em colunas de largura parecida.
fn grid(ui: &mut Ui, n: usize, mut add: impl FnMut(&mut Ui, usize, egui::Vec2)) {
    let gap = 8.0;
    let total = ui.available_width();
    let ideal = if total < 620.0 { 145.0 } else { 235.0 };
    let cols = ((total + gap) / (ideal + gap)).floor().max(1.0);
    let w = ((total - gap * (cols - 1.0)) / cols)
        .min(ideal * 1.45)
        .floor();
    let size = vec2(w, (w * 0.6).clamp(132.0, 160.0));
    for start in (0..n).step_by(cols as usize) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for i in start..(start + cols as usize).min(n) {
                add(ui, i, size);
            }
        });
    }
}

fn wrapped(
    ui: &Ui,
    text: &str,
    size: f32,
    color: Color32,
    width: f32,
    rows: usize,
) -> std::sync::Arc<egui::Galley> {
    let mut job =
        egui::text::LayoutJob::simple(text.into(), FontId::proportional(size), color, width);
    job.wrap.max_rows = rows;
    ui.fonts_mut(|f| f.layout_job(job))
}

#[allow(clippy::too_many_arguments)]
fn card(
    ui: &mut Ui,
    size: egui::Vec2,
    title: &str,
    text: &str,
    link: &str,
    icon: &str,
    a: Color32,
    b: Color32,
) -> bool {
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    if !ui.is_rect_visible(r) {
        return false;
    }
    let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    theme::gradient(&p, r, a, b);
    p.text(
        r.right_bottom() + vec2(6.0, 10.0),
        Align2::RIGHT_BOTTOM,
        icon,
        FontId::proportional(size.y * 0.62),
        Color32::from_white_alpha(28),
    );
    if resp.hovered() {
        p.rect_filled(r, 0.0, Color32::from_white_alpha(16));
    }
    let small = size.x < 200.0;
    let pad = if small { 10.0 } else { 14.0 };
    let w = size.x - 2.0 * pad;
    let t = wrapped(
        ui,
        title,
        if small { 14.5 } else { 16.0 },
        Color32::WHITE,
        w,
        2,
    );
    let at = r.min + vec2(pad, pad);
    let h = t.size().y;
    p.galley(at, t, Color32::WHITE);
    let body = wrapped(
        ui,
        text,
        if small { 12.5 } else { 14.0 },
        Color32::from_white_alpha(225),
        w,
        4,
    );
    p.galley(at + vec2(0.0, h + 5.0), body, Color32::WHITE);
    let g = wrapped(ui, &format!("{link} ➡"), 13.0, Color32::WHITE, w, 1);
    let gs = g.size();
    let at = r.max - vec2(pad, pad - 2.0) - gs;
    p.galley(at, g, Color32::WHITE);
    if resp.hovered() {
        p.hline(
            at.x..=at.x + gs.x,
            at.y + gs.y,
            Stroke::new(1.0, Color32::WHITE),
        );
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

fn device_menu(ui: &mut Ui, d: &Device, act: &mut Option<Act>) {
    ui.set_min_width(190.0);
    let mut item = |ui: &mut Ui, t: &str, a: Act| {
        if ui.button(t).clicked() {
            *act = Some(a);
            ui.close();
        }
    };
    item(ui, "➡  Conectar", Act::Connect(d.target.clone()));
    let star = if d.favorite {
        "☆  Tirar dos favoritos"
    } else {
        "★  Pôr nos favoritos"
    };
    item(
        ui,
        star,
        Act::Star(d.target.clone(), d.title.clone(), d.platform),
    );
    item(ui, "📋  Copiar o endereço", Act::Copy(d.target.clone()));
    if d.known {
        item(ui, "Mudar o nome", Act::Rename(d.target.clone()));
        item(ui, "Remover da lista", Act::Forget(d.target.clone()));
    }
}

fn tile(
    ui: &mut Ui,
    size: egui::Vec2,
    d: &Device,
    thumb: Option<&egui::TextureHandle>,
    act: &mut Option<Act>,
) {
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    if !ui.is_rect_visible(r) {
        return;
    }
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    let foot = Rect::from_min_max(pos2(r.left(), r.bottom() - 46.0), r.max);
    let top = Rect::from_min_max(r.min, pos2(r.right(), foot.top()));
    let (a, b) = colors(d.platform);
    theme::gradient(&p, top, a, b);
    if let Some(t) = thumb {
        // Preenche o espaço cortando as sobras, sem esticar.
        let (tw, th) = (t.resolution()[0] as f32, t.resolution()[1] as f32);
        let k = (top.width() / tw).max(top.height() / th);
        let (u, v) = (top.width() / (tw * k), top.height() / (th * k));
        let uv = Rect::from_min_size(pos2((1.0 - u) / 2.0, 0.0), vec2(u, v));
        p.image(t.id(), top, uv, Color32::WHITE);
    } else {
        p.text(
            top.center(),
            Align2::CENTER_CENTER,
            glyph(d.platform),
            FontId::proportional(42.0),
            Color32::from_white_alpha(120),
        );
    }
    p.rect_filled(
        foot,
        0.0,
        if resp.hovered() {
            theme::HOVER
        } else {
            theme::RAISED
        },
    );
    if d.nearby {
        p.circle(
            top.left_top() + vec2(13.0, 13.0),
            5.0,
            PATINA,
            Stroke::new(1.5, Color32::from_black_alpha(150)),
        );
    }
    let name = wrapped(ui, &d.title, 14.5, TEXT, size.x - 44.0, 1);
    p.galley(foot.min + vec2(9.0, 5.0), name, TEXT);
    let sub = wrapped(ui, &d.target, 12.5, MUTED, size.x - 44.0, 1);
    p.galley(foot.min + vec2(9.0, 25.0), sub, MUTED);

    let star = Rect::from_center_size(pos2(r.right() - 17.0, r.top() + 17.0), vec2(30.0, 30.0));
    let sr = ui.interact(star, resp.id.with("estrela"), Sense::click());
    p.circle_filled(star.center(), 12.0, Color32::from_black_alpha(120));
    let (g, c) = if d.favorite {
        ("★", Color32::from_rgb(0xff, 0xc9, 0x3c))
    } else {
        ("☆", Color32::WHITE)
    };
    p.text(
        star.center(),
        Align2::CENTER_CENTER,
        g,
        FontId::proportional(16.0),
        c,
    );
    let more = Rect::from_center_size(pos2(r.right() - 17.0, foot.center().y), vec2(32.0, 40.0));
    let mr = ui.interact(more, resp.id.with("mais"), Sense::click());
    for i in -1..=1 {
        p.circle_filled(
            more.center() + vec2(0.0, i as f32 * 5.5),
            1.7,
            if mr.hovered() { TEXT } else { MUTED },
        );
    }
    if sr.clicked() {
        *act = Some(Act::Star(d.target.clone(), d.title.clone(), d.platform));
    } else if resp.clicked() && !mr.clicked() {
        *act = Some(Act::Connect(d.target.clone()));
    }
    egui::Popup::menu(&mr).show(|ui| device_menu(ui, d, act));
    resp.context_menu(|ui| device_menu(ui, d, act));
}

fn row(ui: &mut Ui, d: &Device, act: &mut Option<Act>) {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = ui.painter();
    p.rect_filled(
        r,
        3.0,
        if resp.hovered() {
            theme::HOVER
        } else {
            theme::CARD
        },
    );
    let y = r.center().y;
    p.text(
        pos2(r.left() + 14.0, y),
        Align2::LEFT_CENTER,
        glyph(d.platform),
        FontId::proportional(17.0),
        TEXT,
    );
    if d.nearby {
        p.circle_filled(pos2(r.left() + 46.0, y), 4.0, PATINA);
    }
    let name = wrapped(ui, &d.title, 14.5, TEXT, r.width() * 0.45, 1);
    ui.painter()
        .galley(pos2(r.left() + 58.0, y - name.size().y / 2.0), name, TEXT);
    ui.painter().text(
        pos2(r.left() + 70.0 + r.width() * 0.45, y),
        Align2::LEFT_CENTER,
        &d.target,
        FontId::proportional(13.5),
        MUTED,
    );
    let star = Rect::from_center_size(pos2(r.right() - 22.0, y), vec2(34.0, 34.0));
    let sr = ui.interact(star, resp.id.with("estrela"), Sense::click());
    let (g, c) = if d.favorite {
        ("★", Color32::from_rgb(0xff, 0xc9, 0x3c))
    } else {
        ("☆", MUTED)
    };
    ui.painter().text(
        star.center(),
        Align2::CENTER_CENTER,
        g,
        FontId::proportional(17.0),
        c,
    );
    if sr.clicked() {
        *act = Some(Act::Star(d.target.clone(), d.title.clone(), d.platform));
    } else if resp.clicked() {
        *act = Some(Act::Connect(d.target.clone()));
    }
    resp.context_menu(|ui| device_menu(ui, d, act));
}

/// Desenha os ícones de lista e de miniaturas.
fn view_button(ui: &mut Ui, list: bool, on: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(32.0, 28.0), Sense::click());
    let color = if on || resp.hovered() {
        TEXT
    } else {
        MUTED.gamma_multiply(0.6)
    };
    let p = ui.painter();
    let c = r.center();
    for i in -1..=1 {
        let y = c.y + i as f32 * 5.5;
        if list {
            p.hline(c.x - 8.0..=c.x + 8.0, y, Stroke::new(1.8, color));
        } else {
            for j in -1..=1 {
                p.rect_filled(
                    Rect::from_center_size(pos2(c.x + j as f32 * 5.5, y), vec2(4.0, 4.0)),
                    1.0,
                    color,
                );
            }
        }
    }
    resp
}
