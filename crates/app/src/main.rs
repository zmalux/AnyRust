// Sem janela de console no Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() -> std::process::ExitCode {
    #[cfg(not(target_os = "android"))]
    if let Err(e) = anyrust_app::run() {
        anyrust_app::fatal(&format!("O AnyRust não conseguiu abrir: {e:#}"));
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
