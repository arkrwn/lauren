# Lauren interactive setup

Run `lauren setup` in a private working directory. It starts from an empty
directory or reopens an existing Lauren configuration. No manual TOML editing
or shell export is required for interactive use. `lauren tui` is an alias.

1. Use **Tab / Up / Down** to navigate and **Enter** to replace an existing
   value. **Space** toggles a switch or changes the protocol. **F2** selects
   another saved profile and **F3** begins a separate profile.
2. Press **F7** to cycle through OpenRouter, DeepSeek, OpenAI, Anthropic, and
   custom OpenAI- or Anthropic-compatible presets. For a custom provider, set
   its API base URL (include `/v1` if your provider requires it). Check the
   address before pasting an API key: catalog requests send the key to that
   endpoint. Changing the provider, protocol, or URL clears any entered key.
3. Paste the API key into the masked **API key** field and press **F4**.
   Type to filter models, use the arrow keys, then press **Enter** to select.
   You can enter a model ID manually if a provider omits the catalog endpoint.
   Catalog visibility does not guarantee access or a successful generation.
4. To enable **Telegram**, obtain a bot token from Telegram's BotFather and
   enter it and your positive numeric Telegram user ID. Use a dedicated test
   bot. Do not run two pollers for the same bot account. The allowlist is for
   user IDs, not usernames or group IDs. Lauren replies in the direct chat.
5. To enable **Slack**, create a Socket Mode app using the
   [example manifest](slack-app.example.yaml), install it to your test workspace,
   and enter the app token (`xapp-` with `connections:write`) and bot token
   (`xoxb-`). Enter allowed user IDs, and list only channels you intend to
   enable. Lauren posts replies in threads. Invite the bot to test channels.
6. **F5** checks enabled chat credentials without sending a message. It does not
   prove that live events reach the daemon. Create a vault passphrase (12+
   bytes) and confirm it, or enter the existing vault passphrase. **F6** saves.
   Secrets go to the encrypted vault; settings store only their references.
   If a legacy configuration previously used environment variables, leave those
   variables available for the first save so Lauren can import credentials for
   other configured profiles rather than break them.
7. Press **Esc** and run `lauren run` in the same directory. Enter the vault
   passphrase at the hidden prompt. Send a DM to the test Telegram bot or
   mention the app in an allowed Slack channel. Stop with **Ctrl+C**; repeat
   the run command after edits. Non-interactive services still need
   `LAUREN_VAULT_PASSWORD_FILE` provisioned outside the repository with mode
   0600. Back up the config and vault together.

Provider APIs are contacted only when you ask to fetch or when the daemon
handles an allowed request. Pressing F5 contacts the enabled chat platforms
to validate their tokens; it does not post to Slack or Telegram. Do not
paste a production key into an untrusted terminal session. Keep `lauren.toml`
and the vault out of version control.

Headless builds can omit the terminal dependencies with
`cargo build --locked --release --no-default-features`.

To rotate credentials, reopen setup, select the existing profile and enter the
replacement into its masked field. Save with the existing vault passphrase and
restart the daemon to load the change. Blank fields keep configured credentials
when the provider remains the same. During model discovery, **Esc** cancels the
request. If discovery times out or returns an error, enter the model ID manually
and use `lauren ask PROFILE` to validate it with a synthetic prompt.

Set **Profile rules** separately from the persona. Both travel as system
instructions to the selected provider. Rules guide the reply and carry no
authority over actions.

If a service loses its unlock file and you still know the vault passphrase,
set `LAUREN_VAULT_PASSWORD_FILE` to the missing file's path in a private
directory. Reopen setup, enter the current vault passphrase in its masked
field and press **F8**. Lauren checks the passphrase against the saved vault
and creates the owner-only file. If the destination already exists, keep it
and use an unused private path or move it to a secure backup before recovery.
A lost passphrase requires a usable backup or new provider and chat secrets.

## Back up an installation

Stop the daemon and finish any pairing or setup edits first. Run these with
a private backup parent and a separate restore parent.

```sh
lauren backup /path/to/lauren.toml /path/to/backups
lauren restore /path/to/backups/lauren-backup-EXAMPLE /path/to/restores
```

Each command prints the private directory it creates. The snapshot covers
settings, a vault configured with a relative path, and Lauren state in the
settings directory. Restore verifies file checksums and creates a fresh
directory. The backup omits `.env` files and the configured vault unlock file.
Provision environment credentials or the unlock file separately. Keep both
snapshot and restored state private because adapter state may contain
pairing credentials.
