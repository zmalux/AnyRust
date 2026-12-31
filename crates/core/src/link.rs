//! Uma conexão com outro aparelho, sem importar o caminho: QUIC direto, na rede
//! local ou pelo servidor próprio, ou pela internet com o iroh.

use std::{
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};

use anyhow::{Result, anyhow};
use bytes::Bytes;
use iroh::endpoint as net;
use rustls::pki_types::CertificateDer;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::DeviceId;

#[derive(Clone)]
pub enum Connection {
    Direct(quinn::Connection),
    Internet {
        conn: net::Connection,
        /// Certificado do outro lado, já conferido por [`crate::internet`].
        cert: CertificateDer<'static>,
    },
}

pub enum SendStream {
    Direct(quinn::SendStream),
    Internet(net::SendStream),
}

pub enum RecvStream {
    Direct(quinn::RecvStream),
    Internet(net::RecvStream),
}

impl From<quinn::Connection> for Connection {
    fn from(c: quinn::Connection) -> Self {
        Self::Direct(c)
    }
}

impl Connection {
    pub async fn open_bi(&self) -> Result<(SendStream, RecvStream)> {
        Ok(match self {
            Self::Direct(c) => {
                let (t, r) = c.open_bi().await?;
                (SendStream::Direct(t), RecvStream::Direct(r))
            }
            Self::Internet { conn, .. } => {
                let (t, r) = conn.open_bi().await?;
                (SendStream::Internet(t), RecvStream::Internet(r))
            }
        })
    }

    pub async fn accept_bi(&self) -> Result<(SendStream, RecvStream)> {
        Ok(match self {
            Self::Direct(c) => {
                let (t, r) = c.accept_bi().await?;
                (SendStream::Direct(t), RecvStream::Direct(r))
            }
            Self::Internet { conn, .. } => {
                let (t, r) = conn.accept_bi().await?;
                (SendStream::Internet(t), RecvStream::Internet(r))
            }
        })
    }

    pub async fn open_uni(&self) -> Result<SendStream> {
        Ok(match self {
            Self::Direct(c) => SendStream::Direct(c.open_uni().await?),
            Self::Internet { conn, .. } => SendStream::Internet(conn.open_uni().await?),
        })
    }

    pub async fn accept_uni(&self) -> Result<RecvStream> {
        Ok(match self {
            Self::Direct(c) => RecvStream::Direct(c.accept_uni().await?),
            Self::Internet { conn, .. } => RecvStream::Internet(conn.accept_uni().await?),
        })
    }

    pub async fn read_datagram(&self) -> Result<Bytes> {
        Ok(match self {
            Self::Direct(c) => c.read_datagram().await?,
            Self::Internet { conn, .. } => conn.read_datagram().await?,
        })
    }

    /// Melhor esforço: um datagrama pode se perder de qualquer jeito.
    pub fn send_datagram(&self, d: Bytes) {
        match self {
            Self::Direct(c) => {
                let _ = c.send_datagram(d);
            }
            Self::Internet { conn, .. } => {
                let _ = conn.send_datagram(d);
            }
        }
    }

    pub fn close(&self, code: u32, reason: &[u8]) {
        match self {
            Self::Direct(c) => c.close(code.into(), reason),
            Self::Internet { conn, .. } => conn.close(code.into(), reason),
        }
    }

    pub async fn closed(&self) {
        match self {
            Self::Direct(c) => {
                c.closed().await;
            }
            Self::Internet { conn, .. } => {
                conn.closed().await;
            }
        }
    }

    pub fn is_closed(&self) -> bool {
        match self {
            Self::Direct(c) => c.close_reason().is_some(),
            Self::Internet { conn, .. } => conn.close_reason().is_some(),
        }
    }

    /// O outro lado encerrou de propósito, com este código.
    pub fn was_closed_with(&self, code: u32) -> bool {
        match self {
            Self::Direct(c) => matches!(
                c.close_reason(),
                Some(quinn::ConnectionError::ApplicationClosed(ref a)) if a.error_code == code.into()
            ),
            Self::Internet { conn, .. } => matches!(
                conn.close_reason(),
                Some(net::ConnectionError::ApplicationClosed(ref a)) if a.error_code == code.into()
            ),
        }
    }

    /// Diferente para cada conexão deste processo.
    pub fn stable_id(&self) -> (bool, usize) {
        match self {
            Self::Direct(c) => (false, c.stable_id()),
            Self::Internet { conn, .. } => (true, conn.stable_id()),
        }
    }

