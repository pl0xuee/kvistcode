//! `--https`: the server's own self-signed certificate for LAN access.
//!
//! Made on first use and kept in `<data>/tls/` (`cert.pem`, `key.pem` readable by this user
//! only, and `cert.json` saying what the certificate covers). It names the LAN address the
//! server listens on, this machine's host name, `<name>.local`, `localhost` and `127.0.0.1`,
//! and is good for two years. The same certificate is reused across restarts, so a browser
//! only warns about it once; a new one is made when the LAN address or host name changes,
//! a month before it expires, or when the files don't match. Browsers can't check a
//! self-signed certificate against anyone, so the person compares its SHA-256 fingerprint
//! (printed at startup and by `--pair`) with the one the browser shows, once.

use std::net::IpAddr;
use std::path::{Path, PathBuf};

use kvistcode_remote::tls::{fingerprint, usable, Certificate, CertificateSource};
use serde::{Deserialize, Serialize};

const DAY: i64 = 24 * 60 * 60;
/// How long a certificate is valid (Apple devices refuse anything over 825 days).
const VALID_DAYS: i64 = 730;
/// Replaced this long before it expires.
const RENEW_DAYS: i64 = 30;

/// What `cert.json` records about `cert.pem`.
#[derive(Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
struct Meta {
    /// Every name and address the certificate covers, in order.
    names: Vec<String>,
    /// Unix seconds.
    not_after: i64,
    fingerprint: String,
}

/// The certificate on disk, read or freshly made.
#[derive(Debug)]
pub struct Made {
    pub cert_der: Vec<u8>,
    pub key_der: Vec<u8>,
    pub names: Vec<String>,
    /// Unix seconds.
    pub not_after: i64,
    pub fingerprint: String,
    /// Made just now (not reused from disk).
    pub fresh: bool,
}

/// The certificates of one data folder.
pub struct Store {
    dir: PathBuf,
    /// This machine's host name, lowercase (`None` when it can't be used in a certificate).
    host: Option<String>,
}

impl Store {
    pub fn new(data_dir: &Path) -> Store {
        Store::with_host(data_dir, gethostname::gethostname().to_str())
    }

    fn with_host(data_dir: &Path, host: Option<&str>) -> Store {
        Store {
            dir: data_dir.join("tls"),
            host: host.map(str::to_ascii_lowercase).filter(|h| valid_name(h)),
        }
    }

    /// What a certificate for a server on `ip` covers: the address first, then the names.
    fn names_for(&self, ip: IpAddr) -> Vec<String> {
        let mut names = vec![ip.to_string()];
        if let Some(host) = &self.host {
            names.push(host.clone());
            let label = host.split('.').next().unwrap_or(host);
            names.push(format!("{label}.local"));
        }
        names.push("localhost".into());
        names.push("127.0.0.1".into());
        let mut seen = std::collections::HashSet::new();
        names.retain(|n| seen.insert(n.clone()));
        names
    }

    /// The certificate for `ip` at `now` (unix seconds): the stored one while it still fits,
    /// otherwise a new one, saved first.
    pub fn load_or_make(&self, ip: IpAddr, now: i64) -> Result<Made, String> {
        let names = self.names_for(ip);
        if let Some(made) = self
            .load()
            .filter(|m| m.names == names && m.not_after - RENEW_DAYS * DAY > now)
        {
            return Ok(made);
        }
        let made = make(&names, now)?;
        self.save(&made)?;
        Ok(made)
    }

    /// The stored certificate, if its three files are there and agree with each other: the
    /// details name this certificate, and the key is its own (else HTTPS couldn't start).
    fn load(&self) -> Option<Made> {
        use rustls_pki_types::pem::PemObject;
        use rustls_pki_types::{CertificateDer, PrivatePkcs8KeyDer};
        let meta: Meta =
            serde_json::from_slice(&std::fs::read(self.dir.join("cert.json")).ok()?).ok()?;
        let cert = CertificateDer::from_pem_file(self.dir.join("cert.pem")).ok()?;
        let key = PrivatePkcs8KeyDer::from_pem_file(self.dir.join("key.pem")).ok()?;
        let fingerprint = fingerprint(&cert);
        let agree = fingerprint == meta.fingerprint && usable(&cert, key.secret_pkcs8_der());
        agree.then(|| Made {
            cert_der: cert.to_vec(),
            key_der: key.secret_pkcs8_der().to_vec(),
            names: meta.names,
            not_after: meta.not_after,
            fingerprint,
            fresh: false,
        })
    }

    fn save(&self, made: &Made) -> Result<(), String> {
        let fail = |what: &str, e: std::io::Error| {
            format!(
                "couldn't save the certificate's {what} in {}: {e}",
                self.dir.display()
            )
        };
        private_dir(&self.dir).map_err(|e| fail("folder", e))?;
        let cert = pem("CERTIFICATE", &made.cert_der);
        let key = pem("PRIVATE KEY", &made.key_der);
        let meta = serde_json::to_vec_pretty(&Meta {
            names: made.names.clone(),
            not_after: made.not_after,
            fingerprint: made.fingerprint.clone(),
        })
        .map_err(|e| e.to_string())?;
        // The key first: a crash in between leaves files that don't agree (`load` checks the
        // key against the certificate, and the certificate against the details), and the
        // next start makes a new certificate.
        write_atomic(&self.dir.join("key.pem"), key.as_bytes(), true)
            .map_err(|e| fail("key", e))?;
        write_atomic(&self.dir.join("cert.pem"), cert.as_bytes(), false)
            .map_err(|e| fail("certificate", e))?;
        write_atomic(&self.dir.join("cert.json"), &meta, false).map_err(|e| fail("details", e))
    }
}

