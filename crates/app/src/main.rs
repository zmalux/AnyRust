// Sem janela de console no Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() -> anyhow::Result<()> {
    #[cfg(not(target_os = "android"))]
    anyrust_app::run()?;
    Ok(())
}
