//! Conexão entre redes diferentes, sem servidor próprio.
//!
//! O [iroh](https://iroh.computer) liga os aparelhos direto quando os roteadores
//! deixam e, quando não, passa os dados cifrados por servidores públicos dele.
//!
//! O endereço no iroh é uma chave calculada do ID, para o ID bastar. Como
//! qualquer um pode calcular essa chave, ela **não prova nada**: serve só para
//! achar. Quem prova é o certificado do aparelho, o mesmo da rede local, que
//! assina um valor único da conexão logo depois de ela abrir. Alguém no meio
//! teria duas conexões, com valores diferentes, e a assinatura não serviria.

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use iroh::{
    Endpoint, EndpointAddr, RelayMode, RelayUrl, SecretKey, endpoint as net, tls::CaTlsConfig,
};
use rustls::{SignatureScheme, pki_types::CertificateDer};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{DeviceId, Identity, host, link, protocol::ALPN_INTERNET, wire};

const TIMEOUT: Duration = Duration::from_secs(15);

/// Quanto cabe por um servidor público. Eles não publicam o limite; medido em
/// 30/12/2026, passavam uns 390 kb/s por conexão. Acima disso só se forma fila.
pub(crate) const RELAY_BPS: u32 = 320_000;

/// Por onde passar pela internet.
#[derive(Clone, Debug)]
pub enum Relays {
    /// Os servidores públicos do iroh.
    Public,
    /// Um só, com estas autoridades e sem caminho direto. Para testes.
    Only(RelayUrl, CaTlsConfig),
}

fn address(id: DeviceId) -> SecretKey {
    let h = Sha256::new()
        .chain_update(b"anyrust iroh address v1")
        .chain_update(id.0.to_be_bytes())
        .finalize();
    SecretKey::from_bytes(&h.into())
}

pub(crate) async fn open(me: DeviceId, relays: &Relays) -> Result<Endpoint> {
    let idle = Duration::from_secs(15).try_into().expect("prazo curto");
    let transport = net::QuicTransportConfig::builder()
        .keep_alive_interval(Duration::from_secs(3))
        .max_idle_timeout(Some(idle))
        .max_concurrent_uni_streams(256u32.into())
        .max_concurrent_bidi_streams(4u32.into())
        // Descarta datagramas velhos em vez de enfileirar movimento do mouse.
        .datagram_send_buffer_size(8 * 1024)
        .build();
    let b = match relays {
        Relays::Public => Endpoint::builder(net::presets::N0).proxy_from_env(),
        Relays::Only(url, ca) => Endpoint::builder(net::presets::Minimal)
            .relay_mode(RelayMode::custom([url.clone()]))
            .ca_tls_config(ca.clone())
            .clear_ip_transports(),
    };
    b.secret_key(address(me))
        .alpns(vec![ALPN_INTERNET.to_vec()])
        .transport_config(transport)
        .bind()
        .await
        .map_err(|e| anyhow!("{e:#}"))
}

pub(crate) async fn dial(
    ep: &Endpoint,
    relays: &Relays,
    me: &Identity,
    id: DeviceId,
) -> Result<link::Connection> {
    let mut to = EndpointAddr::new(address(id).public());
    if let Relays::Only(url, _) = relays {
        to = to.with_relay_url(url.clone());
    }
    let conn = tokio::time::timeout(Duration::from_secs(20), ep.connect(to, ALPN_INTERNET))
        .await
        .map_err(|_| anyhow!("tempo esgotado"))?
        .map_err(|e| anyhow!("{e:#}"))?;
    let c = introduce(conn, me, Side::Caller).await?;
    if c.peer_id()? != id {
        c.close(host::CLOSE_DENIED, b"");
        bail!("outro aparelho respondeu por esse ID");
    }
    Ok(c)
}

pub(crate) async fn welcome(inc: net::Incoming, me: &Identity) -> Result<link::Connection> {
    let conn = tokio::time::timeout(TIMEOUT, inc)
        .await?
        .map_err(|e| anyhow!("{e:#}"))?;
    introduce(conn, me, Side::Called).await
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Caller,
    Called,
}

