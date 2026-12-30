//! Interface, igual no computador e no celular.

mod home;
mod keys;
mod session;
pub mod theme;

use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
};

use anyhow::{Context as _, Result};
use anyrust_core::{
    HostPlatform, Identity, Node, NodeConfig, NodeEvent, auth, node::ServerStatus,
    protocol::DEFAULT_PORT,
};
use eframe::egui::{self, Align2, RichText, UserAttentionType, ViewportCommand, vec2};
use tokio::sync::oneshot;

use crate::{
    settings::Settings,
    shell::{Permissions, Shell, Typed},
};
use session::{Outcome, SessionView};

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
    server_draft: String,
    password_draft: String,
    approval: Option<(String, oneshot::Sender<bool>)>,
    /// Quem está vendo este aparelho agora.
    guest: Option<String>,
    notice: Option<(std::time::Instant, String)>,
    wrong_passwords: u32,
    session: Option<SessionView>,
    target: String,
    password: String,
    connect_error: Option<String>,
    show_settings: bool,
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
                password: password_of(&settings),
                server: Some(settings.server.clone()),
                port: DEFAULT_PORT,
                sharing: settings.sharing,
                ask_approval: settings.ask_approval,
                force_relay: std::env::var_os("ANYRUST_FORCE_RELAY").is_some(),
            },
            platform,
            move |e| {
                let _ = tx.send(e);
                ctx.request_repaint();
            },
        )?;
        drop(_in_runtime);
        Ok(Self {
            node,
            rt,
            events,
            shell,
            dir,
            server: ServerStatus::Off,
            server_draft: settings.server.clone(),
            password_draft: settings.fixed_password.clone(),
            saved: settings.clone(),
            settings,
            approval: None,
            guest: None,
            notice: None,
            wrong_passwords: 0,
            session: None,
            target: String::new(),
            password: String::new(),
            connect_error: None,
            show_settings: false,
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
            NodeEvent::ApprovalNeeded { name, reply, .. } => {
                self.approval = Some((name, reply));
                show();
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            NodeEvent::ApprovalClosed => self.approval = None,
            NodeEvent::WrongPassword { .. } => {
                self.wrong_passwords += 1;
                // Uma senha temporária sob ataque deixa de valer.
                if self.wrong_passwords >= auth::Throttle::MAX_FAILURES
                    && self.settings.fixed_password.is_empty()
                {
                    self.wrong_passwords = 0;
                    self.node.set_password(auth::random_password());
                    self.notify("Alguém errou a senha várias vezes. Ela foi trocada.");
                }
            }
            NodeEvent::SessionStarted { name, .. } => {
                self.wrong_passwords = 0;
                self.guest = Some(name);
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

    fn connect(&mut self, ctx: &egui::Context, target: String, password: String) {
        let ctx = ctx.clone();
        let r = self
            .node
            .connect(&target, &password, self.settings.quality, move || {
                ctx.request_repaint();
            });
        match r {
            Ok(v) => {
                self.connect_error = None;
                self.session = Some(SessionView::new(
                    v,
                    target,
                    password,
                    self.settings.direct_touch,
                ));
            }
            Err(e) => self.connect_error = Some(format!("{e:#}")),
        }
    }

    fn save_if_changed(&mut self) {
        if self.settings != self.saved {
            self.settings.save(&self.dir);
            self.saved = self.settings.clone();
        }
    }

    fn windows(&mut self, ctx: &egui::Context) {
        if let Some((name, _)) = &self.approval {
            let mut answer = None;
            egui::Modal::new(egui::Id::unique("pedido")).show(ctx, |ui| {
                ui.set_max_width(360.0);
                ui.heading("Pedido de acesso");
                ui.label(format!(
                    "“{name}” sabe a senha e quer ver e controlar este aparelho."
                ));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if theme::primary(ui, true, "Permitir").clicked() {
                        answer = Some(true);
                    }
                    if ui.button("Recusar").clicked() {
                        answer = Some(false);
                    }
                });
            });
            if let Some(a) = answer
                && let Some((_, reply)) = self.approval.take()
            {
                let _ = reply.send(a);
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
                ctx.request_repaint_after(std::time::Duration::from_secs(1));
            } else {
                self.notice = None;
            }
        }
    }

    fn guest_banner(&mut self, ui: &mut egui::Ui) {
        let Some(name) = &self.guest else { return };
        egui::Panel::top("visita")
            .frame(
                egui::Frame::new()
                    .fill(theme::RUST)
                    .inner_margin(egui::Margin::symmetric(14, 8)),
            )
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("{name} está vendo e controlando este aparelho"))
                            .color(theme::ON_RUST)
                            .strong(),
                    );
                    let stop = egui::Button::new(RichText::new("Encerrar").color(theme::TEXT))
                        .fill(theme::ON_RUST);
                    if ui.add(stop).clicked() {
                        self.node.end_session();
                    }
                });
            });
    }

    fn permissions(&self) -> Option<Permissions> {
        self.shell.permissions()
    }
}

fn password_of(s: &Settings) -> String {
    if s.fixed_password.is_empty() {
        auth::random_password()
    } else {
        s.fixed_password.clone()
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
        let edge = if self.session.is_some() { theme::CARD } else { theme::BG };
        ui.painter().rect_filled(ctx.viewport_rect(), 0.0, edge);
        let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(ctx.content_rect()));
        if self.immersive != self.session.is_some() {
            self.immersive = !self.immersive;
            self.shell.immersive(self.immersive);
        }
        self.guest_banner(ui);
        if let Some(s) = &mut self.session {
            let out = s.show(ui, &*self.shell);
            self.settings.direct_touch = s.direct_touch();
            self.settings.quality = s.viewer.quality();
            if let (false, Some(i)) = (s.remembered, s.viewer.info()) {
                s.remembered = true;
                let t = s.target.clone();
                self.settings.remember(&t, &i.name);
            }
            match out {
                Outcome::Stay => {}
                Outcome::Leave => {
                    self.session = None;
                    self.password.clear();
                    ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                }
                Outcome::Retry => {
                    let s = self.session.take().expect("acabou de ser usada");
                    self.connect(&ctx, s.target, s.password);
                }
            }
        } else {
            self.home(ui);
            // O teclado do celular acompanha o foco nos campos de texto.
            let want = ctx.egui_wants_keyboard_input();
            if want != self.keyboard_shown {
                self.keyboard_shown = want;
                self.shell.show_keyboard(want);
            }
        }
        self.windows(&ctx);
        self.save_if_changed();
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let (top, bottom) = self.shell.insets();
        if (top, bottom) != (0, 0) || raw.safe_area_insets.is_some() {
            let k = ctx.pixels_per_point().max(0.1);
            raw.safe_area_insets = Some(egui::SafeAreaInsets(egui::epaint::MarginF32 {
                left: 0.0,
                right: 0.0,
                top: top as f32 / k,
                bottom: bottom as f32 / k,
            }));
        }
        if self.session.is_some() {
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
        self.node.end_session();
        // Dá tempo de o outro lado saber que acabou.
        self.rt
            .block_on(tokio::time::sleep(std::time::Duration::from_millis(80)));
    }
}
