use std::{net::SocketAddrV4, sync::Arc, time::Duration};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use reqwest::{
    header::{HeaderValue, ACCEPT, ACCEPT_ENCODING, AUTHORIZATION},
    Method, RequestBuilder, Response, StatusCode,
};
use rustls::{
    client::{
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        WebPkiServerVerifier,
    },
    pki_types::{CertificateDer, ServerName, UnixTime},
    CertificateError, ClientConfig, DigitallySignedStruct, Error as TlsError, RootCertStore,
    SignatureScheme,
};
use serde::de::DeserializeOwned;

use crate::{
    is_local_address, ApiError, CopyQuery, KnownCopy, LanError, PairRequest, PairResponse,
    PairedDevice, PairingInvite, RemoteDownload, RemoteProbe, RemoteRequest, SizeRequest,
    SpaceStatus, SUGGEST_FILENAME,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const JSON_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_JSON_BYTES: usize = 64 * 1024;
const MAX_ENCODED_CERT_BYTES: usize = 16 * 1024;

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    origin: String,
    authorization: HeaderValue,
}

pub async fn pair(invite: PairingInvite, device_name: String) -> Result<PairedDevice, LanError> {
    pair_with_return(invite, device_name, None, None).await
}

/// Offer a separate single-use invitation over the pinned connection. A receiver
/// that only supports one direction still completes the original pairing.
pub async fn pair_with_return(
    invite: PairingInvite,
    device_name: String,
    back: Option<crate::IssuedInvite>,
    previous: Option<&PairedDevice>,
) -> Result<PairedDevice, LanError> {
    let (return_invite, local_peer_id) = back.map(|back| (back.invite, back.peer_id)).unzip();
    validate_token(&invite.token)?;
    // A new code can upgrade an existing link without changing who owns its
    // earlier submissions. Only authenticate to the exact same pinned receiver.
    let previous = previous.filter(|device| {
        device.address.port() == invite.address.port() && device.certificate == invite.certificate
    });
    let request = match previous {
        Some(device) => {
            let mut candidate = device.clone();
            candidate.certificate_ip.get_or_insert(*device.address.ip());
            candidate.address = invite.address;
            Client::new(&candidate)?.request(Method::POST, "/v1/pair")
        }
        None => {
            let (http, origin) = transport(
                invite.address,
                &invite.certificate,
                invite.certificate_ip,
                READ_TIMEOUT,
            )?;
            http.post(format!("{origin}/v1/pair"))
        }
    };
    let response: PairResponse = send_json(request.json(&PairRequest {
        return_invite,
        token: invite.token,
        device_name,
    }))
    .await?;
    if !valid_id(&response.peer_id) || validate_token(&response.token).is_err() {
        return Err(LanError::Protocol);
    }
    // Renewing just the outgoing direction doesn't revoke a saved incoming grant.
    let local_peer_id = match local_peer_id {
        Some(id) => response.paired_back.then_some(id),
        None => previous
            .filter(|device| device.peer_id == response.peer_id)
            .and_then(|device| device.local_peer_id.clone()),
    };
    Ok(PairedDevice {
        local_peer_id,
        address: invite.address,
        // Save the SAN used for the successful TLS handshake. Re-pairing
        // an existing pin must not replace it with unverified code metadata.
        certificate_ip: match previous {
            Some(device) => device.certificate_ip.or_else(|| {
                (device.address.ip() != invite.address.ip()).then_some(*device.address.ip())
            }),
            None => invite.certificate_ip,
        },
        certificate: invite.certificate,
        peer_id: response.peer_id,
        token: response.token,
        device_name: response.device_name,
    })
}

impl Client {
    pub fn new(device: &PairedDevice) -> Result<Self, LanError> {
        Self::with_timeout(device, READ_TIMEOUT)
    }

    fn with_timeout(device: &PairedDevice, timeout: Duration) -> Result<Self, LanError> {
        validate_token(&device.token)?;
        let mut authorization = HeaderValue::from_str(&format!("Bearer {}", device.token))
            .map_err(|_| invalid_token())?;
        authorization.set_sensitive(true);
        let (http, origin) = transport(
            device.address,
            &device.certificate,
            device.certificate_ip,
            timeout,
        )?;
        Ok(Self {
            http,
            origin,
            authorization,
        })
    }

    pub async fn status(&self) -> Result<SpaceStatus, LanError> {
        send_json(self.request(Method::GET, "/v1/status")).await
    }

    fn probe_request(&self, url: &str) -> RequestBuilder {
        self.request(Method::POST, "/v1/downloads/size")
            .json(&SizeRequest {
                url: url.to_owned(),
            })
    }

