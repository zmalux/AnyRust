//! Interface, igual no computador e no celular.

mod chrome;
mod home;
mod keys;
mod session;
mod settings_page;
pub mod theme;
mod thumbs;

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

use anyhow::{Context as _, Result};
use anyrust_core::{
    DeviceId, HostPlatform, Identity, Node, NodeConfig, NodeEvent,
    discovery::Found,
    internet::Relays,
    node::{InternetStatus, ServerStatus},
    protocol::{DEFAULT_PORT, Perms},
    viewer::{Entry, Phase},
};
use eframe::egui::{self, Align2, RichText, UserAttentionType, ViewportCommand, vec2};
use tokio::sync::oneshot;

use crate::{
    settings::{Settings, Trusted, key_of},
    shell::{Shell, Typed},
};
use home::HomeTab;
use session::{Outcome, SessionView};
use settings_page::Section;
use thumbs::Thumbs;

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Home,
    Settings(Section),
}

#[derive(Clone, Copy)]
enum Help {
    Connect,
    Gestures,
}

/// Pedido de conexão esperando resposta.
struct Request {
    name: String,
    id: String,
    knows_password: bool,
    perms: Perms,
    reply: oneshot::Sender<Option<Perms>>,
}

pub struct App {
    // Antes do runtime: as tarefas dele usam o nó.
    node: Arc<Node>,
    rt: tokio::runtime::Runtime,
    events: mpsc::Receiver<NodeEvent>,
    shell: Arc<dyn Shell>,
    dir: PathBuf,
    settings: Settings,
    saved: Settings,
    server: ServerStatus,
    internet: InternetStatus,
    server_draft: String,
    #[cfg(windows)]
    startup: Option<crate::desktop::startup::Startup>,
    password_draft: String,
    approval: Option<Request>,
    /// Quem está vendo este aparelho agora, e o que pode fazer.
    guest: Option<(String, Perms)>,
    notice: Option<(std::time::Instant, String)>,
    sessions: Vec<SessionView>,
    /// Aba aberta; `None` é a tela inicial.
    active: Option<usize>,
    page: Page,
    tab: HomeTab,
    found: Arc<Mutex<Vec<Found>>>,
    scanning: Arc<AtomicBool>,
    thumbs: Thumbs,
    help: Option<Help>,
    rename: Option<(String, String)>,
    focus_address: bool,
    target: String,
    connect_error: Option<String>,
    keyboard_shown: bool,
    immersive: bool,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        platform: Arc<dyn HostPlatform>,
        shell: Arc<dyn Shell>,
        dir: PathBuf,
        default_name: String,
    ) -> Result<Self> {
        theme::apply(&cc.egui_ctx, cfg!(target_os = "android"));
        let mut settings = Settings::load(&dir);
        if settings.name.is_empty() {
            settings.name = default_name;
        }
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(3)
            .enable_all()
            .build()?;
        let (tx, events) = mpsc::channel();
        let ctx = cc.egui_ctx.clone();
        let _in_runtime = rt.enter();
        let node = Node::start(
            NodeConfig {
                identity: Identity::load_or_create(&dir.join("identity.bin"))
                    .context("não foi possível abrir a identidade deste aparelho")?,
                name: settings.name.clone(),
                password: settings.fixed_password.clone(),
                server: Some(settings.server.clone()),
                port: DEFAULT_PORT,
                sharing: settings.sharing,
                ask_approval: settings.ask_approval,
                interactive: settings.interactive,
                discoverable: settings.discoverable,
                perms: settings.perms,
                trusted: settings
                    .trusted
                    .iter()
                    .map(|t| t.fingerprint.clone())
                    .collect(),
                internet: settings.internet,
                relays: Relays::Public,
                force_relay: std::env::var_os("ANYRUST_FORCE_RELAY").is_some(),
            },
            platform,
            move |e| {
                // Com o app em segundo plano, a tela não é desenhada: quem
                // avisa é o Android.
                #[cfg(target_os = "android")]
                match &e {
                    NodeEvent::ApprovalNeeded { name, .. } => crate::android::alert(Some(name)),
                    NodeEvent::ApprovalClosed => crate::android::alert(None),
                    _ => {}
                }
                let _ = tx.send(e);
                ctx.request_repaint();
            },
        )?;
        let found = Arc::new(Mutex::new(Vec::new()));
        let scanning = Arc::new(AtomicBool::new(true));
        rt.spawn({
            let (node, found, on) = (Arc::downgrade(&node), found.clone(), scanning.clone());
            let ctx = cc.egui_ctx.clone();
            async move {
                loop {
                    if on.load(Ordering::Relaxed) {
                        let Some(n) = node.upgrade() else { return };
                        let now = n.scan(Duration::from_millis(1200)).await;
                        drop(n);
                        let mut f = found.lock().unwrap();
                        if *f != now {
                            *f = now;
                            ctx.request_repaint();
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        });
        drop(_in_runtime);
        Ok(Self {
            node,
            rt,
            events,
            shell,
            thumbs: Thumbs::new(&dir),
            dir,
            server: ServerStatus::Off,
            internet: InternetStatus::Off,
            server_draft: settings.server.clone(),
            #[cfg(windows)]
            startup: None,
            password_draft: settings.fixed_password.clone(),
            saved: settings.clone(),
            settings,
            approval: None,
            guest: None,
            notice: None,
            sessions: Vec::new(),
            active: None,
            page: Page::Home,
            tab: HomeTab::Start,
            found,
            scanning,
            help: None,
            rename: None,
            focus_address: false,
            target: String::new(),
            connect_error: None,
            keyboard_shown: false,
            immersive: false,
        })
    }

    fn on_event(&mut self, ctx: &egui::Context, e: NodeEvent) {
        // Quem está no aparelho precisa ver o pedido e saber da sessão, mesmo
        // com a janela minimizada.
        let show = || {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(
                UserAttentionType::Critical,
            ));
        };
        match e {
            NodeEvent::Server(s) => self.server = s,
            NodeEvent::Internet(s) => self.internet = s,
            NodeEvent::ApprovalNeeded {
                peer,
                name,
                knows_password,
                reply,
            } => {
                self.approval = Some(Request {
                    name,
                    id: peer.to_string(),
                    knows_password,
                    perms: self.settings.perms,
                    reply,
                });
                show();
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            NodeEvent::ApprovalClosed => self.approval = None,
            NodeEvent::WrongPassword { .. } => {
                self.notify("Alguém tentou entrar com a senha errada.");
            }
            NodeEvent::Trusted { fingerprint, name } => {
                self.settings
                    .trusted
                    .retain(|t| t.fingerprint != fingerprint);
                self.settings.trusted.push(Trusted { fingerprint, name });
            }
            NodeEvent::SessionStarted { name, perms, .. } => {
                self.guest = Some((name, perms));
                show();
            }
            NodeEvent::SessionEnded { name } => {
                self.guest = None;
                self.notify(&format!("{name} saiu."));
            }
            NodeEvent::FileReceived { path } => {
                self.notify(&format!("Arquivo recebido em {}", path.display()));
            }
        }
    }

    fn notify(&mut self, t: &str) {
        self.notice = Some((std::time::Instant::now(), t.into()));
    }

    fn copy(&mut self, ctx: &egui::Context, text: &str, done: &str) {
        ctx.copy_text(text.into());
        self.shell.copy(text);
        self.notify(done);
    }

    fn open_session(&self, ctx: &egui::Context, target: &str) -> Result<SessionView> {
        let ctx = ctx.clone();
        let entry = Entry {
            known: self
                .settings
                .recent(target)
                .and_then(|r| r.fingerprint.clone()),
            ..Entry::default()
        };
        let v = self
            .node
            .connect(target, entry, self.settings.quality, move || {
                ctx.request_repaint();
            })?;
        let mut s = SessionView::new(v, target.into(), self.settings.direct_touch);
        s.alias = self
            .settings
            .recent(target)
            .map(|r| r.alias.clone())
            .unwrap_or_default();
        Ok(s)
    }

    fn connect(&mut self, ctx: &egui::Context, target: &str) {
        self.connect_error = None;
        // IDs aparecem sempre agrupados, como na tela do outro aparelho.
        let target = &target
            .parse::<DeviceId>()
            .map_or(target.to_string(), |id| id.to_string());
        // Um aparelho já aberto volta para a aba dele.
        let same = |s: &SessionView| key_of(&s.target) == key_of(target);
        if let Some(i) = self.sessions.iter().position(same) {
            if !matches!(self.sessions[i].viewer.phase(), Phase::Ended(_)) {
                self.open_tab(i);
                return;
            }
            self.close_tab(i);
        }
        match self.open_session(ctx, target) {
            Ok(s) => {
                self.sessions.push(s);
                self.open_tab(self.sessions.len() - 1);
                self.target.clear();
            }
            Err(e) => self.connect_error = Some(format!("{e:#}")),
        }
    }

    fn go_home(&mut self) {
        if let Some(s) = self.active.take().and_then(|i| self.sessions.get_mut(i)) {
            s.blur(&*self.shell);
            if let (true, Some(t)) = (self.settings.thumbnails, &s.thumb) {
                self.thumbs.save(&s.target, t);
            }
        }
        self.shell.show_keyboard(false);
        self.keyboard_shown = false;
        self.page = Page::Home;
        self.focus_address = cfg!(not(target_os = "android"));
    }

    fn open_tab(&mut self, i: usize) {
        if self.active != Some(i) {
            self.go_home();
            self.focus_address = false;
            self.active = Some(i);
        }
    }

    fn close_tab(&mut self, i: usize) {
        let s = self.sessions.remove(i);
        s.viewer.close();
        self.keep_thumb(&s);
        self.shell.show_keyboard(false);
        self.keyboard_shown = false;
        self.active = match self.active {
            Some(a) if a == i => None,
            Some(a) if a > i => Some(a - 1),
            a => a,
        };
    }

    fn keep_thumb(&mut self, s: &SessionView) {
        if let (true, Some(t)) = (self.settings.thumbnails, &s.thumb) {
            self.thumbs.save(&s.target, t);
        }
    }

    fn save_if_changed(&mut self) {
        if self.settings != self.saved {
            self.settings.save(&self.dir);
            self.saved = self.settings.clone();
        }
    }

    fn windows(&mut self, ctx: &egui::Context) {
        self.approval_window(ctx);
        self.help_window(ctx);
        if let Some((target, name)) = &mut self.rename {
            let mut done = false;
            let mut save = false;
            let m = egui::Modal::new(egui::Id::unique("renomear"))
                .frame(theme::modal())
                .show(ctx, |ui| {
                    theme::modal_width(ui, 320.0);
                    ui.heading("Nome na sua lista");
                    let r = ui.add(theme::field(name, "Nome"));
                    save |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.horizontal(|ui| {
                        save |= theme::primary(ui, true, "Salvar").clicked();
                        done |= ui.button("Cancelar").clicked();
                    });
                });
            if save {
                let k = key_of(target);
                if let Some(r) = self
                    .settings
                    .recents
                    .iter_mut()
                    .find(|r| key_of(&r.target) == k)
                {
                    r.alias = name.trim().into();
                }
            }
            if save || done || m.should_close() {
                self.rename = None;
            }
        }
        if let Some((at, text)) = &self.notice {
            if at.elapsed().as_secs() < 6 {
                egui::Area::new(egui::Id::unique("notificação"))
                    .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -20.0))
                    .interactable(false)
                    .show(ctx, |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| ui.label(text));
                    });
                ctx.request_repaint_after(Duration::from_secs(1));
            } else {
                self.notice = None;
            }
        }
    }

    fn approval_window(&mut self, ctx: &egui::Context) {
        let Some(q) = &mut self.approval else { return };
        let mut answer = None;
        egui::Modal::new(egui::Id::unique("pedido")).frame(theme::modal()).show(ctx, |ui| {
            theme::modal_width(ui, 400.0);
            ui.horizontal(|ui| {
                chrome::logo(ui, 22.0);
                ui.heading("Pedido de conexão");
            });
            ui.add_space(4.0);
            ui.label(RichText::new(&q.name).size(21.0).strong());
            ui.label(RichText::new(&q.id).size(16.0).color(theme::RUST));
            let why = if q.knows_password {
                "Sabe a senha e quer ver este aparelho."
            } else {
                "Quer ver este aparelho. O nome é informado por quem pede: só aceite se você estiver esperando."
            };
            ui.label(theme::muted(why));
            ui.add_space(6.0);
            settings_page::perm_boxes(ui, &mut q.perms);
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let ok = egui::Button::new(RichText::new("Aceitar").strong().color(egui::Color32::BLACK))
                    .fill(theme::PATINA)
                    .min_size(vec2(120.0, 36.0));
                if ui.add(ok).clicked() {
                    answer = Some(Some(q.perms));
                }
                if ui.add(egui::Button::new("Recusar").min_size(vec2(120.0, 36.0))).clicked() {
                    answer = Some(None);
                }
            });
        });
        if let Some(a) = answer
            && let Some(q) = self.approval.take()
        {
            // No Android, falta a autorização do sistema para mostrar a tela.
            if a.is_some() && self.shell.permissions().is_some_and(|p| !p.capture) {
                self.shell.request_capture();
            }
            let _ = q.reply.send(a);
        }
    }

    fn help_window(&mut self, ctx: &egui::Context) {
        let Some(h) = self.help else { return };
        let mut close = false;
        let m = egui::Modal::new(egui::Id::unique("ajuda")).frame(theme::modal()).show(ctx, |ui| {
            theme::modal_width(ui, 460.0);
            let (title, lines): (_, &[(&str, &str)]) = match h {
                Help::Connect => ("Como se conectar", &[
                    ("1.", "Abra o AnyRust nos dois aparelhos."),
                    ("2.", "Digite o ID do outro na barra de cima e aperte Enter."),
                    ("3.", "A pessoa do outro lado aceita. Se o aparelho tiver senha, você pode digitá-la em vez de esperar."),
                    ("4.", "Para entrar sempre sem digitar, marque “Não pedir mais a senha”."),
                ]),
                Help::Gestures => ("Gestos no celular", &[
                    ("Um dedo", "move o cursor, como num touchpad"),
                    ("Toque", "clica onde está o cursor"),
                    ("Segurar e mover", "arrasta"),
                    ("Dois dedos, um toque", "botão direito"),
                    ("Dois dedos deslizando", "rola a página"),
                    ("Pinça", "amplia a imagem"),
                    ("Botão flutuante", "abre teclado, teclas especiais e opções; dá para arrastá-lo"),
                ]),
            };
            ui.heading(title);
            for (k, v) in lines {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(*k).strong().color(theme::RUST));
                    ui.label(*v);
                });
            }
            ui.add_space(6.0);
            close = theme::primary(ui, true, "Entendi").clicked();
        });
        if close || m.should_close() {
            self.help = None;
        }
    }

    fn guest_banner(&mut self, ui: &mut egui::Ui) {
        let mut refused = false;
        let Some((name, perms)) = &mut self.guest else {
            return;
        };
        egui::Panel::top("visita")
            .frame(
                egui::Frame::new()
                    .fill(theme::RUST)
                    .inner_margin(egui::Margin::symmetric(14, 6)),
            )
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().interact_size.y = 28.0;
                    ui.spacing_mut().button_padding = vec2(10.0, 5.0);
                    ui.label(
                        RichText::new(format!("{name} está conectado a este aparelho"))
                            .color(theme::ON_RUST)
                            .strong(),
                    );
                    let (changed, no) = settings_page::perm_toggles(ui, perms);
                    refused = no;
                    if changed {
                        self.node.set_perms(*perms);
                    }
                    let stop = egui::Button::new(RichText::new("Encerrar").color(theme::TEXT))
                        .fill(theme::ON_RUST);
                    if ui.add(stop).clicked() {
                        self.node.end_session();
                    }
                });
            });
        if refused {
            self.notify("Para liberar de novo, bloqueie o Controle antes.");
        }
    }

    /// A aba aberta, se nela a imagem remota estiver na tela.
    fn live(&self) -> Option<&SessionView> {
        self.active
            .and_then(|i| self.sessions.get(i))
            .filter(|s| s.is_live())
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        while let Ok(e) = self.events.try_recv() {
            self.on_event(ctx, e);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // O `Ui` raiz ocupa a tela toda, até por baixo do relógio e do teclado.
        let live = self.live().is_some();
        let edge = if live {
            egui::Color32::BLACK
        } else {
            theme::BG
        };
        ui.painter().rect_filled(ctx.viewport_rect(), 0.0, edge);
        let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(ctx.content_rect()));
        if self.immersive != live {
            self.immersive = live;
            self.shell.immersive(live);
        }
        let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        // Na borda, o clique redimensiona a janela e não pode ir para a sessão.
        let edge = !full && chrome::resize_edges(&ctx);
        if !full && !(live && cfg!(target_os = "android")) {
            self.title_bar(ui);
        }
        self.guest_banner(ui);
        if let Some(i) = self.active {
            let s = &mut self.sessions[i];
            let out = s.show(ui, &*self.shell, edge);
            self.settings.direct_touch = s.direct_touch();
            if let (false, Some(info)) = (s.remembered, s.viewer.info()) {
                s.remembered = true;
                let print = s.viewer.fingerprint();
                self.settings
                    .remember(&s.target, &info.name, info.platform, print);
            }
            match out {
                Outcome::Stay => {}
                Outcome::Home => self.go_home(),
                Outcome::Leave => {
                    self.close_tab(i);
                    ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                }
                Outcome::Retry => {
                    let t = self.sessions[i].target.clone();
                    self.close_tab(i);
                    self.connect(&ctx, &t);
                }
            }
        } else {
            self.home(ui);
        }
        self.update_scan(self.active.is_none() && ctx.input(|i| i.focused));
        if self.live().is_none() {
            // O teclado do celular acompanha o foco nos campos de texto.
            let want = ctx.egui_wants_keyboard_input();
            if want != self.keyboard_shown {
                self.keyboard_shown = want;
                self.shell.show_keyboard(want);
            }
        } else if self.keyboard_shown {
            self.keyboard_shown = false;
            self.shell.show_keyboard(false);
        }
        self.windows(&ctx);
        self.save_if_changed();
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let (mut top, bottom) = self.shell.insets();
        if self.immersive {
            // As barras do sistema estão escondidas.
            top = 0;
        }
        if (top, bottom) != (0, 0) || raw.safe_area_insets.is_some() {
            let k = ctx.pixels_per_point().max(0.1);
            raw.safe_area_insets = Some(egui::SafeAreaInsets(egui::epaint::MarginF32 {
                left: 0.0,
                right: 0.0,
                top: top as f32 / k,
                bottom: bottom as f32 / k,
            }));
        }
        if self.live().is_some() {
            // Vai para o outro aparelho, não para a nossa interface.
            return;
        }
        for t in self.shell.take_typed() {
            let key = match t {
                Typed::Text(t) => {
                    raw.events.push(egui::Event::Text(t));
                    continue;
                }
                Typed::Backspace => egui::Key::Backspace,
                Typed::Enter => egui::Key::Enter,
            };
            for pressed in [true, false] {
                raw.events.push(egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
            }
        }
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        for s in std::mem::take(&mut self.sessions) {
            s.viewer.close();
            self.keep_thumb(&s);
        }
        self.save_if_changed();
        self.node.end_session();
        // Dá tempo de o outro lado saber que acabou.
        self.rt
            .block_on(tokio::time::sleep(Duration::from_millis(80)));
    }
}
