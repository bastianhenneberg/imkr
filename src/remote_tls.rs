//! The certificate `imkr remote` shows the apps on its TLS port. It is made
//! once (self-signed, ECDSA P-256), kept with the other state of `imkr
//! remote` in a file only this user reads, and used again after every
//! restart. Its SHA-256 fingerprint goes into the pairing link, and the apps
//! trust exactly that certificate: no certificate authority, no name, no
//! expiry, the person scanning the link from their own screen is the trust.
//!
//! A new one (`imkr remote rotate-cert`) means every app paired before
//! refuses the machine until it is paired again.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};

use crate::locks::Recover;
use crate::seen::Seen;

/// The port the apps reach `imkr remote` on over TLS: the next after `PORT`.
pub const TLS_PORT: u16 = crate::remote::PORT + 1;

/// Certificate and private key, as PEM, in one file: written in one go, they
/// can never belong to two different certificates.
fn path(dir: &Path) -> PathBuf {
    dir.join("remote-tls.pem")
}

/// The certificate and its key.
pub struct Identity {
    cert: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
}

impl Identity {
    /// The SHA-256 of the certificate, as 64 lowercase hex digits: what the
    /// pairing link carries.
    pub fn fingerprint(&self) -> String {
        fingerprint(&self.cert)
    }

    #[cfg(test)]
    pub fn certificate(&self) -> CertificateDer<'static> {
        self.cert.clone()
    }

    #[cfg(test)]
    pub fn key(&self) -> PrivateKeyDer<'static> {
        self.key.clone_key()
    }
}

pub fn fingerprint(cert: &[u8]) -> String {
    crate::remote::hex(aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, cert).as_ref())
}

/// Whether `text` is a fingerprint as `fingerprint` writes it.
pub fn is_fingerprint(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A fingerprint for people to compare: `AB:CD:…`.
pub fn shown(fingerprint: &str) -> String {
    fingerprint
        .as_bytes()
        .chunks(2)
        .map(|pair| String::from_utf8_lossy(pair).to_ascii_uppercase())
        .collect::<Vec<_>>()
        .join(":")
}

/// The certificate in `dir`, made the first time. Two processes starting at
/// once end up with the same one: the file is only ever put there whole, and
/// only when there is none.
pub fn load_or_create(dir: &Path) -> Result<Identity> {
    let path = path(dir);
    if !path.exists() {
        let tmp = write_tmp(dir, &generate()?)?;
        // A hard link fails if the file is there: the one there wins.
        let linked = std::fs::hard_link(&tmp, &path);
        let _ = std::fs::remove_file(&tmp);
        match linked {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e).with_context(|| format!("cannot write {}", path.display())),
        }
    }
    load(&path)
}

/// A new certificate in place of the old one.
pub fn rotate(dir: &Path) -> Result<Identity> {
    let path = path(dir);
    let tmp = write_tmp(dir, &generate()?)?;
    std::fs::rename(&tmp, &path).with_context(|| format!("cannot write {}", path.display()))?;
    load(&path)
}

fn load(path: &Path) -> Result<Identity> {
    let pem = std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    from_pem(&pem).with_context(|| {
        format!(
            "{} is damaged: `imkr remote rotate-cert` makes a new one (paired apps pair again)",
            path.display()
        )
    })
}

fn from_pem(pem: &[u8]) -> Result<Identity> {
    Ok(Identity {
        cert: CertificateDer::from_pem_slice(pem)?,
        key: PrivateKeyDer::from_pem_slice(pem)?,
    })
}

/// A certificate for one pairing of machines (`pairing::pair`): its key
/// never leaves this process and is gone with it.
pub fn for_one_pairing() -> Result<Identity> {
    from_pem(generate()?.as_bytes())
}

/// A new self-signed certificate and its key, as PEM.
fn generate() -> Result<String> {
    let made = rcgen::generate_simple_self_signed(vec!["imkr-remote".to_owned()])
        .context("cannot make a certificate")?;
    Ok(format!(
        "{}{}",
        made.cert.pem(),
        made.signing_key.serialize_pem()
    ))
}

/// `pem` in a file of its own next to the certificate's, readable only by
/// this user: the key in it is the machine's identity.
fn write_tmp(dir: &Path, pem: &str) -> Result<PathBuf> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("remote-tls.pem.{}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .with_context(|| format!("cannot write {}", tmp.display()))?;
    file.write_all(pem.as_bytes())?;
    file.sync_all()?;
    Ok(tmp)
}

/// What a TLS server needs: TLS 1.3 only (both ends are imkr), no client
/// certificates (the apps log in with their token), this certificate.
pub fn server_config(identity: &Identity) -> Result<Arc<rustls::ServerConfig>> {
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])?
    .with_no_client_auth()
    .with_single_cert(vec![identity.cert.clone()], identity.key.clone_key())?;
    Ok(Arc::new(config))
}

