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
    let icon = image::load_from_memory(include_bytes!("../assets/icon-256.png"))?.into_rgba8();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("AnyRust")
            .with_app_id("anyrust")
            .with_inner_size([980.0, 640.0])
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
        Box::new(|cc| {
            Ok(Box::new(ui::App::new(
                cc,
                Arc::new(desktop::Desktop),
                Arc::new(shell::NoShell),
                settings::data_dir(),
                desktop::device_name(),
            )?))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