    pub async fn probe_size(&self, url: &str) -> Result<Option<u64>, LanError> {
        let response: RemoteProbe = send_json(self.probe_request(url)).await?;
        Ok(response.size_bytes)
    }

    /// Ask the receiver for both values from its single origin request.
    /// Older receivers ignore the hint and choose a filename from the URL.
    pub async fn probe_download(&self, url: &str) -> Result<RemoteProbe, LanError> {
        send_json(self.probe_request(url).header(SUGGEST_FILENAME, "1")).await
    }

    pub async fn submit(&self, request: RemoteRequest) -> Result<RemoteDownload, LanError> {
        send_json(self.request(Method::POST, "/v1/downloads").json(&request)).await
    }

    pub async fn download(&self, id: &str) -> Result<RemoteDownload, LanError> {
        check_id(id)?;
        send_json(self.request(Method::GET, &format!("/v1/downloads/{id}"))).await
    }

    pub async fn find_copy(&self, query: CopyQuery) -> Result<Option<KnownCopy>, LanError> {
        send_json(self.request(Method::POST, "/v1/copies/find").json(&query)).await
    }

    pub async fn open_copy(&self, id: &str) -> Result<Response, LanError> {
        check_id(id)?;
        let response = self
            .request(Method::GET, &format!("/v1/copies/{id}"))
            .header(ACCEPT, "application/octet-stream")
            .header(ACCEPT_ENCODING, "identity")
            .send()
            .await?;
        if response.status() == StatusCode::OK {
            return Ok(response);
        }
        tokio::time::timeout(JSON_TIMEOUT, check_status(response))
            .await
            .map_err(|_| LanError::Unavailable)??;
        Err(LanError::Protocol)
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.origin))
            .header(AUTHORIZATION, self.authorization.clone())
    }
}

#[cfg(feature = "host")]
impl PairedDevice {
    pub async fn send_handoff(
        &self,
        engine: &bododownload_engine::Engine,
        id: &str,
    ) -> Result<RemoteDownload, LanError> {
        if let Some(wait) = engine.waiting_reason() {
            return Err(LanError::InvalidInput(wait.to_owned()));
        }
        let source = engine
            .export_handoff(id)
            .await
            .map_err(|error| match error {
                bododownload_engine::Error::NoResumableProgress => LanError::InvalidInput(
                    "This download has no reusable ranges. Resume it here instead.".into(),
                ),
                other => LanError::Engine(other),
            })?;
        // reqwest starts its response timer when the request starts. Uploads
        // may last much longer than control requests. Watch for stalls instead.
        let client = Client::with_timeout(self, crate::HANDOFF_TIMEOUT)?;
        // A previous upload may have committed before its connection dropped.
        // Older hosts have no receipt endpoint and still accept a single POST.
        let status = client
            .request(Method::POST, "/v1/handoff/status")
            .header(ACCEPT, "application/json")
            .timeout(JSON_TIMEOUT)
            .body(source.metadata()?)
            .send()
            .await?;
        if let Some(download) = handoff_receipt(status).await? {
            return Ok(download);
        }
        let (progress, mut observed) = tokio::sync::watch::channel(());
        let chunks =
            futures_util::stream::try_unfold((source, progress), |(mut source, progress)| async {
                let chunk = source.next_chunk().await?;
                progress.send_replace(());
                Ok::<_, bododownload_engine::Error>(chunk.map(|chunk| (chunk, (source, progress))))
            });
        let sending = client
            .request(Method::POST, "/v1/handoff")
            .header(ACCEPT, "application/json")
            .body(reqwest::Body::wrap_stream(chunks))
            .send();
        tokio::pin!(sending);
        let response = loop {
            tokio::select! {
                response = &mut sending => break response?,
                changed = tokio::time::timeout(Duration::from_secs(90), observed.changed()) => {
                    if changed.map_err(|_| LanError::Unavailable)?.is_err() {
                        break tokio::time::timeout(Duration::from_secs(90), sending).await
                            .map_err(|_| LanError::Unavailable)??;
                    }
                }
            }
        };
        tokio::time::timeout(JSON_TIMEOUT, decode_json(response))
            .await
            .map_err(|_| LanError::Unavailable)?
    }
}

#[cfg(feature = "host")]
async fn handoff_receipt(response: Response) -> Result<Option<RemoteDownload>, LanError> {
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    decode_json(response).await
}

