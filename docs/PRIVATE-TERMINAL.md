# Local owner terminal

The terminal runs an interactive shell **on the Linux machine running Lauren**.
It is off by default and only available on the native HTTPS loopback portal.
Keep it off on a shared or network-facing instance. Do not forward that
loopback portal through Cloudflare Tunnel or a reverse proxy.

## Enable

1. Run Lauren as a non-root Linux account with the permissions you intend to
   use. The terminal runs as that same OS account and can access anything that
   account can access, including Lauren files. It is not a sandbox. No
   additional local user, service or worker socket is required.
2. Set `LAUREN_PRIVATE_TERMINAL_ENABLED=1` for the loopback portal and enroll
   the owner authenticator. The standard security audit spool must be active.
3. Sign in as the owner and select **Terminal** in the dock. In **Private terminal**,
   enter the owner password and a fresh authenticator code, then select
   **Unlock terminal**. Members, model tools and task runners cannot open or
   drive the terminal.

The shell starts in the service account's home with a cleared environment.
Commands use normal OS permissions and network access; an installed `ssh`
client can be used like any other command. Lauren does not manage SSH
credentials or provide a separate remote-machine connector. The UI shows
bounded plain text and does not support full-screen terminal programs.

Lauren closes the controlling PTY and shell on close, logout, revocation or
expiry. Deliberately detached processes have normal OS lifetimes. Audit
records cover open/close outcomes without storing shell input or output.
The optional trusted reverse-proxy socket is independent of this feature
and does not enable it.
