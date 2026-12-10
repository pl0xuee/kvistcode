//! Opt-in HTTPS for the LAN server (`kvistcode-server --lan --https`). The host supplies the
//! certificate through a [`CertificateSource`] (the headless server makes a self-signed one
//! and keeps it in its data folder); this module serves it with rustls (ring, no OpenSSL).
//!
//! - No HSTS: the certificate is self-signed, and a browser that pinned HTTPS could never be
//!   pointed back at plain HTTP (or a renewed certificate) without clearing its data.
//! - Plain HTTP sent to the HTTPS port gets a redirect to the `https://` address instead of a
//!   dead connection, so a typed `http://` address still lands on the app.
//! - The desktop app sets no source, so its own phone server stays plain HTTP.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::http::{header, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};
use tokio::net::TcpStream;
use tokio_rustls::TlsAcceptor;

/// A certificate and its key, as the host made it.
pub struct Certificate {
    /// The certificate, DER.
    pub cert_der: Vec<u8>,
    /// Its private key, PKCS#8 DER.
    pub key_der: Vec<u8>,
    /// The host names it covers (besides IP addresses): accepted in `Host` while it is served.
    pub dns_names: Vec<String>,
    /// When to replace it (unix ms): a running server restarts with a fresh one then.
    pub renew_at: i64,
}

/// Where a server listening on an address gets its certificate.
pub trait CertificateSource: Send + Sync {
    /// A certificate valid for `ip`, made (or made again) as needed.
    fn certificate(&self, ip: IpAddr) -> Result<Certificate, String>;
}

/// The SHA-256 fingerprint of a DER certificate, as browsers show it: `AB:CD:...`.
pub fn fingerprint(cert_der: &[u8]) -> String {
    Sha256::digest(cert_der)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// What a running HTTPS server serves.
pub(crate) struct Tls {
    pub acceptor: TlsAcceptor,
    pub fingerprint: String,
    pub dns_names: Vec<String>,
    pub renew_at: i64,
}

/// A rustls server for `cert`: HTTP/1.1 only (what the accept loop speaks), TLS 1.2 and 1.3.
pub(crate) fn prepare(cert: Certificate) -> Result<Tls, String> {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    let fingerprint = fingerprint(&cert.cert_der);
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(cert.cert_der)],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.key_der)),
        )
        .map_err(|e| format!("the certificate can't be used: {e}"))?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Tls {
        acceptor: TlsAcceptor::from(Arc::new(config)),
        fingerprint,
        dns_names: cert.dns_names,
        renew_at: cert.renew_at,
    })
}

/// Whether rustls can serve `cert_der` with `key_der` (PKCS#8): both parse and the key is
/// the certificate's own. The same check the server makes when it starts.
pub fn usable(cert_der: &[u8], key_der: &[u8]) -> bool {
    prepare(Certificate {
        cert_der: cert_der.to_vec(),
        key_der: key_der.to_vec(),
        dns_names: Vec::new(),
        renew_at: 0,
    })
    .is_ok()
}

/// One accepted connection on the HTTPS port.
pub(crate) enum Accepted {
    Tls(Box<tokio_rustls::server::TlsStream<TcpStream>>),
    /// Something other than a TLS handshake: plain HTTP, answered with a redirect.
    Plain(TcpStream),
    /// Closed, timed out, or the handshake failed (a browser that doesn't trust the
    /// certificate yet hangs up during it).
    Closed,
}

/// Tells TLS from plain HTTP by the first byte (a TLS record starts with 0x16, a handshake)
/// and completes the handshake within `wait`.
pub(crate) async fn accept(stream: TcpStream, acceptor: &TlsAcceptor, wait: Duration) -> Accepted {
    let mut first = [0u8; 1];
    match tokio::time::timeout(wait, stream.peek(&mut first)).await {
        Ok(Ok(1)) => {}
        _ => return Accepted::Closed,
    }
    if first[0] != 0x16 {
        return Accepted::Plain(stream);
    }
    match tokio::time::timeout(wait, acceptor.accept(stream)).await {
        Ok(Ok(s)) => Accepted::Tls(Box::new(s)),
        Ok(Err(e)) => {
            tracing::debug!("TLS handshake not completed: {e}");
            Accepted::Closed
        }
        Err(_) => Accepted::Closed,
    }
}

/// The answer to plain HTTP on the HTTPS port: page loads go to the same path over HTTPS
/// (a temporary redirect, so nothing is remembered if HTTPS is turned off later); anything
/// else is refused, since it was already sent unencrypted.
pub(crate) fn to_https(base: &str, method: &Method, uri: &axum::http::Uri) -> Response {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return (
            StatusCode::BAD_REQUEST,
            format!("This server only speaks HTTPS. Use {base}"),
        )
            .into_response();
    }
    let path = uri.path_and_query().map(|p| p.as_str()).unwrap_or("/");
    (
        StatusCode::FOUND,
        [
            (header::LOCATION, format!("{base}{path}")),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        format!("This server uses HTTPS: {base}{path}"),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprints_look_like_the_browsers_ones() {
        let f = fingerprint(b"not really a certificate");
        assert_eq!(f.len(), 32 * 3 - 1);
        assert!(f.split(':').all(|b| b.len() == 2
            && b.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase())));
        assert_eq!(f, fingerprint(b"not really a certificate"));
        assert_ne!(f, fingerprint(b"another one"));
    }

    #[test]
    fn plain_http_is_sent_to_https() {
        let base = "https://192.168.1.20:47821";
        let uri: axum::http::Uri = "/desktop/?x=1".parse().unwrap();
        let res = to_https(base, &Method::GET, &uri);
        assert_eq!(res.status(), StatusCode::FOUND);
        assert_eq!(
            res.headers()[header::LOCATION],
            "https://192.168.1.20:47821/desktop/?x=1"
        );
        let res = to_https(base, &Method::POST, &"/api/pair".parse().unwrap());
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        assert!(res.headers().get(header::LOCATION).is_none());
    }

    struct Counting(std::sync::atomic::AtomicUsize);
    impl CertificateSource for Counting {
        fn certificate(&self, _: IpAddr) -> Result<Certificate, String> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err("no certificates here".into())
        }
    }

    /// HTTPS is for LAN access only: on loopback the server stays plain HTTP and never asks
    /// for a certificate, with or without a source (the desktop app has none).
    #[tokio::test]
    async fn https_without_lan_stays_plain() {
        let s = crate::invoke_tests::Running::start().await;
        let source = Arc::new(Counting(Default::default()));
        s.remote.set_certificates(Some(source.clone()));
        let port: u16 = s.base.rsplit(':').next().unwrap().parse().unwrap();
        s.remote
            .apply(&kvistcode_core::RemoteSettings {
                enabled: true,
                port,
                https: true,
                ..Default::default()
            })
            .await;
        let status = s.remote.status();
        assert!(status.running, "{:?}", status.error);
        assert_eq!(status.url.as_deref(), Some(&*s.base));
        assert!(status.tls_fingerprint.is_none());
        assert_eq!(source.0.load(std::sync::atomic::Ordering::SeqCst), 0);
        s.stop().await;
    }

    #[test]
    fn a_broken_certificate_is_refused() {
        let err = prepare(Certificate {
            cert_der: vec![1, 2, 3],
            key_der: vec![4, 5, 6],
            dns_names: Vec::new(),
            renew_at: 0,
        })
        .err()
        .unwrap();
        assert!(err.contains("can't be used"), "{err}");
    }
}
