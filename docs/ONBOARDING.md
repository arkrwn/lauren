# Browser onboarding and access preview

Start Lauren with `lauren setup`. A fresh setup prints a private, one-time
owner claim link. Open it in a normal browser, set the owner account password,
and complete authenticator enrollment. Do not send the claim link, Vault
passphrase, API credentials, or authenticator seed to support.

## Get a first reply

1. **Overview → Setup checklist** shows the owner and MFA state alongside the
   selected profile. Choose or change the model. If a key is required, save it
   to Vault instead of copying it into chat.
2. **Find models** is optional. If discovery fails, use **Enter model ID
   manually** with an ID from the provider, or **Open model settings** to fix
   the configuration. A failed request does not copy provider error payloads
   into the guide. For a local Ollama route, check that the model is available
   to Lauren on the host, not just to a browser on a different device.
3. After a concurrent settings update, **Reload settings** fetches the current
   configuration. Secret fields are not restored. A browser refresh does not
   retry a previous model request.
4. **Open test chat** opens the composer and fills a short, editable test
   message only if there is no draft already. Inspect it, then explicitly
   press **Send**. The test follows normal model routing and may consume
   provider quota. It does not automatically start a messaging gateway.
   If Vault gates access, the checklist links to Vault instead.
5. A completed browser reply marks the current profile settings as checked
   in the tab. This is not a live health check for the provider, not a
   billing check, and not proof that a messaging channel is connected.
   The browser stores only a settings revision for this indicator and drops
   it at sign-out. Other devices do not inherit this checklist indication.

## Preview access before invitations

In **Settings → Sign-in & security → Users and groups**, save a group with the
intended shared profile, Chat, Knowledge source paths, and local tools. Choose
that group in the invitation form, then select **Preview group access** before
creating a user. For an existing user, **Preview access** next to that account
also reflects individual tool denials and whether enrollment or disablement
blocks use. The preview shows saved policy only: changes in the editor do not
apply until saved. A listed Knowledge source is a permitted path, not a proof
that it is currently indexed or healthy.

The owner must be signed in with MFA. Viewing a preview does not impersonate
the member, issue a session, make a provider request, or expose chats, document
contents, credentials, or temporary passwords. Individual restrictions only
narrow a group’s tool policy. A group edit or member restriction invalidates
the affected sessions.

See [team accounts](TEAM-ACCOUNTS.md) for lifecycle, data scopes, and reset
behavior, and [setup](SETUP.md) for Linux and remote TLS deployment.


For simulator-only Chromium checks, run `node tests/portal_onboarding_browser.cjs
/absolute/path/to/lauren` (free localhost port 11434). Set
`LAUREN_ONBOARDING_MOBILE_OWNER=1` to use a mobile owner viewport as well as
the independent mobile member context.