impl CertificateSource for Store {
    fn certificate(&self, ip: IpAddr) -> Result<Certificate, String> {
        let made = self.load_or_make(ip, now())?;
        if made.fresh {
            tracing::info!(fingerprint = %made.fingerprint, names = ?made.names, "made a new HTTPS certificate");
        }
        Ok(Certificate {
            dns_names: made
                .names
                .iter()
                .filter(|n| n.parse::<IpAddr>().is_err())
                .cloned()
                .collect(),
            renew_at: (made.not_after - RENEW_DAYS * DAY) * 1000,
            cert_der: made.cert_der,
            key_der: made.key_der,
        })
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// A host name a certificate can carry (and a browser can type): letters, digits, `-` and `.`.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && !name.starts_with(['.', '-'])
        && !name.ends_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
        && name.parse::<IpAddr>().is_err()
}

/// A new self-signed ECDSA P-256 certificate for `names`, valid from a day before `now`.
fn make(names: &[String], now: i64) -> Result<Made, String> {
    use rcgen::{
        CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, KeyPair,
        KeyUsagePurpose,
    };
    let fail = |e: rcgen::Error| format!("couldn't make a certificate: {e}");
    let at = |secs: i64| {
        time::OffsetDateTime::from_unix_timestamp(secs)
            .map_err(|e| format!("couldn't make a certificate: {e}"))
    };
    let key = KeyPair::generate().map_err(fail)?;
    let mut params = CertificateParams::new(names.to_vec()).map_err(fail)?;
    let mut dn = DistinguishedName::new();
    dn.push(DnType::OrganizationName, "Kvistcode");
    dn.push(
        DnType::CommonName,
        format!("Kvistcode server {}", names.get(1).unwrap_or(&names[0])),
    );
    params.distinguished_name = dn;
    let not_after = now + VALID_DAYS * DAY;
    params.not_before = at(now - DAY)?;
    params.not_after = at(not_after)?;
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let cert = params.self_signed(&key).map_err(fail)?;
    let cert_der = cert.der().to_vec();
    Ok(Made {
        fingerprint: fingerprint(&cert_der),
        cert_der,
        key_der: key.serialize_der(),
        names: names.to_vec(),
        not_after,
        fresh: true,
    })
}

fn pem(label: &str, der: &[u8]) -> String {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = format!("-----BEGIN {label}-----\n");
    for line in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(line).unwrap_or_default());
        out.push('\n');
    }
    out.push_str(&format!("-----END {label}-----\n"));
    out
}

fn private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(dir)
}

