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

The shell starts in the service account's home with a cleared environment
plus `TERM=xterm-256color`, `COLORTERM=truecolor` and `LANG=C.UTF-8`.
Commands use normal OS permissions and network access; an installed `ssh`
client can be used like any other command. Lauren does not manage SSH
credentials or provide a separate remote-machine connector.

The browser view is a full terminal emulator (xterm.js, served by Lauren
itself, with no CDN). Colors, cursor movement, mouse reporting and
full-screen programs such as `vim`, `htop`, `less` and `tmux` work, and the
PTY follows the window size. Select text to copy it, and paste with the browser's paste shortcut.
Links printed by programs are not opened.

## Options

| Variable | Default | Meaning |
| --- | --- | --- |
| `LAUREN_PRIVATE_TERMINAL_SHELL` | `/bin/sh` | Shell to start. Must be an absolute path listed in `/etc/shells`, or startup fails. |
| `LAUREN_PRIVATE_TERMINAL_MAX_MINUTES` | `9` | Hard session lifetime, 1 to 240 minutes, counted from unlock. |

A session also ends after 60 seconds without an attached browser tab, so a
closed tab does not leave a shell behind.

## Transport

Output and keystrokes travel over one WebSocket at
`/api/workspace/terminal/stream` on the same loopback origin. The upgrade
needs the owner session cookie and an `Origin` header equal to the portal
origin, and is refused with forwarding headers or a query string. The
session id goes in the first message, not the URL, so it does not reach
logs. One tab can attach to a session at a time. Frames are capped at
64 KiB, and an invalid control message closes the stream.

Lauren closes the controlling PTY and shell on close, logout, revocation or
expiry. Deliberately detached processes have normal OS lifetimes. Audit
records cover open/close outcomes without storing shell input or output.
The optional trusted reverse-proxy socket is independent of this feature
and does not enable it.
