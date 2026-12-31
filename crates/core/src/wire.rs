//! Enquadramento das mensagens nos streams QUIC: tamanho (u32) e corpo postcard.

use anyhow::{Context, Result, bail};
use serde::{Serialize, de::DeserializeOwned};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Limite das mensagens de controle. Protege contra um par malicioso que
/// anuncie um tamanho enorme.
pub const MAX_CONTROL: usize = 4 * 1024 * 1024;
/// Limite antes da autenticação, quando ainda não confiamos em nada.
pub const MAX_PREAUTH: usize = 16 * 1024;

pub async fn send<T: Serialize>(s: &mut (impl AsyncWrite + Unpin), msg: &T) -> Result<()> {
    let mut buf = vec![0u8; 4];
    buf = postcard::to_extend(msg, buf)?;
    let len = u32::try_from(buf.len() - 4).context("mensagem grande demais")?;
    buf[..4].copy_from_slice(&len.to_be_bytes());
    s.write_all(&buf).await?;
    Ok(())
}

pub async fn recv<T: DeserializeOwned>(r: &mut (impl AsyncRead + Unpin), max: usize) -> Result<T> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).await?;
    let len = u32::from_be_bytes(len) as usize;
    if len > max {
        bail!("mensagem de {len} bytes passa do limite de {max}");
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).await?;
    postcard::from_bytes(&buf).context("mensagem malformada")
}