fn transport(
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

async fn send_json<T: DeserializeOwned>(request: RequestBuilder) -> Result<T, LanError> {
    let response = request
        .header(ACCEPT, "application/json")
        .timeout(JSON_TIMEOUT)
        .send()
        .await?;
    decode_json(response).await
}

async fn decode_json<T: DeserializeOwned>(response: Response) -> Result<T, LanError> {
    let response = check_status(response).await?;
    Ok(serde_json::from_slice(&read_json_body(response).await?)?)
}

async fn check_status(response: Response) -> Result<Response, LanError> {
    if response.status().is_success() {
        return Ok(response);
    }
    let body = read_json_body(response).await?;
    let error = serde_json::from_slice::<ApiError>(&body).map_err(|_| LanError::Protocol)?;
    Err(LanError::Remote(error))
}

async fn read_json_body(mut response: Response) -> Result<Vec<u8>, LanError> {
    let length = response.content_length().unwrap_or(0);
    if length > MAX_JSON_BYTES as u64 {
        return Err(LanError::Protocol);
    }
    let mut body = Vec::with_capacity(length as usize);
    while let Some(chunk) = response.chunk().await? {
        if chunk.len() > MAX_JSON_BYTES - body.len() {
            return Err(LanError::Protocol);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn check_id(id: &str) -> Result<(), LanError> {
    if valid_id(id) {
        return Ok(());
    }
    Err(LanError::InvalidInput(
        "The download or copy identifier is invalid.".into(),
    ))
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn validate_token(token: &str) -> Result<(), LanError> {
    if token.is_empty()
        || token.len() > 256
        || !token.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'+' | b'/' | b'=')
        })
    {
        return Err(invalid_token());
    }
    Ok(())
}

fn invalid_token() -> LanError {
    LanError::InvalidInput("The pairing or device credential is invalid.".into())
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
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    #[test]
    fn legacy_size_responses_need_no_filename_and_roundtrip_unchanged() {
        let legacy = serde_json::json!({"sizeBytes": 42});
        let probe: RemoteProbe = serde_json::from_value(legacy.clone()).unwrap();
        assert_eq!(probe.size_bytes, Some(42));
        assert_eq!(probe.file_name, None);
        assert_eq!(serde_json::to_value(probe).unwrap(), legacy);
    }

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

    #[test]
    fn rejects_outside_addresses_and_reserved_path_characters() {
        let public = "8.8.8.8:443".parse().unwrap();
        let no_port = "127.0.0.1:0".parse().unwrap();
        assert!(
            matches!(transport(public, "", None, READ_TIMEOUT), Err(LanError::InvalidInput(message)) if message.contains("address"))
        );
        assert!(
            matches!(transport(no_port, "", None, READ_TIMEOUT), Err(LanError::InvalidInput(message)) if message.contains("address"))
        );
        for id in [
            "..",
            "../pair",
            "name?query",
            "name%2Fstatus",
            "name#later",
            "",
        ] {
            assert!(check_id(id).is_err());
        }
        assert!(check_id("AZ_12-89").is_ok());
        assert!(validate_token("token\r\nsecond-header").is_err());
    }

    #[cfg(feature = "host")]
    #[tokio::test]
    async fn receipt_falls_back_for_legacy_hosts_but_propagates_access_errors() {
        let response = |status, body: &'static str| {
            axum::http::Response::builder()
                .status(status)
                .body(body)
                .unwrap()
                .into()
        };
        assert!(handoff_receipt(response(404, "")).await.unwrap().is_none());
        assert!(handoff_receipt(response(200, "null"))
            .await
            .unwrap()
            .is_none());
        let denied = response(401, r#"{"code":"unauthorized","message":"Access revoked"}"#);
        assert!(
            matches!(handoff_receipt(denied).await, Err(LanError::Remote(e)) if e.code == "unauthorized")
        );
        assert!(handoff_receipt(response(200, "bad data")).await.is_err());
    }

    #[tokio::test]
    async fn limits_chunked_control_responses_without_content_length() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 1_024];
            socket.read(&mut request).await.unwrap();
            let mut framed = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
            framed.extend_from_slice(format!("{:x}\r\n", MAX_JSON_BYTES + 1).as_bytes());
            framed.resize(framed.len() + MAX_JSON_BYTES + 1, b' ');
            framed.extend_from_slice(b"\r\n0\r\n\r\n");
            socket.write_all(&framed).await.unwrap();
        });
        let response = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap()
            .get(format!("http://{address}"))
            .send()
            .await
            .unwrap();
        assert!(response.content_length().is_none());
        assert!(matches!(
            read_json_body(response).await,
            Err(LanError::Protocol)
        ));
        server.await.unwrap();
    }
}
