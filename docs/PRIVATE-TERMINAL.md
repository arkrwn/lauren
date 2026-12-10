# Private owner terminal

The terminal is off by default and supported only on Linux. Keep it off on a
shared, proxied, or internet-facing portal. Do not forward its loopback port
through Cloudflare Tunnel, a reverse proxy, or a shared host listener.

The browser only connects to the native HTTPS loopback portal. The portal
requires an owner session, a fresh owner password and enrolled TOTP proof, and
a working security audit spool. Members, task runners and agent/model tools
cannot open or drive the terminal. A background guard closes the socket after
logout, session revocation, expiry, or inactivity. A new session requires
fresh proof even from the same account. The screen renders the terminal as
bounded plain text and does not support full-screen terminal applications.

## Operator setup

1. Use two distinct unprivileged Linux users: one for the portal and a
   dedicated owner of the terminal worker. Keep the portal’s settings, account
   database, credentials, vault, and notes under permissions that deny the
   worker UID and group. Do not reuse an operator or application user for the
   worker.
2. Install the sample
   [systemd service](../examples/systemd/lauren-private-terminal.service).
   Set its final argument to the portal UID. Add the portal user to the
   terminal group so it can connect to the socket; do not grant access in the
   other direction. The example denies network sockets, clears child
   environment variables, bounds resources, and terminates the worker's
   control group when a session ends. Do not run the worker unsupervised.
3. In the loopback portal service only, configure
   `LAUREN_PRIVATE_TERMINAL_ENABLED=1`,
   `LAUREN_TERMINAL_SOCKET=/run/lauren-terminal/worker.sock`, and
   `LAUREN_TERMINAL_WORKER_UID` to the numeric terminal UID. Configure the
   standard Lauren audit directory, and enroll owner TOTP before opening
   **Files → Private terminal**.
4. Test on a dedicated host using synthetic files. Verify the different UID,
   worker access to its own directory, denied access to portal-owned private
   files and networking, invalid/reused MFA rejection, member denial,
   and shell termination after close, logout, expiry and restart. Audit
   records identify open/close outcomes but never contain input or output.

Do not put customer data, production credentials, or the owner’s home in the
worker workspace. The worker is not a root console or a general-purpose
multi-tenant sandbox.