/// Writes through a temporary file and a rename; `private`: readable by this user only, from
/// the moment the file exists.
fn write_atomic(path: &Path, data: &[u8], private: bool) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(if private { 0o600 } else { 0o644 });
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut file = options.open(&tmp)?;
    file.write_all(data)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Dir {
            let dir =
                std::env::temp_dir().join(format!("kvistcode-tls-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Dir(dir)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Now, so a certificate made in a test is also the one `certificate()` (on the real clock) finds.
    static NOW: std::sync::LazyLock<i64> = std::sync::LazyLock::new(now);
    fn lan() -> IpAddr {
        "192.168.1.20".parse().unwrap()
    }

    #[test]
    fn a_certificate_is_made_once_and_reused() {
        let dir = Dir::new("reuse");
        let store = Store::with_host(&dir.0, Some("Box"));
        let first = store.load_or_make(lan(), *NOW).unwrap();
        assert!(first.fresh);
        assert_eq!(
            first.names,
            ["192.168.1.20", "box", "box.local", "localhost", "127.0.0.1"]
        );
        assert_eq!(first.not_after, *NOW + VALID_DAYS * DAY);
        // A restart (a new store on the same folder) gets the same certificate back.
        let again = Store::with_host(&dir.0, Some("box"))
            .load_or_make(lan(), *NOW + DAY)
            .unwrap();
        assert!(!again.fresh);
        assert_eq!(again.fingerprint, first.fingerprint);
        assert_eq!(again.cert_der, first.cert_der);
        assert_eq!(again.key_der, first.key_der);
        // And rustls accepts it.
        let source: &dyn CertificateSource = &store;
        let cert = source.certificate(lan()).unwrap();
        assert_eq!(cert.dns_names, ["box", "box.local", "localhost"]);
        assert_eq!(fingerprint(&cert.cert_der), first.fingerprint);
    }

    #[cfg(unix)]
    #[test]
    fn the_key_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = Dir::new("private");
        Store::with_host(&dir.0, Some("box"))
            .load_or_make(lan(), *NOW)
            .unwrap();
        let mode = |p: &str| {
            std::fs::metadata(dir.0.join(p))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        assert_eq!(mode("tls"), 0o700);
        assert_eq!(mode("tls/key.pem"), 0o600);
        let key = std::fs::read_to_string(dir.0.join("tls/key.pem")).unwrap();
        assert!(key.starts_with("-----BEGIN PRIVATE KEY-----\n"));
        let cert = std::fs::read_to_string(dir.0.join("tls/cert.pem")).unwrap();
        assert!(cert.starts_with("-----BEGIN CERTIFICATE-----\n"));
    }

    #[test]
    fn a_new_address_or_host_name_gets_a_new_certificate() {
        let dir = Dir::new("address");
        let first = Store::with_host(&dir.0, Some("box"))
            .load_or_make(lan(), *NOW)
            .unwrap();
        let moved = Store::with_host(&dir.0, Some("box"))
            .load_or_make("10.0.0.7".parse().unwrap(), *NOW)
            .unwrap();
        assert!(moved.fresh);
        assert_ne!(moved.fingerprint, first.fingerprint);
        assert_eq!(moved.names[0], "10.0.0.7");
        let renamed = Store::with_host(&dir.0, Some("other"))
            .load_or_make("10.0.0.7".parse().unwrap(), *NOW)
            .unwrap();
        assert!(renamed.fresh);
        assert!(renamed.names.contains(&"other.local".to_string()));
    }

    #[test]
    fn a_certificate_is_replaced_before_it_expires() {
        let dir = Dir::new("expiry");
        let store = Store::with_host(&dir.0, Some("box"));
        let first = store.load_or_make(lan(), *NOW).unwrap();
        let renew_at = first.not_after - RENEW_DAYS * DAY;
        assert!(!store.load_or_make(lan(), renew_at - 1).unwrap().fresh);
        let renewed = store.load_or_make(lan(), renew_at).unwrap();
        assert!(renewed.fresh);
        assert_eq!(renewed.not_after, renew_at + VALID_DAYS * DAY);
        let cert = store.certificate(lan()).unwrap();
        assert!(cert.renew_at > now() * 1000);
    }

    #[test]
    fn files_that_dont_agree_are_replaced() {
        let dir = Dir::new("broken");
        let store = Store::with_host(&dir.0, Some("box"));
        let first = store.load_or_make(lan(), *NOW).unwrap();
        // Another certificate's file in place of ours (half a restore, say).
        let other = make(&first.names, *NOW).unwrap();
        std::fs::write(
            dir.0.join("tls/cert.pem"),
            pem("CERTIFICATE", &other.cert_der),
        )
        .unwrap();
        let fixed = store.load_or_make(lan(), *NOW).unwrap();
        assert!(fixed.fresh);
        // A missing key, too.
        std::fs::remove_file(dir.0.join("tls/key.pem")).unwrap();
        assert!(store.load_or_make(lan(), *NOW).unwrap().fresh);
        // Garbage details.
        std::fs::write(dir.0.join("tls/cert.json"), "{").unwrap();
        assert!(store.load_or_make(lan(), *NOW).unwrap().fresh);
    }

    #[test]
    fn a_key_that_isnt_the_certificates_own_is_replaced() {
        let dir = Dir::new("key-mismatch");
        let store = Store::with_host(&dir.0, Some("box"));
        let first = store.load_or_make(lan(), *NOW).unwrap();
        // A crash after the new key was saved but before its certificate: the old
        // certificate and details still agree with each other, the key doesn't.
        let other = make(&first.names, *NOW).unwrap();
        std::fs::write(
            dir.0.join("tls/key.pem"),
            pem("PRIVATE KEY", &other.key_der),
        )
        .unwrap();
        let fixed = store.load_or_make(lan(), *NOW).unwrap();
        assert!(fixed.fresh, "the mismatched pair was reused");
        assert!(usable(&fixed.cert_der, &fixed.key_der));
        // And the server can start with what is on disk now.
        let again = store.load_or_make(lan(), *NOW).unwrap();
        assert!(!again.fresh);
        assert_eq!(again.fingerprint, fixed.fingerprint);
        assert!(store.certificate(lan()).is_ok());
    }

    #[test]
    fn odd_host_names_are_left_out() {
        let dir = Dir::new("names");
        let ip: IpAddr = "192.168.1.20".parse().unwrap();
        assert_eq!(
            Store::with_host(&dir.0, Some("box.example.com")).names_for(ip),
            [
                "192.168.1.20",
                "box.example.com",
                "box.local",
                "localhost",
                "127.0.0.1"
            ]
        );
        for bad in ["", "my box", "bad_name", "-x", "x.", "10.0.0.1", "\u{e5}sa"] {
            assert_eq!(
                Store::with_host(&dir.0, Some(bad)).names_for(ip),
                ["192.168.1.20", "localhost", "127.0.0.1"],
                "{bad}"
            );
        }
        assert_eq!(
            Store::with_host(&dir.0, None).names_for("127.0.0.1".parse().unwrap()),
            ["127.0.0.1", "localhost"]
        );
    }
}
