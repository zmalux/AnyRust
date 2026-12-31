//! Configurações, em seções como num programa de verdade.

use anyrust_core::{
    node::ServerStatus,
    protocol::{Perms, Quality},
};
use eframe::egui::{self, RichText, Ui};

use super::{
    App, Page,
    theme::{self, PATINA, RUST, WARN, field, muted},
};

#[derive(Clone, Copy, PartialEq)]
pub enum Section {
    General,
    Security,
    Privacy,
    Display,
}

const SECTIONS: [(Section, &str, &str); 4] = [
    (Section::General, "⚙", "Geral e conexão"),
    (Section::Security, "🔒", "Segurança"),
    (Section::Privacy, "👁", "Privacidade"),
    (Section::Display, "🖥", "Imagem"),
];

impl App {
    pub(super) fn settings_page(&mut self, ui: &mut Ui, now: Section) {
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            if ui.button("Voltar").clicked() {
                self.page = Page::Home;
            }
            ui.label(RichText::new("Configurações").size(20.0));
        });
        ui.add_space(6.0);
        let wide = ui.available_width() > 640.0;
        let pick = |ui: &mut Ui, page: &mut Page| {
            for (s, icon, name) in SECTIONS {
                if ui
                    .selectable_label(s == now, format!("{icon}  {name}"))
                    .clicked()
                {
                    *page = Page::Settings(s);
                }
            }
        };
        if wide {
            egui::Panel::left("seções")
                .exact_size(200.0)
                .resizable(false)
                .frame(egui::Frame::new())
                .show_separator_line(false)
                .show(ui, |ui| {
                    ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                        pick(ui, &mut self.page);
                    });
                });
        } else {
            ui.horizontal_wrapped(|ui| pick(ui, &mut self.page));
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().inner_margin(egui::Margin {
                left: if wide { 18 } else { 0 },
                ..Default::default()
            }))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        ui.set_max_width((ui.available_width() - 10.0).min(680.0));
                        match now {
                            Section::General => self.general(ui),
                            Section::Security => self.security(ui),
                            Section::Privacy => self.privacy(ui),
                            Section::Display => self.display(ui),
                        }
                        ui.add_space(24.0);
                    });
            });
    }

    fn general(&mut self, ui: &mut Ui) {
        theme::card(ui, |ui| {
            ui.heading("Nome deste aparelho");
            ui.label(muted(
                "É o que aparece para quem você acessar ou para quem acessar você.",
            ));
            if ui.add(field(&mut self.settings.name, "Meu PC")).changed() {
                self.node.set_name(self.settings.name.clone());
            }
        });
        theme::card(ui, |ui| {
            ui.heading("Acesso pela internet");
            if ui
                .checkbox(
                    &mut self.settings.internet,
                    "Conectar com aparelhos em outras redes, só com o ID",
                )
                .changed()
            {
                self.node.set_internet(self.settings.internet);
            }
            ui.label(muted("Os aparelhos se ligam direto quando dá. Quando não dá, os dados passam cifrados pelos servidores públicos do iroh, que veem os endereços IP e o volume, mas não a tela, a senha nem o que você digita. Deixe ligado nos dois aparelhos."));
            let (color, text) = self.status();
            ui.label(RichText::new(text).color(color));
        });
        theme::card(ui, |ui| {
            ui.heading("Servidor próprio (opcional)");
            ui.label(muted("Só para quem prefere usar o próprio servidor AnyRust, em um computador com IP público. Os dois aparelhos usam o mesmo."));
            ui.add(field(
                &mut self.server_draft,
                "exemplo.com ou 203.0.113.5:21710",
            ));
            let new = self.server_draft.trim().to_string();
            if theme::primary(ui, new != self.settings.server, "Aplicar").clicked() {
                self.settings.server = new.clone();
                self.node.set_server(Some(new));
            }
            let (color, text) = match &self.server {
                ServerStatus::Off => return,
                ServerStatus::Connecting => (WARN, "Conectando ao servidor…".to_string()),
                ServerStatus::Online => (PATINA, "Servidor conectado.".to_string()),
                ServerStatus::Failed(e) => (WARN, format!("O servidor não respondeu ({e}).")),
            };
            ui.label(RichText::new(text).color(color));
        });
        #[cfg(windows)]
        self.startup_card(ui);
        #[cfg(windows)]
        theme::card(ui, |ui| {
            ui.heading("Janelas de administrador");
            ui.checkbox(
                &mut self.settings.admin,
                "Abrir o AnyRust como administrador",
            );
            ui.label(muted("O Windows só deixa clicar em janelas de administrador, como o Gerenciador de Tarefas e algumas barras de tarefas, se o AnyRust também for. Vale na próxima vez que ele abrir. Para enviar arquivos assim, use ☰ Opções, porque o Windows bloqueia arrastar até a janela."));
            if !crate::desktop::is_elevated() {
                ui.label(RichText::new("Agora ele está aberto sem essa permissão.").color(WARN));
            }
        });
        ui.label(
            muted(format!(
                "AnyRust {}. Porta UDP {}.",
                env!("CARGO_PKG_VERSION"),
                self.node.port()
            ))
            .small(),
        );
    }

    #[cfg(windows)]
    fn startup_card(&mut self, ui: &mut Ui) {
        use crate::desktop::startup::{self, Startup};
        theme::card(ui, |ui| {
            ui.heading("Início do Windows");
            let now = *self.startup.get_or_insert_with(startup::state);
            let mut on = now != Startup::Off;
            // Quem está controlando não deixa o acesso ligado para depois.
            let free = self.guest.is_none();
            let text = "Abrir o AnyRust junto com o Windows";
            if ui
                .add_enabled(free, egui::Checkbox::new(&mut on, text))
                .changed()
            {
                if let Err(e) = startup::set(on) {
                    self.notify(&format!("Não foi possível mudar: {e:#}"));
                }
                self.startup = None;
            }
            ui.label(muted(
                "Ele abre minimizado quando você entra na sua conta, pronto para receber conexões.",
            ));
            if !free {
                ui.label(muted("Travado durante a sessão."));
            } else if now == Startup::Plain && self.settings.admin {
                ui.label(RichText::new("Assim ele abre sem ser administrador, para não pedir a permissão toda vez. Para abrir já com ela, use o AnyRust instalado, abra como administrador e ligue esta opção de novo.").color(WARN));
            }
        });
    }

    fn security(&mut self, ui: &mut Ui) {
        if self.guest.is_some() {
            // Quem controla este aparelho não pode deixar uma porta aberta
            // para voltar depois.
            theme::card(ui, |ui| {
                ui.heading("Bloqueado durante a sessão");
                ui.label("Encerre a sessão para mudar a senha, as permissões e quem pode entrar.");
            });
            return;
        }
        theme::card(ui, |ui| {
            ui.heading("Acesso a este aparelho");
            let s = &mut self.settings;
            if ui
                .checkbox(&mut s.sharing, "Permitir conexões a este aparelho")
                .changed()
            {
                self.node.set_sharing(s.sharing);
            }
            ui.add_enabled_ui(s.sharing, |ui| {
                if ui
                    .checkbox(
                        &mut s.interactive,
                        "Aceitar pedidos sem senha (você aprova cada um na tela)",
                    )
                    .changed()
                {
                    self.node.set_interactive(s.interactive);
                }
            });
        });
        theme::card(ui, |ui| {
            ui.heading("Acesso com senha");
            ui.label(muted("Para entrar quando não há ninguém por perto. Sem senha definida, só entra quem você aceitar."));
            ui.add(field(&mut self.password_draft, "pelo menos 8 caracteres").password(true));
            let len = self.password_draft.chars().count();
            let changed = self.password_draft != self.settings.fixed_password;
            ui.horizontal(|ui| {
                if theme::primary(ui, changed && len >= 8, "Salvar senha").clicked() {
                    self.set_password(self.password_draft.clone());
                    self.notify("Senha salva.");
                }
                if !self.settings.fixed_password.is_empty()
                    && ui.button("Remover a senha").clicked()
                {
                    self.password_draft.clear();
                    self.set_password(String::new());
                }
            });
            if changed && len > 0 && len < 8 {
                ui.label(RichText::new("Use pelo menos 8 caracteres.").color(WARN));
            } else if !changed && len > 0 {
                ui.label(RichText::new("A senha está ativa.").color(PATINA));
            }
            if ui
                .checkbox(
                    &mut self.settings.ask_approval,
                    "Pedir a sua aprovação mesmo com a senha certa",
                )
                .changed()
            {
                self.node.set_ask_approval(self.settings.ask_approval);
            }
            let n = self.settings.trusted.len();
            if n > 0 {
                ui.separator();
                ui.label("Entram sem digitar a senha:");
                let mut remove = None;
                for (i, t) in self.settings.trusted.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(&t.name);
                        if ui.button("Remover").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    self.settings.trusted.remove(i);
                    self.push_trusted();
                }
                ui.label(muted("Trocar a senha também tira todos desta lista.").small());
            }
        });
        theme::card(ui, |ui| {
            ui.heading("O que quem se conecta pode fazer");
            ui.label(muted("Vale para as próximas sessões. Durante uma sessão, dá para mudar na faixa do topo."));
            if perm_boxes(ui, &mut self.settings.perms) {
                self.node.set_default_perms(self.settings.perms);
            }
        });
    }

    fn set_password(&mut self, p: String) {
        self.settings.fixed_password = p.clone();
        self.node.set_password(p);
        // Quem entrou com a senha antiga precisa da nova.
        self.settings.trusted.clear();
        self.push_trusted();
    }

    pub(super) fn push_trusted(&self) {
        let t = self.settings.trusted.iter().map(|t| t.fingerprint.clone());
        self.node.set_trusted(t.collect());
    }

    fn privacy(&mut self, ui: &mut Ui) {
        theme::card(ui, |ui| {
            ui.heading("Na sua rede");
            if ui
                .checkbox(
                    &mut self.settings.discoverable,
                    "Aparecer em “Encontrados” para outros aparelhos da rede",
                )
                .changed()
            {
                self.node.set_discoverable(self.settings.discoverable);
            }
            ui.label(muted("Mostra só o nome e o ID deste aparelho. Entrar continua dependendo de você aceitar ou da senha."));
        });
        theme::card(ui, |ui| {
            ui.heading("Neste aparelho");
            if ui
                .checkbox(
                    &mut self.settings.thumbnails,
                    "Guardar uma miniatura da última tela de cada sessão",
                )
                .changed()
                && !self.settings.thumbnails
            {
                self.thumbs.clear();
            }
            let any = self.settings.recents.iter().any(|r| !r.favorite);
            if ui
                .add_enabled(any, egui::Button::new("Limpar as sessões recentes"))
                .clicked()
            {
                for r in self.settings.recents.iter().filter(|r| !r.favorite) {
                    self.thumbs.forget(&r.target);
                }
                self.settings.recents.retain(|r| r.favorite);
            }
        });
    }

    fn display(&mut self, ui: &mut Ui) {
        theme::card(ui, |ui| {
            ui.heading("Qualidade inicial das sessões");
            for (q, name, text) in [
                (
                    Quality::Fast,
                    "Mais rápida",
                    "Até 720p. Para redes lentas ou jogos.",
                ),
                (Quality::Balanced, "Equilibrada", "Até 1080p."),
                (
                    Quality::Sharp,
                    "Mais nítida",
                    "Resolução original. Pede uma rede boa.",
                ),
            ] {
                if ui.radio(self.settings.quality == q, name).clicked() {
                    self.settings.quality = q;
                }
                ui.label(muted(text).small());
            }
        });
    }
}

