# WhatsApp test handset

Use a dedicated linked-device test account and synthetic messages. Enter the
handset's international number and allowed direct-chat numbers as digits in
`lauren setup`. Save the profile before pairing. Stop the daemon first so that setup can
lock the device state for this profile.

## Pair by QR in the terminal UI

Open the WhatsApp section of `lauren setup`, select the profile, and choose
**Link with QR**. On the handset, open **Linked devices → Link a device**
and scan the QR from your private terminal. Use a terminal big enough to
show the whole QR and its border. If the QR rotates, scan the current one.
Press Esc to cancel. A first code must arrive within 30 seconds; when
WhatsApp issues codes, the full attempt can stay open for up to three
minutes. Do not restart the daemon until setup reports the attempt ended.

| Setup status | What it tells you | Next step |
| --- | --- | --- |
| No QR within 30 seconds | The server did not supply a usable code. This is different from a code that does not fit the terminal. | Check network connectivity, proxy settings and system time. Retry once, or use phone-number pairing. |
| Terminal too small | The QR arrived. The screen cannot show its full grid and mandatory border. | Maximize the terminal or reduce its font size. If it still does not fit, use phone-number pairing. Do not crop the QR. |
| Waiting for a fresh QR | The prior code expired or the connection restarted. | Wait for the next code and scan only the visible current one. |
| Account already paired | Setup found an existing linked device in this profile's state. | If this is the intended device, run the daemon instead of pairing again. Otherwise unlink it in WhatsApp and follow the state replacement guidance below. |
| Client outdated, refused, or temporarily restricted | WhatsApp reported a server-side rejection. | Update Lauren when indicated or check the handset and service status. Do not loop retries during a restriction. |

Treat the QR like a one-use credential. Do not share your screen, record
the terminal session, photograph it, or paste an image into chat. Lauren
does not print the QR payload, create an image file, or keep the QR after
the pairing screen closes. Setup verifies the linked account matches
the configured handset before reporting success. If a different handset
scanned the QR, unlink it there, stop Lauren, and move mismatched state
to a private backup before pairing the correct test handset.

## Pair by phone number (alternative)

With the daemon stopped, run `lauren whatsapp-pair PROFILE [settings.toml]`
from an interactive terminal. On the handset, open **Linked devices**,
choose the phone-number option, and enter the code displayed in the terminal.
Run `lauren run` after either pairing method succeeds.

## Dedicated handset checks

1. Send from an allowed contact and watch the model request count. Wait less
   than five minutes, then answer manually on the linked handset. Wait past
   the deadline and check for zero model requests and no assistant reply.
2. Repeat with the daemon stopped between the incoming message and the manual
   reply. Restart and check that offline sync delivers the cancellation before
   the queued assistant turn. Also verify a pending non-cancelled turn resumes
   after restart and runs only once.
3. Send another message and let five minutes elapse without replying. Confirm a
   single assistant reply. Send a follow-up within five minutes of the
   confirmed reply and verify it runs promptly. After five idle minutes, verify
   a new message waits again. A bot echo with its recorded outbound ID does
   not cancel the active window.
4. Try a non-allowlisted sender, a group message, and a separate profile.
   Watch the provider capture for cross-profile requests or cancelled turns.
   Disconnect the linked handset session and verify reconnect or explicit
   failure and clean shutdown.

The timer starts when Lauren queues an accepted direct message. On reconnect,
Lauren waits for offline sync before claiming due work. Encrypted inbound
batches persist to the queue before transport acknowledgement. The model
route checks the takeover state again after the claim. Additional
messages can be combined while it is waiting. A known manual outbound message
invalidates the pending turn and closes the active window. If an outbound event
has an unresolved contact identity, Lauren cancels pending turns conservatively.
If the handset event arrives after a model has already started, Lauren checks
for takeover again before sending. Verify delivery timing and contact identity
mapping on the test handset. WhatsApp sends complete replies.

The private `.lauren-whatsapp-PROFILE-NUMBER` directory contains the linked
device keys and pending chat data. Treat its files and offline backups as
credentials. For upgrade or rollback, stop the daemon and copy the full
directory alongside a settings and vault backup. To replace a linked device,
stop the daemon, unlink it on the handset, move the old directory to a private
backup, pair again and start with the new state.