    pub fn rtt(&self) -> Duration {
        match self {
            Self::Direct(c) => c.rtt(),
            Self::Internet { conn, .. } => {
                let paths = conn.paths();
                let used = paths.iter().find(|p| p.is_selected());
                used.map(|p| p.rtt()).unwrap_or_default()
            }
        }
    }

    /// Se os dados passam por um servidor. Pela internet, isso muda quando os
    /// aparelhos conseguem se ligar direto. `None` quando só quem conectou sabe.
    pub fn relayed(&self) -> Option<bool> {
        match self {
            Self::Direct(_) => None,
            Self::Internet { conn, .. } => {
                Some(!conn.paths().iter().any(|p| p.is_selected() && p.is_ip()))
            }
        }
    }

    fn cert(&self) -> Result<CertificateDer<'static>> {
        let c = match self {
            Self::Internet { cert, .. } => return Ok(cert.clone()),
            Self::Direct(c) => c,
        };
        let certs = c
            .peer_identity()
            .and_then(|i| i.downcast::<Vec<CertificateDer<'static>>>().ok())
            .ok_or_else(|| anyhow!("o outro lado não apresentou certificado"))?;
        certs
            .first()
            .cloned()
            .ok_or_else(|| anyhow!("certificado vazio"))
    }

    pub fn peer_id(&self) -> Result<DeviceId> {
        Ok(DeviceId::from_cert(&self.cert()?))
    }

    /// Impressão digital completa do certificado. O ID tem só 10 dígitos e dá
    /// para forjar com muito cálculo; isto não. É o que vale para lembrar de
    /// alguém.
    pub fn peer_fingerprint(&self) -> Result<String> {
        use sha2::{Digest, Sha256};
        let d = Sha256::digest(self.cert()?.as_ref());
        Ok(d.iter().map(|b| format!("{b:02x}")).collect())
    }

    /// Valor único desta conexão TLS, usado para amarrar a senha a ela.
    pub fn channel_binding(&self) -> Result<[u8; 32]> {
        match self {
            Self::Direct(c) => {
                let mut out = [0u8; 32];
                c.export_keying_material(&mut out, b"anyrust auth v1", b"")
                    .map_err(|_| anyhow!("não foi possível derivar a chave da sessão"))?;
                Ok(out)
            }
            Self::Internet { conn, .. } => exporter(conn, b"anyrust auth v1"),
        }
    }
}

pub(crate) fn exporter(conn: &net::Connection, label: &[u8]) -> Result<[u8; 32]> {
    let mut out = [0u8; 32];
    conn.export_keying_material(&mut out, label, b"")
        .map_err(|_| anyhow!("não foi possível derivar a chave da sessão"))?;
    Ok(out)
}

impl SendStream {
    pub fn finish(&mut self) -> Result<()> {
        match self {
            Self::Direct(s) => s.finish()?,
            Self::Internet(s) => s.finish()?,
        }
        Ok(())
    }

    pub fn set_priority(&self, p: i32) -> Result<()> {
        match self {
            Self::Direct(s) => s.set_priority(p)?,
            Self::Internet(s) => s.set_priority(p)?,
        }
        Ok(())
    }

    /// Espera o outro lado receber tudo ou desistir.
    pub async fn stopped(&mut self) {
        match self {
            Self::Direct(s) => {
                let _ = s.stopped().await;
            }
            Self::Internet(s) => {
                let _ = s.stopped().await;
            }
        }
    }
}

impl AsyncWrite for SendStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        b: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            Self::Direct(s) => AsyncWrite::poll_write(Pin::new(s), cx, b),
            Self::Internet(s) => AsyncWrite::poll_write(Pin::new(s), cx, b),
        }
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Direct(s) => AsyncWrite::poll_flush(Pin::new(s), cx),
            Self::Internet(s) => AsyncWrite::poll_flush(Pin::new(s), cx),
        }
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Direct(s) => AsyncWrite::poll_shutdown(Pin::new(s), cx),
            Self::Internet(s) => AsyncWrite::poll_shutdown(Pin::new(s), cx),
        }
    }
}

impl AsyncRead for RecvStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        b: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Direct(s) => AsyncRead::poll_read(Pin::new(s), cx, b),
            Self::Internet(s) => AsyncRead::poll_read(Pin::new(s), cx, b),
        }
    }
}
