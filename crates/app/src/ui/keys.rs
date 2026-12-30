//! Traduz o teclado local para o que será enviado.
//!
//! Texto comum vai como texto, com acentos e sem depender do layout do outro
//! lado. Atalhos e teclas de navegação vão como teclas.

use anyrust_core::protocol::{Input, Key};
use eframe::egui::{self, Event, Modifiers};

#[derive(Default)]
pub struct Keys {
    /// Modificadores que estão pressionados do outro lado.
    sent: Vec<Key>,
    now: Modifiers,
    /// Modificadores presos na barra do celular.
    pub sticky: Vec<Key>,
}

fn of(m: Modifiers) -> Vec<Key> {
    [
        (m.ctrl || m.command, Key::Ctrl),
        (m.shift, Key::Shift),
        (m.alt, Key::Alt),
    ]
    .into_iter()
    .filter_map(|(on, k)| on.then_some(k))
    .collect()
}

fn named(k: egui::Key) -> Option<Key> {
    use egui::Key as E;
    Some(match k {
        E::Enter => Key::Enter,
        E::Escape => Key::Escape,
        E::Backspace => Key::Backspace,
        E::Tab => Key::Tab,
        E::Delete => Key::Delete,
        E::Insert => Key::Insert,
        E::Home => Key::Home,
        E::End => Key::End,
        E::PageUp => Key::PageUp,
        E::PageDown => Key::PageDown,
        E::ArrowUp => Key::Up,
        E::ArrowDown => Key::Down,
        E::ArrowLeft => Key::Left,
        E::ArrowRight => Key::Right,
        _ => {
            let n = k.name().strip_prefix('F')?.parse().ok()?;
            Key::F(n)
        }
    })
}

/// Teclas que já chegam como texto quando não há Ctrl nem Alt.
fn printable(k: egui::Key) -> Option<Key> {
    if k == egui::Key::Space {
        return Some(Key::Space);
    }
    let mut c = k.symbol_or_name().chars();
    match (c.next(), c.next()) {
        (Some(c), None) if c.is_ascii_graphic() => Some(Key::Char(c.to_ascii_lowercase())),
        _ => None,
    }
}

impl Keys {
    /// Deixa pressionados do outro lado exatamente os modificadores `want`.
    fn sync(&mut self, want: &[Key], out: &mut Vec<Input>) {
        self.sent.retain(|k| {
            let keep = want.contains(k);
            if !keep {
                out.push(Input::Key {
                    key: *k,
                    down: false,
                });
            }
            keep
        });
        for k in want {
            if !self.sent.contains(k) {
                self.sent.push(*k);
                out.push(Input::Key {
                    key: *k,
                    down: true,
                });
            }
        }
    }

    fn wanted(&self) -> Vec<Key> {
        let mut v = of(self.now);
        for k in &self.sticky {
            if !v.contains(k) {
                v.push(*k);
            }
        }
        v
    }

    /// Antes de clicar ou rolar, para Ctrl+clique e afins.
    pub fn before_pointer(&mut self) -> Vec<Input> {
        let mut out = Vec::new();
        let want = self.wanted();
        self.sync(&want, &mut out);
        out
    }

    /// Tecla inteira, vinda da barra do celular. Solta os modificadores presos.
    pub fn tap(&mut self, key: Key) -> Vec<Input> {
        let mut out = self.before_pointer();
        out.push(Input::Key { key, down: true });
        out.push(Input::Key { key, down: false });
        self.sticky.clear();
        let want = self.wanted();
        self.sync(&want, &mut out);
        out
    }

    pub fn text(&mut self, t: &str) -> Vec<Input> {
        let mut chars = t.chars();
        if let (false, Some(c), None) = (self.sticky.is_empty(), chars.next(), chars.next()) {
            return self.tap(if c == ' ' { Key::Space } else { Key::Char(c) });
        }
        let mut out = Vec::new();
        self.sync(&[], &mut out);
        out.push(Input::Text(t.into()));
        out
    }

    pub fn release_all(&mut self) -> Vec<Input> {
        self.sent.clear();
        self.sticky.clear();
        self.now = Modifiers::default();
        vec![Input::ReleaseAll]
    }

