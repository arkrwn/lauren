//! One non-root local shell attached to an owner console session.

use anyhow::Result;
use std::{io, os::fd::OwnedFd};
use tokio::{io::unix::AsyncFd, process::Child};

pub(super) struct LocalPty {
    master: AsyncFd<OwnedFd>,
    child: Option<Child>,
}

impl LocalPty {
    #[cfg(target_os = "linux")]
    pub(super) fn spawn(shell_path: &std::path::Path) -> Result<Self> {
        use anyhow::{Context, ensure};
        use rustix::{
            fs::{OFlags, fcntl_getfl, fcntl_setfl},
            process::{geteuid, ioctl_tiocsctty, setsid},
            pty::{OpenptFlags, grantpt, ioctl_tiocgptpeer, openpt, unlockpt},
            termios::{Winsize, tcsetwinsize},
        };
        use std::{os::fd::BorrowedFd, path::PathBuf, process::Stdio};
        use tokio::process::Command;

        ensure!(!geteuid().is_root(), "The local shell cannot run as root.");
        let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
        let master = openpt(flags)?;
        grantpt(&master)?;
        unlockpt(&master)?;
        let slave = ioctl_tiocgptpeer(&master, flags)?;
        tcsetwinsize(
            &slave,
            Winsize {
                ws_row: 24,
                ws_col: 80,
                ws_xpixel: 0,
                ws_ypixel: 0,
            },
        )?;
        fcntl_setfl(&master, fcntl_getfl(&master)? | OFlags::NONBLOCK)?;
        // SAFETY: AsyncFd owns the live master descriptor until drop, and
        // this module never replaces, mutably borrows, or manually closes it.
        let master = unsafe { AsyncFd::register(master) }.map_err(|err| err.into_parts().1)?;
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute() && path.is_dir())
            .unwrap_or_else(|| PathBuf::from("/"));
        let mut shell = Command::new(shell_path);
        shell
            .arg("-i")
            .env_clear()
            .env(
                "PATH",
                "/usr/local/bin:/usr/bin:/bin:/usr/local/sbin:/usr/sbin:/sbin",
            )
            .env("HOME", &home)
            .env("SHELL", shell_path)
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .env("LANG", "C.UTF-8")
            .current_dir(home)
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave))
            .kill_on_drop(true);
        // After stdio is installed and before exec, create a session and make
        // the slave its controlling terminal. The closure only uses syscalls.
        unsafe {
            shell.pre_exec(|| {
                setsid()?;
                ioctl_tiocsctty(BorrowedFd::borrow_raw(0))?;
                Ok(())
            });
        }
        let child = shell.spawn().context("Could not start the local shell.")?;
        Ok(Self {
            master,
            child: Some(child),
        })
    }

    #[cfg(not(target_os = "linux"))]
    pub(super) fn spawn(_shell_path: &std::path::Path) -> Result<Self> {
        anyhow::bail!("The local terminal requires Linux.")
    }

    /// Sets the window size; the kernel signals the foreground job.
    pub(super) fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        rustix::termios::tcsetwinsize(
            self.master.get_ref(),
            rustix::termios::Winsize {
                ws_row: rows,
                ws_col: cols,
                ws_xpixel: 0,
                ws_ypixel: 0,
            },
        )
        .map_err(Into::into)
    }

    pub(super) async fn read(&self, output: &mut [u8]) -> io::Result<usize> {
        loop {
            let mut ready = self.master.readable().await?;
            if let Ok(result) = ready.try_io(|fd| {
                match rustix::io::read(fd.get_ref(), &mut *output) {
                    Err(rustix::io::Errno::IO) => Ok(0), // The PTY slave closed.
                    other => other.map_err(Into::into),
                }
            }) {
                return result;
            }
        }
    }

    pub(super) async fn write_all(&self, mut input: &[u8]) -> io::Result<()> {
        while !input.is_empty() {
            let mut ready = self.master.writable().await?;
            if let Ok(result) =
                ready.try_io(|fd| rustix::io::write(fd.get_ref(), input).map_err(Into::into))
            {
                let n = result?;
                if n == 0 {
                    return Err(io::ErrorKind::WriteZero.into());
                }
                input = &input[n..];
            }
        }
        Ok(())
    }
}

impl Drop for LocalPty {
    fn drop(&mut self) {
        // Closing the master also hangs up the controlling terminal, including
        // any foreground job. Deliberately detached jobs follow normal OS rules.
        let Some(mut child) = self.child.take() else {
            return;
        };
        if let Some(pid) = child
            .id()
            .and_then(|id| rustix::process::Pid::from_raw(id as i32))
        {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
        let _ = child.start_kill();
        // Explicitly wait on the running reactor; orphan cleanup alone can
        // leave a zombie until the next process activity on this runtime.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _ = child.wait().await;
            });
        }
    }
}
