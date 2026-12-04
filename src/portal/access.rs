//! A private TLS socket reserved for the authenticated reverse proxy.
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};
use tokio::net::{UnixListener, UnixStream};

pub(super) struct Socket {
    pub listener: UnixListener,
    path: PathBuf,
    identity: (u64, u64),
    uid: u32,
}

impl Socket {
    pub fn bind(path: &Path) -> Result<Self> {
        ensure!(
            path.is_absolute(),
            "--access-socket must be an absolute path"
        );
        let parent = path.parent().context("missing access socket directory")?;
        let path = fs::canonicalize(parent)?.join(path.file_name().context("missing socket name")?);
        let root = fs::metadata(path.parent().context("missing access socket directory")?)?;
        let uid = rustix::process::geteuid().as_raw();
        ensure!(
            root.is_dir() && root.uid() == uid && root.mode() & 0o777 == 0o700,
            "access socket directory must be owner-only (0700)"
        );
        let listener = UnixListener::bind(&path).context("cannot bind private access socket")?;
        let metadata = fs::symlink_metadata(&path)?;
        let socket = Self {
            listener,
            path,
            identity: (metadata.dev(), metadata.ino()),
            uid,
        };
        fs::set_permissions(&socket.path, fs::Permissions::from_mode(0o600))?;
        Ok(socket)
    }

    pub fn allowed_peer(&self, stream: &UnixStream) -> bool {
        stream
            .peer_cred()
            .is_ok_and(|cred| cred.uid() == 0 || cred.uid() == self.uid)
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path)
            .is_ok_and(|m| m.file_type().is_socket() && (m.dev(), m.ino()) == self.identity)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub(super) fn authority(origin: &str) -> Result<String> {
    let parsed = reqwest::Url::parse(origin).context("--access-origin must be an HTTPS origin")?;
    let host = parsed
        .host_str()
        .context("--access-origin needs a hostname")?;
    ensure!(
        host.contains('.')
            && host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-')
            && host.parse::<std::net::IpAddr>().is_err()
            && origin == format!("https://{host}"),
        "--access-origin must be a canonical HTTPS hostname without a path or port"
    );
    Ok(host.to_owned())
}

// This is an additional fail-closed presence/shape check, not signature
// validation. The explicitly trusted connector verifies the Access JWT.
pub(super) fn has_assertion(value: Option<&str>) -> bool {
    value.is_some_and(|s| {
        s.len() <= 16384
            && s.split('.').count() == 3
            && s.split('.').all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            })
    })
}
