use anyhow::Result;
use std::ffi::OsString;

pub(crate) async fn serve(args: impl Iterator<Item = OsString>) -> Result<()> {
    #[cfg(target_os = "linux")]
    return linux::serve(args).await;
    #[cfg(not(target_os = "linux"))]
    {
        let _ = args;
        anyhow::bail!("The isolated terminal worker requires Linux.");
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use anyhow::{Context, Result, ensure};
    use std::{
        ffi::OsString,
        fs,
        os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
        path::PathBuf,
        process::Stdio,
        time::Duration,
    };
    use tokio::{io, net::UnixListener, process::Command};

    pub(super) async fn serve(mut args: impl Iterator<Item = OsString>) -> Result<()> {
        let socket = PathBuf::from(args.next().context("Missing terminal socket path.")?);
        let workspace = PathBuf::from(args.next().context("Missing terminal workspace path.")?);
        let portal_uid: u32 = args
            .next()
            .and_then(|value| value.into_string().ok())
            .context("Missing portal UID.")?
            .parse()
            .context("Invalid portal UID.")?;
        ensure!(
            args.next().is_none(),
            "Unexpected terminal worker argument."
        );
        let worker_uid = rustix::process::geteuid().as_raw();
        ensure!(
            worker_uid != 0 && portal_uid != 0 && worker_uid != portal_uid,
            "Run the terminal worker and portal as different unprivileged users."
        );
        ensure!(
            fs::read_to_string("/proc/self/status")?
                .lines()
                .any(|line| {
                    line.strip_prefix("NoNewPrivs:")
                        .is_some_and(|value| value.trim() == "1")
                }),
            "Run the worker with NoNewPrivileges=true."
        );
        ensure!(
            socket.is_absolute() && workspace.is_absolute(),
            "Use absolute paths."
        );
        let parent = socket
            .parent()
            .context("Terminal socket needs a parent directory.")?;
        let socket_dir = fs::symlink_metadata(parent)?;
        ensure!(
            socket_dir.is_dir() && socket_dir.uid() == worker_uid && socket_dir.mode() & 0o027 == 0,
            "Use a worker-owned socket directory with no group write or public access."
        );
        let workspace_meta = fs::symlink_metadata(&workspace)?;
        ensure!(
            workspace_meta.is_dir()
                && workspace_meta.uid() == worker_uid
                && workspace_meta.mode() & 0o077 == 0,
            "The terminal workspace must be a private directory owned by the worker."
        );
        ensure!(
            fs::canonicalize(&workspace)? == workspace,
            "The terminal workspace must not use symlinks."
        );
        match fs::symlink_metadata(&socket) {
            Ok(meta) => {
                ensure!(
                    meta.file_type().is_socket() && meta.uid() == worker_uid,
                    "Refusing to replace an unexpected terminal socket."
                );
                if tokio::net::UnixStream::connect(&socket).await.is_ok() {
                    anyhow::bail!("The terminal socket is already in use.");
                }
                fs::remove_file(&socket)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
        let listener = UnixListener::bind(&socket)?;
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o660))?;

        // One shell per worker lifecycle. End the unit after disconnect; the
        // service manager also kills any remaining child in its control group.
        let stream = loop {
            let (stream, _) = listener.accept().await?;
            if stream
                .peer_cred()
                .is_ok_and(|peer| peer.uid() == portal_uid)
            {
                break stream;
            }
        };
        drop(listener);
        fs::remove_file(&socket)?;
        let mut child = Command::new("/usr/bin/script")
            .args([
                "--quiet",
                "--flush",
                "--return",
                "--command",
                "/bin/sh -i",
                "/dev/null",
            ])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &workspace)
            .env("TERM", "dumb")
            .current_dir(workspace)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .process_group(0)
            .spawn()
            .context("Could not start the local terminal worker shell.")?;
        let pid = child
            .id()
            .and_then(|pid| rustix::process::Pid::from_raw(pid as i32));
        let mut input = child.stdin.take().context("Terminal input unavailable.")?;
        let mut output = child
            .stdout
            .take()
            .context("Terminal output unavailable.")?;
        let (mut read, mut write) = stream.into_split();
        tokio::select! {
            _ = io::copy(&mut read, &mut input) => (),
            _ = io::copy(&mut output, &mut write) => (),
            _ = tokio::time::sleep(Duration::from_secs(600)) => (),
        }
        if let Some(pid) = pid {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
        let _ = child.wait().await;
        Ok(())
    }
}