/// The certificate a running `imkr remote` serves: read again when the file
/// changes, so `imkr remote rotate-cert` takes effect without a restart.
pub struct Served {
    dir: PathBuf,
    /// The file as last looked at, and what it held.
    cached: Mutex<(Seen, Option<Cached>)>,
}

struct Cached {
    config: Arc<rustls::ServerConfig>,
    fingerprint: String,
}

impl Served {
    /// Makes the certificate now if there is none, so a mistake shows at start.
    pub fn new(dir: &Path) -> Result<Self> {
        let served = Self {
            dir: dir.to_owned(),
            cached: Mutex::default(),
        };
        served.current()?;
        Ok(served)
    }

    /// The configuration to serve with, and the certificate's fingerprint.
    pub fn current(&self) -> Result<(Arc<rustls::ServerConfig>, String)> {
        let path = path(&self.dir);
        let mut held = self.cached.lock_ok();
        let (seen, cached) = &mut *held;
        if cached.is_some() && !path.exists() {
            bail!(
                "{} is gone: `imkr remote rotate-cert` makes a new one",
                path.display()
            );
        }
        if seen.changed(&path) || cached.is_none() {
            let read = load_or_create(&self.dir).and_then(|identity| {
                Ok(Cached {
                    config: server_config(&identity)?,
                    fingerprint: identity.fingerprint(),
                })
            });
            if read.is_err() {
                // Tried again at the next connection: the certificate from
                // before is not served on.
                *seen = Seen::default();
            }
            *cached = Some(read?);
        }
        let now = cached.as_ref().expect("set above");
        Ok((now.config.clone(), now.fingerprint.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn world(test: &str) -> PathBuf {
        let dir = crate::testdir::root().join(format!("imkr-tls-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn the_certificate_is_made_once_and_kept_private() {
        let dir = world("kept");
        let first = load_or_create(&dir).unwrap().fingerprint();
        // As after a restart: read from the file, not made again.
        let again = load_or_create(&dir).unwrap().fingerprint();
        assert_eq!(first, again);
        assert_eq!(first.len(), 64);
        assert!(
            first
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
        let mode = std::fs::metadata(path(&dir)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{mode:o}");
        // Nothing left behind next to it.
        let files: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(files, ["remote-tls.pem"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotating_makes_another_certificate_and_keeps_it() {
        let dir = world("rotate");
        let old = load_or_create(&dir).unwrap().fingerprint();
        let new = rotate(&dir).unwrap().fingerprint();
        assert_ne!(old, new);
        assert_eq!(load_or_create(&dir).unwrap().fingerprint(), new);
        let mode = std::fs::metadata(path(&dir)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{mode:o}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_running_server_takes_a_rotated_certificate() {
        let dir = world("served");
        let served = Served::new(&dir).unwrap();
        let (_, before) = served.current().unwrap();
        assert_eq!(before, load_or_create(&dir).unwrap().fingerprint());
        // Rotated within one tick of the kernel's clock: the same time.
        let old = std::fs::metadata(path(&dir)).unwrap().modified().unwrap();
        let after = rotate(&dir).unwrap().fingerprint();
        let file = std::fs::File::options().write(true).open(path(&dir));
        file.unwrap().set_modified(old).unwrap();
        assert_eq!(served.current().unwrap().1, after);
        assert_ne!(before, after);
        // Not read again for every connection once the file is at rest.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !Arc::ptr_eq(&served.current().unwrap().0, &served.current().unwrap().0) {
            assert!(std::time::Instant::now() < deadline, "read every time");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // Damaged: an error every time, never the one from before.
        std::fs::write(path(&dir), "not a certificate").unwrap();
        assert!(served.current().is_err());
        assert!(served.current().is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_file_is_not_replaced_behind_ones_back() {
        let dir = world("damaged");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(path(&dir), "not a certificate").unwrap();
        let error = load_or_create(&dir).err().unwrap();
        assert!(format!("{error:#}").contains("rotate-cert"), "{error:#}");
        assert_eq!(
            std::fs::read_to_string(path(&dir)).unwrap(),
            "not a certificate"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fingerprints_show_in_pairs() {
        assert_eq!(shown("ab01ff"), "AB:01:FF");
        assert!(is_fingerprint(&"0f".repeat(32)));
        for bad in ["", "0f", &"0F".repeat(32), &"0g".repeat(32)] {
            assert!(!is_fingerprint(bad), "{bad}");
        }
        // The SHA-256 of nothing, as everyone computes it.
        assert_eq!(
            fingerprint(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
