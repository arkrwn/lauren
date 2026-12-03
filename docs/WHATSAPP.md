# WhatsApp test handset

Use a dedicated linked-device test account and synthetic messages. Enter the
handset's international number and allowed direct-chat numbers as digits in
`lauren setup`. Save the profile and exit. With the daemon stopped, run
`lauren whatsapp-pair PROFILE [settings.toml]` from an interactive terminal.
On the handset, open **Linked devices**, choose the phone-number option, and
enter the pairing code displayed in the terminal. Run `lauren run` when
pairing succeeds.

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