impl Side {
    fn other(self) -> Self {
        match self {
            Self::Caller => Self::Called,
            Self::Called => Self::Caller,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Claim {
    cert: Vec<u8>,
    signature: Vec<u8>,
}

/// O que cada lado assina. O papel entra para ninguém devolver a assinatura do
/// outro como se fosse sua.
fn statement(binding: &[u8; 32], side: Side) -> Vec<u8> {
    let role: &[u8] = match side {
        Side::Caller => b"quem chama",
        Side::Called => b"quem atende",
    };
    [b"anyrust iroh v1\0", binding.as_slice(), role].concat()
}

fn sign(me: &Identity, msg: &[u8]) -> Result<Claim> {
    let key = rustls::crypto::ring::sign::any_ecdsa_type(&me.key())?;
    let signer = key
        .choose_scheme(&[SignatureScheme::ECDSA_NISTP256_SHA256])
        .context("chave de tipo inesperado")?;
    Ok(Claim {
        cert: me.cert().to_vec(),
        signature: signer.sign(msg)?,
    })
}

fn verify(c: &Claim, msg: &[u8]) -> Result<CertificateDer<'static>> {
    let cert = CertificateDer::from(c.cert.clone());
    webpki::EndEntityCert::try_from(&cert)
        .and_then(|e| e.verify_signature(webpki::ring::ECDSA_P256_SHA256, msg, &c.signature))
        .map_err(|e| anyhow!("o outro lado não provou quem é: {e}"))?;
    Ok(cert)
}

/// Troca e confere os certificados. Antes disto, nada do outro lado vale.
async fn introduce(conn: net::Connection, me: &Identity, side: Side) -> Result<link::Connection> {
    let r = tokio::time::timeout(TIMEOUT, async {
        let binding = link::exporter(&conn, b"anyrust identity v1")?;
        let mine = sign(me, &statement(&binding, side))?;
        let (mut tx, mut rx) = match side {
            Side::Caller => conn.open_bi().await?,
            Side::Called => conn.accept_bi().await?,
        };
        wire::send(&mut tx, &mine).await?;
        tx.finish()?;
        let theirs: Claim = wire::recv(&mut rx, wire::MAX_PREAUTH).await?;
        verify(&theirs, &statement(&binding, side.other()))
    })
    .await
    .unwrap_or_else(|_| Err(anyhow!("o outro lado não se apresentou")));
    match r {
        Ok(cert) => Ok(link::Connection::Internet { conn, cert }),
        Err(e) => {
            conn.close(host::CLOSE_DENIED.into(), b"");
            Err(e)
        }
    }
}

/// Endereço com que este aparelho sai para a internet. Não envia nada.
pub(crate) fn local_address() -> Option<std::net::IpAddr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("1.1.1.1:53").ok()?;
    s.local_addr().ok().map(|a| a.ip())
}

/// Se há um servidor de passagem alcançável agora, ou seja, se outros nos acham.
pub(crate) fn is_reachable(ep: &Endpoint) -> bool {
    use iroh::Watcher;
    ep.home_relay_status()
        .get()
        .iter()
        .any(|s| s.is_connected())
}

pub(crate) type Slot = std::sync::Mutex<Option<Endpoint>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_owner_of_the_certificate_can_sign() {
        let (a, b) = (Identity::generate().unwrap(), Identity::generate().unwrap());
        let (one, two) = ([1u8; 32], [2u8; 32]);
        let msg = statement(&one, Side::Caller);
        let good = sign(&a, &msg).unwrap();
        assert_eq!(DeviceId::from_cert(&verify(&good, &msg).unwrap()), a.id());
        // Outra conexão, ou a assinatura devolvida a quem a fez.
        assert!(verify(&good, &statement(&two, Side::Caller)).is_err());
        assert!(verify(&good, &statement(&one, Side::Called)).is_err());
        // Certificado de um com assinatura de outro.
        let forged = Claim {
            cert: a.cert().to_vec(),
            signature: sign(&b, &msg).unwrap().signature,
        };
        assert!(verify(&forged, &msg).is_err());
    }

    #[test]
    fn the_address_depends_only_on_the_id() {
        let id = |n| address(DeviceId(n)).public();
        assert_eq!(id(1_234_567_890), id(1_234_567_890));
        assert_ne!(id(1_234_567_890), id(1_234_567_891));
    }
}
