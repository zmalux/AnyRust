//! Aplicativo AnyRust.

#[cfg(target_os = "android")]
mod android;
#[cfg(not(target_os = "android"))]
mod desktop;
mod settings;
mod shell;
mod ui;

#[cfg(not(target_os = "android"))]
pub fn run() -> anyhow::Result<()> {
    use std::sync::Arc;

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "warn,anyrust_core=info,anyrust_app=info".into()),
        )
        .init();
    #[cfg(windows)]
    let at_login = std::env::args().any(|a| a == desktop::startup::AT_LOGIN);
    #[cfg(windows)]
    {
        // Para o desinstalador e para quem instala por script.
        for (arg, on) in [("--ligar-inicio", true), ("--desligar-inicio", false)] {
            if std::env::args().any(|a| a == arg) {
                // Sem janela de erro, que travaria uma instalação silenciosa.
                if let Err(e) = desktop::startup::set(on) {
                    eprintln!("{e:#}");
                    std::process::exit(1);
                }
                return Ok(());
            }
        }
        if std::env::var_os("ANYRUST_DATA").is_none() && desktop::startup::show_running() {
            return Ok(());
        }
    }
    // Antes de proibir a abertura de programas. Uma pasta de dados própria é
    // de quem testa, e a outra cópia não a receberia.
    #[cfg(windows)]
    if std::env::var_os("ANYRUST_DATA").is_none()
        && !at_login
        && settings::Settings::load(&settings::data_dir()).admin
        && desktop::elevate()
    {
        return Ok(());
    }
    for f in anyrust_core::harden::apply() {
        tracing::warn!("proteção não aplicada: {f}");
    }
    let icon = image::load_from_memory(include_bytes!("../assets/icon-256.png"))?.into_rgba8();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("AnyRust")
            .with_app_id("anyrust")
            // A barra de título é nossa, com as abas.
            .with_decorations(false)
            .with_inner_size([1180.0, 720.0])
            .with_min_inner_size([360.0, 420.0])
            .with_icon(eframe::egui::IconData {
                width: icon.width(),
                height: icon.height(),
                rgba: icon.into_raw(),
            }),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "AnyRust",
        options,
        Box::new(move |cc| {
            #[cfg(windows)]
            {
                use eframe::egui::ViewportCommand;
                if at_login {
                    cc.egui_ctx
                        .send_viewport_cmd(ViewportCommand::Minimized(true));
                }
                if std::env::var_os("ANYRUST_DATA").is_none() {
                    let ctx = cc.egui_ctx.clone();
                    desktop::startup::on_show(move || {
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(ViewportCommand::Focus);
                        ctx.request_repaint();
                    });
                }
            }
            let app = ui::App::new(
                cc,
                Arc::new(desktop::Desktop),
                Arc::new(shell::NoShell),
                settings::data_dir(),
                desktop::device_name(),
            );
            // `{:#}` traz também a causa, que a conversão direta perderia.
            Ok(Box::new(app.map_err(|e| format!("{e:#}"))?))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}

/// Mostra um erro que impede o app de abrir. No Windows não há console, então
/// ele vai para uma janela.
#[cfg(not(target_os = "android"))]
pub fn fatal(msg: &str) {
    eprintln!("{msg}");
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        // SAFETY: os dois textos terminam em zero e vivem durante a chamada.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                wide(msg).as_ptr(),
                wide("AnyRust").as_ptr(),
                MB_ICONERROR,
            );
        }
    }
}
