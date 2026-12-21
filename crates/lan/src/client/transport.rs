//! Assemble a client for one known receiver. All requests use this transport.
use std::{net::SocketAddrV4, sync::Arc, time::Duration};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use rustls::{
    client::{
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        WebPkiServerVerifier,
    },
    pki_types::{CertificateDer, ServerName, UnixTime},
    CertificateError, ClientConfig, DigitallySignedStruct, Error as TlsError, RootCertStore,
    SignatureScheme,
};

use crate::{is_local_address, LanError};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_ENCODED_CERT_BYTES: usize = 16 * 1024;

pub(super) fn connect(
    address: SocketAddrV4,
    certificate: &str,
    certificate_ip: Option<std::net::Ipv4Addr>,
    timeout: Duration,
) -> Result<(reqwest::Client, String), LanError> {
    if address.port() == 0 || !is_local_address(*address.ip()) {
        return Err(LanError::InvalidInput(
            "Choose a private IPv4 or loopback address with a port.".into(),
        ));
    }
    if certificate.len() > MAX_ENCODED_CERT_BYTES {
        return Err(invalid_certificate());
    }
    let certificate = STANDARD
        .decode(certificate)
        .map_err(|_| invalid_certificate())?;
    let certificate = CertificateDer::from(certificate);
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut verifier = PinnedVerifier::new(certificate, Arc::clone(&provider))?;
    if let Some(ip) = certificate_ip {
        if !is_local_address(ip) {
            return Err(invalid_certificate());
        }
        verifier.original_name = Some(ServerName::from(ip));
    }
    let tls = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| LanError::Protocol)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    let http = reqwest::Client::builder()
        .use_preconfigured_tls(tls)
        .https_only(true)
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_proxy()
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .build()?;
    Ok((http, format!("https://{address}")))
}

fn invalid_certificate() -> LanError {
    LanError::InvalidInput("The device certificate is invalid.".into())
}

#[derive(Debug)]
struct PinnedVerifier {
    certificate: CertificateDer<'static>,
    webpki: Arc<WebPkiServerVerifier>,
    original_name: Option<ServerName<'static>>,
}

impl PinnedVerifier {
    fn new(
        certificate: CertificateDer<'static>,
        provider: Arc<rustls::crypto::CryptoProvider>,
    ) -> Result<Self, LanError> {
        let mut roots = RootCertStore::empty();
        roots
            .add(certificate.clone())
            .map_err(|_| invalid_certificate())?;
        let webpki = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider)
            .build()
            .map_err(|_| invalid_certificate())?;
        Ok(Self {
            certificate,
            webpki,
            original_name: None,
        })
    }
}

impl ServerCertVerifier for PinnedVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        if end_entity.as_ref() != self.certificate.as_ref() {
            return Err(TlsError::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure,
            ));
        }
        // Retain the ordinary hostname/IP and certificate validity checks after matching the pin.
        let server_name = self.original_name.as_ref().unwrap_or(server_name);
        self.webpki
            .verify_server_cert(end_entity, intermediates, server_name, ocsp, now)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        self.webpki.verify_tls12_signature(message, cert, signature)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        self.webpki.verify_tls13_signature(message, cert, signature)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.webpki.supported_verify_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_exact_certificate_and_ip_subject_alt_name() {
        let certificate = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()])
            .unwrap()
            .cert;
        let replacement = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()])
            .unwrap()
            .cert;
        let pinned = PinnedVerifier::new(
            certificate.der().clone(),
            Arc::new(rustls::crypto::ring::default_provider()),
        )
        .unwrap();
        let correct_ip = ServerName::try_from("127.0.0.1").unwrap();
        let other_ip = ServerName::try_from("127.0.0.2").unwrap();
        let now = UnixTime::now();

        assert!(pinned
            .verify_server_cert(certificate.der(), &[], &correct_ip, &[], now)
            .is_ok());
        assert!(pinned
            .verify_server_cert(certificate.der(), &[], &other_ip, &[], now)
            .is_err());
        assert!(matches!(
            pinned.verify_server_cert(replacement.der(), &[], &correct_ip, &[], now),
            Err(TlsError::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure
            ))
        ));
    }
}
