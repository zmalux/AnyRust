fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .set("ProductName", "AnyRust")
            .set("FileDescription", "AnyRust: acesso remoto")
            .compile()
            .expect("recurso do Windows");
        if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
            static_libstdcxx();
        }
    }
}

/// No MinGW, o ligador prefere a `libstdc++-6.dll`, que ninguém tem instalada.
/// Uma pasta só com a versão estática, na frente das outras, resolve.
fn static_libstdcxx() {
    let out = std::process::Command::new("x86_64-w64-mingw32-g++")
        .arg("-print-file-name=libstdc++.a")
        .output();
    let Ok(out) = out else { return };
    let from = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let dir = std::env::var("OUT_DIR").expect("definida pelo cargo");
    if std::fs::copy(from, format!("{dir}/libstdc++.a")).is_ok() {
        println!("cargo:rustc-link-search=native={dir}");
    }
}
