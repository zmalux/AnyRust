//! Configuração do QUIC: um socket UDP, certificados autoassinados e tempos
//! ajustados para uso interativo.

use std::{
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, anyhow};
use quinn::{
    ClientConfig, Endpoint, EndpointConfig, IdleTimeout, ServerConfig, TransportConfig, VarInt,
    congestion::CubicConfig,
    crypto::rustls::{QuicClientConfig, QuicServerConfig},
};
use rustls::{
    DigitallySignedStruct, DistinguishedName, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::CryptoProvider,
    pki_types::{CertificateDer, ServerName, UnixTime},
    server::danger::{ClientCertVerified, ClientCertVerifier},
};
use socket2::{Domain, Protocol, Socket, Type};

use crate::{DeviceId, Identity};

/// O `ring` ainda não tem troca de chaves pós-quântica, daí o aviso do rustls.
/// A alternativa exige um compilador C++ e CMake também para Android.
#[allow(deprecated)]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// Aceita qualquer certificado, mas exige que o par prove ter a chave dele.
///
/// Quem é o par se decide depois: o ID é calculado do certificado e a senha é
/// confirmada por [`crate::auth`].
#[derive(Debug)]
struct ProofOfKey(Arc<CryptoProvider>);

impl ProofOfKey {
    fn check(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }
}

fn no_tls12() -> rustls::Error {
    rustls::Error::General("só TLS 1.3 é aceito".into())
}

impl ServerCertVerifier for ProofOfKey {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(no_tls12())
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.check(message, cert, dss)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

impl ClientCertVerifier for ProofOfKey {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }
    fn verify_client_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        Ok(ClientCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(no_tls12())
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.check(message, cert, dss)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

fn transport() -> Arc<TransportConfig> {
    let mut t = TransportConfig::default();
    let mut cubic = CubicConfig::default();
    // Cabe um quadro completo sem esperar várias idas e voltas.
    cubic.initial_window(128 * 1024);
    t.congestion_controller_factory(Arc::new(cubic))
        .initial_rtt(Duration::from_millis(100))
        .keep_alive_interval(Some(Duration::from_secs(3)))
        .max_idle_timeout(Some(IdleTimeout::from(VarInt::from_u32(15_000))))
        .max_concurrent_uni_streams(VarInt::from_u32(256))
        .max_concurrent_bidi_streams(VarInt::from_u32(4))
        // Descarta datagramas velhos em vez de enfileirar movimento do mouse.
        .datagram_send_buffer_size(8 * 1024);
    Arc::new(t)
}

pub fn client_config(id: &Identity, alpn: &[u8]) -> Result<ClientConfig> {
    let p = provider();
    let mut tls = rustls::ClientConfig::builder_with_provider(p.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(ProofOfKey(p)))
        .with_client_auth_cert(vec![id.cert()], id.key())?;
    tls.alpn_protocols = vec![alpn.to_vec()];
    let mut c = ClientConfig::new(Arc::new(QuicClientConfig::try_from(tls)?));
    c.transport_config(transport());
    Ok(c)
}

pub fn server_config(id: &Identity, alpn: &[u8]) -> Result<ServerConfig> {
    let p = provider();
    let mut tls = rustls::ServerConfig::builder_with_provider(p.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(Arc::new(ProofOfKey(p)))
        .with_single_cert(vec![id.cert()], id.key())?;
    tls.alpn_protocols = vec![alpn.to_vec()];
    let mut c = ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls)?));
    c.transport_config(transport());
    Ok(c)
}

/// Socket UDP que fala IPv4 e IPv6, ou só IPv4 se o sistema não tiver IPv6.
pub fn bind_udp(port: u16) -> std::io::Result<UdpSocket> {
    let v6 = || -> std::io::Result<UdpSocket> {
        let s = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP))?;
        s.set_only_v6(false)?;
        s.bind(&SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)).into())?;
        Ok(tune(s).into())
    };
    let v4 = || -> std::io::Result<UdpSocket> {
        let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        s.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)).into())?;
        Ok(tune(s).into())
    };
    v6().or_else(|_| v4())
}

fn tune(s: Socket) -> Socket {
    // Melhor esforço: o sistema pode impor um limite menor.
    let _ = s.set_recv_buffer_size(2 * 1024 * 1024);
    let _ = s.set_send_buffer_size(1024 * 1024);
    s
}

pub fn endpoint(socket: UdpSocket, server: Option<ServerConfig>) -> Result<Endpoint> {
    let runtime = quinn::default_runtime().ok_or_else(|| anyhow!("sem runtime do tokio"))?;
    Endpoint::new(EndpointConfig::default(), server, socket, runtime)
        .context("não foi possível abrir a rede")
}

pub fn peer_id(conn: &quinn::Connection) -> Result<DeviceId> {
    Ok(DeviceId::from_cert(&peer_cert(conn)?))
}

/// Impressão digital completa do certificado. O ID tem só 10 dígitos e dá para
/// forjar com muito cálculo; isto não. É o que vale para lembrar de alguém.
pub fn peer_fingerprint(conn: &quinn::Connection) -> Result<String> {
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(peer_cert(conn)?.as_ref());
    Ok(d.iter().map(|b| format!("{b:02x}")).collect())
}

fn peer_cert(conn: &quinn::Connection) -> Result<CertificateDer<'static>> {
    let certs = conn
        .peer_identity()
        .and_then(|i| i.downcast::<Vec<CertificateDer<'static>>>().ok())
        .ok_or_else(|| anyhow!("o outro lado não apresentou certificado"))?;
    certs
        .first()
        .cloned()
        .ok_or_else(|| anyhow!("certificado vazio"))
}

/// Valor único desta conexão TLS, usado para amarrar a senha a ela.
pub fn channel_binding(conn: &quinn::Connection) -> Result<[u8; 32]> {
    let mut out = [0u8; 32];
    conn.export_keying_material(&mut out, b"anyrust auth v1", b"")
        .map_err(|_| anyhow!("não foi possível derivar a chave da sessão"))?;
    Ok(out)
}

pub fn canonical(a: SocketAddr) -> SocketAddr {
    SocketAddr::new(a.ip().to_canonical(), a.port())
}

/// Endereços desta máquina onde outro aparelho pode nos achar.
pub fn local_addrs(port: u16) -> Vec<SocketAddr> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.is_loopback() && !i.is_link_local())
        .map(|i| SocketAddr::new(i.ip(), port))
        .take(8)
        .collect()
}