pub(super) fn perm_boxes(ui: &mut Ui, p: &mut Perms) -> bool {
    let mut c = ui
        .checkbox(&mut p.control, "Controlar o mouse e o teclado")
        .changed();
    c |= ui
        .checkbox(&mut p.clipboard, "Usar a área de transferência")
        .changed();
    c |= ui.checkbox(&mut p.files, "Enviar arquivos").changed();
    c
}

/// Botões de ligar e desligar para a faixa de quem está sendo acessado.
/// O segundo valor diz que uma permissão não pôde ser devolvida.
pub(super) fn perm_toggles(ui: &mut Ui, p: &mut Perms) -> (bool, bool) {
    let guest_controls = p.control;
    let (mut changed, mut refused) = (false, false);
    for (on, short, name) in [
        (&mut p.control, "Controle", "Mouse e teclado"),
        (&mut p.clipboard, "Copiar e colar", "Área de transferência"),
        (&mut p.files, "Arquivos", "Envio de arquivos"),
    ] {
        let (fill, mark) = if *on {
            (theme::ON_RUST, "✔")
        } else {
            (RUST.gamma_multiply(0.7), "✖")
        };
        let color = if *on { theme::TEXT } else { theme::ON_RUST };
        let b = egui::Button::new(
            RichText::new(format!("{mark} {short}"))
                .size(13.5)
                .color(color),
        )
        .fill(fill);
        let state = if *on { "liberado" } else { "bloqueado" };
        if ui
            .add(b)
            .on_hover_text(format!("{name}: {state}. Clique para mudar."))
            .clicked()
        {
            // Com o controle liberado, o clique pode ser de quem está de fora:
            // só vale para tirar permissão.
            if *on || !guest_controls {
                *on = !*on;
                changed = true;
            } else {
                refused = true;
            }
        }
    }
    (changed, refused)
}