    pub fn event(&mut self, e: &Event) -> Vec<Input> {
        let mut out = Vec::new();
        match e {
            Event::ModifiersChanged(m) => {
                self.now = *m;
                // Só solta. Pressionar fica para quando houver outra tecla,
                // porque o Shift sozinho atrapalharia o envio de texto.
                let want: Vec<_> = self.sent.clone();
                let now = self.wanted();
                let keep: Vec<_> = want.into_iter().filter(|k| now.contains(k)).collect();
                self.sync(&keep, &mut out);
            }
            Event::Text(t) => {
                // AltGr aparece como Ctrl+Alt e produz caracteres normais.
                let alt_gr = self.now.ctrl && self.now.alt;
                if alt_gr || !(self.now.ctrl || self.now.alt || self.now.command) {
                    out = self.text(t);
                }
            }
            Event::Key {
                key,
                pressed,
                modifiers,
                ..
            } => {
                self.now = *modifiers;
                let shortcut = (modifiers.ctrl || modifiers.command) != modifiers.alt
                    || !self.sticky.is_empty();
                let k = named(*key).or_else(|| printable(*key).filter(|_| shortcut));
                let Some(key) = k else {
                    return out;
                };
                if *pressed {
                    let want = self.wanted();
                    self.sync(&want, &mut out);
                }
                out.push(Input::Key {
                    key,
                    down: *pressed,
                });
                if !*pressed {
                    let want = self.wanted();
                    self.sync(&want, &mut out);
                }
            }
            // O egui engole estes três atalhos e entrega o evento pronto.
            Event::Copy => out = self.chord(Key::Char('c')),
            Event::Cut => out = self.chord(Key::Char('x')),
            Event::Paste(t) => {
                self.sync(&[], &mut out);
                out.push(Input::Paste(t.clone()));
            }
            _ => {}
        }
        out
    }

    fn chord(&mut self, k: Key) -> Vec<Input> {
        let mut out = Vec::new();
        self.sync(&[Key::Ctrl], &mut out);
        out.push(Input::Key { key: k, down: true });
        out.push(Input::Key {
            key: k,
            down: false,
        });
        self.sync(&[], &mut out);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(k: egui::Key, pressed: bool, modifiers: Modifiers) -> Event {
        Event::Key {
            key: k,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }
    }
    fn k(key: Key, down: bool) -> Input {
        Input::Key { key, down }
    }

    #[test]
    fn plain_typing_goes_as_text_only() {
        let mut s = Keys::default();
        assert!(
            s.event(&key(egui::Key::A, true, Modifiers::SHIFT))
                .is_empty()
        );
        assert_eq!(s.event(&Event::Text("Ã".into())), [Input::Text("Ã".into())]);
        assert!(
            s.event(&key(egui::Key::A, false, Modifiers::SHIFT))
                .is_empty()
        );
    }

    #[test]
    fn shortcuts_hold_and_release_the_modifier() {
        let mut s = Keys::default();
        let m = Modifiers::CTRL;
        s.event(&Event::ModifiersChanged(m));
        assert_eq!(
            s.event(&key(egui::Key::S, true, m)),
            [k(Key::Ctrl, true), k(Key::Char('s'), true)]
        );
        assert_eq!(
            s.event(&key(egui::Key::S, false, m)),
            [k(Key::Char('s'), false)]
        );
        assert_eq!(
            s.event(&Event::ModifiersChanged(Modifiers::NONE)),
            [k(Key::Ctrl, false)]
        );
    }

    #[test]
    fn shift_arrow_selects() {
        let mut s = Keys::default();
        assert_eq!(
            s.event(&key(egui::Key::ArrowLeft, true, Modifiers::SHIFT)),
            [k(Key::Shift, true), k(Key::Left, true)]
        );
    }

    #[test]
    fn alt_gr_types_the_character() {
        let mut s = Keys::default();
        let m = Modifiers {
            ctrl: true,
            alt: true,
            command: true,
            ..Default::default()
        };
        s.event(&Event::ModifiersChanged(m));
        assert!(s.event(&key(egui::Key::Q, true, m)).is_empty());
        assert_eq!(s.event(&Event::Text("/".into())), [Input::Text("/".into())]);
    }

    #[test]
    fn sticky_modifier_applies_once() {
        let mut s = Keys {
            sticky: vec![Key::Ctrl],
            ..Default::default()
        };
        assert_eq!(
            s.text("c"),
            [
                k(Key::Ctrl, true),
                k(Key::Char('c'), true),
                k(Key::Char('c'), false),
                k(Key::Ctrl, false)
            ]
        );
        assert_eq!(s.text("c"), [Input::Text("c".into())]);
    }

    #[test]
    fn function_keys() {
        assert_eq!(named(egui::Key::F11), Some(Key::F(11)));
        assert_eq!(named(egui::Key::F), None);
        assert_eq!(printable(egui::Key::Num5), Some(Key::Char('5')));
    }
}
