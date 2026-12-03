use anyhow::{Context, Result, ensure};
use rustls::{
    ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
};
use zeroize::Zeroizing;

const PEM_LIMIT: u64 = 128 * 1024;

fn open_regular(path: &Path, private: bool) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32)
        .open(path)
        .with_context(|| format!("cannot open TLS file {}", path.display()))?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= PEM_LIMIT,
        "TLS paths must be regular PEM files up to 128 KiB"
    );
    ensure!(
        !private || meta.permissions().mode() & 0o077 == 0,
        "TLS private key must not be accessible to group or other users"
    );
    Ok(file)
}
fn write_new(parent: &Path, path: &Path, bytes: &[u8]) -> Result<()> {
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(())
}
fn present(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub fn ensure_local(config: &Path) -> Result<(PathBuf, PathBuf)> {
    let dir = config
        .parent()
        .context("config directory unavailable")?
        .join("portal-tls");
    match fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => File::open(dir.parent().context("TLS parent unavailable")?)?.sync_all()?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    };
    let meta = fs::symlink_metadata(&dir)?;
    ensure!(
        meta.is_dir() && meta.permissions().mode() & 0o077 == 0,
        "portal-tls must be a private directory, not a symlink"
    );
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32)
        .mode(0o600)
        .open(dir.join("cert.lock"))?;
    ensure!(
        lock.metadata()?.is_file(),
        "TLS lock must be a regular file"
    );
    lock.lock()?;
    let cert = dir.join("cert.pem");
    let key = dir.join("key.pem");
    match (present(&cert)?, present(&key)?) {
        (true, true) => {}
        (false, false) => {
            let mut params = rcgen::CertificateParams::new(vec!["127.0.0.1".to_owned()])?;
            params
                .distinguished_name
                .push(rcgen::DnType::CommonName, "Lauren local portal");
            let time = time::OffsetDateTime::now_utc();
            params.not_before = time - time::Duration::minutes(5);
            params.not_after = time + time::Duration::days(90);
            params.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
            params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
            let pair = rcgen::KeyPair::generate()?;
            let cert_bytes = params.self_signed(&pair)?.pem();
            let secret = Zeroizing::new(pair.serialize_pem());
            write_new(&dir, &key, secret.as_bytes())?;
            write_new(&dir, &cert, cert_bytes.as_bytes())?;
            File::open(&dir)?.sync_all()?;
        }
        _ => anyhow::bail!(
            "incomplete portal TLS files; move the private portal-tls folder aside before regenerating"
        ),
    }
    Ok((cert, key))
}
pub struct Identity {
    pub acceptor: tokio_rustls::TlsAcceptor,
    pub sha256: String,
}
pub fn load(cert: &Path, key: &Path) -> Result<Identity> {
    let mut pem = Vec::new();
    open_regular(cert, false)?
        .take(PEM_LIMIT + 1)
        .read_to_end(&mut pem)?;
    ensure!(
        (pem.len() as u64) <= PEM_LIMIT,
        "TLS certificate file exceeds 128 KiB"
    );
    let mut secret = Zeroizing::new(Vec::new());
    open_regular(key, true)?
        .take(PEM_LIMIT + 1)
        .read_to_end(&mut secret)?;
    ensure!(
        (secret.len() as u64) <= PEM_LIMIT,
        "TLS key file exceeds 128 KiB"
    );
    let chain = CertificateDer::pem_slice_iter(&pem)
        .collect::<Result<Vec<_>, _>>()
        .context("cannot parse TLS certificate chain")?;
    let leaf = chain
        .first()
        .context("no certificate in TLS certificate file")?;
    let sha256 = ring::digest::digest(&ring::digest::SHA256, leaf.as_ref())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":");
    let key = PrivateKeyDer::from_pem_slice(&secret).context("cannot parse TLS private key")?;
    let mut server =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .context("TLS certificate and private key must match")?;
    server.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Identity {
        acceptor: Arc::new(server).into(),
        sha256,
    })
}
