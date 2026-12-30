//! Tela inicial: conectar a outro aparelho e compartilhar este.

use anyrust_core::{auth, node::ServerStatus};
use eframe::egui::{self, RichText, Ui, vec2};

use super::{
    App,
    theme::{self, MUTED, PATINA, RUST, WARN, field, muted},
};

impl App {
    pub(super) fn home(&mut self, ui: &mut Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BG).inner_margin(18))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let wide = ui.available_width() > 680.0;
                    let width = ui.available_width().min(960.0);
                    ui.vertical_centered(|ui| {
                        ui.set_max_width(width);
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            self.header(ui);
                            ui.add_space(6.0);
                            if wide {
                                ui.columns(2, |c| {
                                    self.other_device(&mut c[0]);
                                    self.this_device(&mut c[1]);
                                });
                            } else {
                                self.other_device(ui);
                                ui.add_space(6.0);
                                self.this_device(ui);
                            }
                            if self.show_settings {
                                ui.add_space(6.0);
                                self.settings_card(ui);
                            }
                        });
                    });
                });
            });
    }

    fn header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Any").size(26.0).strong());
            ui.add_space(-8.0);
            ui.label(RichText::new("Rust").size(26.0).strong().color(RUST));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .selectable_label(self.show_settings, "Configurações")
                    .clicked()
                {
                    self.show_settings = !self.show_settings;
                }
            });
        });
    }

    fn other_device(&mut self, ui: &mut Ui) {
        theme::card(ui, |ui| {
            ui.heading("Controlar outro aparelho");
            ui.add_space(4.0);
            ui.label(muted("ID ou endereço IP"));
            ui.add(field(&mut self.target, "123 456 7890").font(egui::TextStyle::Heading));
            ui.label(muted("Senha que aparece no outro aparelho"));
            let r = ui.add(field(&mut self.password, "abcd-efgh").font(egui::TextStyle::Heading));
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let ready = !self.target.trim().is_empty() && !self.password.trim().is_empty();
            ui.add_space(4.0);
            let go = ui
                .vertical_centered_justified(|ui| theme::primary(ui, ready, "Conectar").clicked())
                .inner;
            if go || (enter && ready) {
                let (t, p) = (self.target.trim().to_string(), self.password.clone());
                self.connect(ui.ctx(), t, p);
            }
            if let Some(e) = &self.connect_error {
                ui.label(RichText::new(e).color(WARN));
            }
            if !self.settings.recents.is_empty() {
                ui.add_space(8.0);
                ui.label(muted("Recentes"));
                let mut forget = None;
                for (i, r) in self.settings.recents.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui.button(&r.name).on_hover_text(&r.target).clicked() {
                            self.target = r.target.clone();
                        }
                        ui.label(muted(&r.target).small());
                        if ui.small_button("Esquecer").clicked() {
                            forget = Some(i);
                        }
                    });
                }
                if let Some(i) = forget {
                    self.settings.recents.remove(i);
                }
            }
        });
    }

    fn this_device(&mut self, ui: &mut Ui) {
        theme::card(ui, |ui| {
            ui.heading("Este aparelho");
            ui.add_space(4.0);
            ui.label(muted("Seu ID"));
            let id = self.node.id().to_string();
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(&id).size(30.0).strong());
                self.copy_button(ui, &id);
            });
            ui.label(muted("Senha"));
            let pw = self.node.password();
            ui.horizontal_wrapped(|ui| {
                if self.settings.fixed_password.is_empty() {
                    ui.label(RichText::new(&pw).size(22.0).monospace().color(PATINA));
                    self.copy_button(ui, &pw);
                    if ui.button("Trocar").clicked() {
                        self.node.set_password(auth::random_password());
                    }
                } else {
                    ui.label("Usando a sua senha fixa");
                }
            });
            ui.add_space(6.0);
            if ui
                .checkbox(&mut self.settings.sharing, "Permitir que acessem este aparelho")
                .changed()
            {
                self.node.set_sharing(self.settings.sharing);
            }
            if ui
                .checkbox(
                    &mut self.settings.ask_approval,
                    "Perguntar antes de cada conexão",
                )
                .changed()
            {
                self.node.set_ask_approval(self.settings.ask_approval);
            }
            self.phone_steps(ui);
            ui.add_space(6.0);
            self.status(ui);
        });
    }

    /// No Android, a captura e o toque precisam de duas autorizações.
    fn phone_steps(&mut self, ui: &mut Ui) {
        let Some(p) = self.permissions() else { return };
        if !self.settings.sharing {
            return;
        }
        ui.add_space(8.0);
        ui.label(muted("Para este celular ser controlado"));
        if p.capture {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Tela compartilhada").color(PATINA));
                if ui.button("Parar").clicked() {
                    self.shell.stop_capture();
                }
            });
        } else if theme::primary(ui, true, "1. Compartilhar a tela").clicked() {
            self.shell.request_capture();
        }
        if p.control {
            ui.label(RichText::new("Controle por toque ligado").color(PATINA));
        } else {
            if ui.button("2. Permitir o controle por toque").clicked() {
                self.shell.open_control_settings();
            }
            ui.label(
                muted("Em Acessibilidade, abra AnyRust e ative. Sem isso, quem se conectar só vê a tela.")
                    .small(),
            );
        }
    }

    fn copy_button(&self, ui: &mut Ui, text: &str) {
        if ui.button("Copiar").clicked() {
            ui.ctx().copy_text(text.into());
            self.shell.copy(text);
        }
    }

    fn status(&self, ui: &mut Ui) {
        let (color, text) = match &self.server {
            ServerStatus::Off => (
                MUTED,
                "Só na rede local. Para acessar de fora, informe um servidor nas configurações."
                    .to_string(),
            ),
            ServerStatus::Connecting => (MUTED, "Conectando ao servidor…".into()),
            ServerStatus::Online => (PATINA, "Disponível pela internet".into()),
            ServerStatus::Failed(e) => (
                WARN,
                format!("Servidor fora do ar, tentando de novo. Só na rede local por enquanto. ({e})"),
            ),
        };
        ui.horizontal_top(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(10.0, 18.0), egui::Sense::hover());
            ui.painter().circle_filled(r.center(), 4.0, color);
            ui.add(egui::Label::new(RichText::new(text).color(color).small()).wrap());
        });
    }

    fn settings_card(&mut self, ui: &mut Ui) {
        theme::card(ui, |ui| {
            ui.heading("Configurações");
            ui.label(muted("Nome deste aparelho"));
            if ui.add(field(&mut self.settings.name, "Meu PC")).changed() {
                self.node.set_name(self.settings.name.clone());
            }

            ui.label(muted("Servidor AnyRust"));
            let r = ui.add(field(&mut self.server_draft, "exemplo.com ou 203.0.113.5:21710"));
            if r.lost_focus() && self.server_draft.trim() != self.settings.server {
                self.settings.server = self.server_draft.trim().to_string();
                self.node.set_server(Some(self.settings.server.clone()));
            }

            ui.label(muted(
                "Senha fixa, para acessar sem ninguém por perto. Vazia usa uma senha nova a cada vez.",
            ));
            ui.add(field(&mut self.password_draft, "pelo menos 8 caracteres").password(true));
            let len = self.password_draft.chars().count();
            let changed = self.password_draft != self.settings.fixed_password;
            if changed {
                let ok = len == 0 || len >= 8;
                if theme::primary(ui, ok, "Salvar senha").clicked() {
                    self.settings.fixed_password = self.password_draft.clone();
                    self.node
                        .set_password(super::password_of(&self.settings));
                }
                if !ok {
                    ui.label(RichText::new("Use pelo menos 8 caracteres.").color(WARN));
                }
            }
            ui.add_space(6.0);
            ui.label(
                muted(format!(
                    "AnyRust {}. Porta UDP {}.",
                    env!("CARGO_PKG_VERSION"),
                    self.node.port()
                ))
                .small(),
            );
        });
    }
}
