# Saved server conversations

With Lauren owner sign-in enabled, complete a typed chat turn, open **Chat
options**, and select **Sync this chat**. This saves up to 40 completed turns
in the selected profile, and subsequent completed typed turns save to the
same conversation. **Open synced chat** on another signed-in device lists
that profile's saved conversations; open a specific chat to load its turns.
The list and chat load do not invoke the model. Opening a saved chat after a
model switch preserves the saved replies; future messages use the selected
model and the existing small recent-turn context window, not the archive.

Saving is opt-in per conversation. Drafts, passphrases, and in-progress
responses never reach the sync API. Temporary Mode pauses sync; it does not
erase server copies already explicitly saved. Server saves use optimistic
revisions: if another device saves first, this tab keeps its local version
and can save it as a separate server copy. Never resubmit a model turn just
to retry a save. The latest typed reply can remain tab-only if storage is
unavailable, if the server shuts down before the save, or if the chat
reaches its storage limit. Refresh the server list to see its last saved
revision.

**Remove from server** deletes the selected server revision; copies already
open in a tab remain local. **Delete chat** only removes the tab's copy.
Server storage accepts 12 conversations per profile, at most 256 KiB of
serialized turns each, and uses owner-only, unencrypted local SQLite.
Chats are not automatically shared with channels, other profiles, or
background agents. Exclude this database from backups that should not
contain chat text.
