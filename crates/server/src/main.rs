//! Servidor de encontro e relay do AnyRust.
//!
//! Uso: `anyrust-server [porta]`. Abre a porta UDP indicada (21710 por padrão)
//! e a seguinte, usada pelo relay.

use std::path::PathBuf;

use anyhow::{Context, Result};
use anyrust_core::{Identity, protocol::SERVER_PORT, rendezvous::Server};

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,quinn=warn".into()),
        )
        .init();
    let port = match std::env::args().nth(1).as_deref() {
        None => SERVER_PORT,
        Some("-h" | "--help") => {
            println!("Uso: anyrust-server [porta UDP, padrão {SERVER_PORT}]");
            return Ok(());
        }
        Some(p) => p.parse().context("a porta precisa ser um número")?,
    };
    let dir = std::env::var_os("ANYRUST_DATA").map_or_else(|| PathBuf::from("."), PathBuf::from);
    let id = Identity::load_or_create(&dir.join("anyrust-server.key"))?;
    let server = Server::bind(&id, port)?;
    println!(
        "Servidor AnyRust no ar. Libere no firewall as portas UDP {} e {}.",
        server.port(),
        server.relay_port()
    );
    tokio::select! {
        r = server.run() => r,
        _ = tokio::signal::ctrl_c() => Ok(()),
    }
}
