# Managed Linux upgrades, verified backups, and rollback

The standalone maintenance script is for an operator-managed Linux instance.
It keeps the executable, profile data, account database/MFA keys, and any
Vault unlock material together under one private absolute path. It replaces
only the executable on upgrade, then lets the new service migrate its state
normally. Rollback restores the **old executable and its matching state**
together; do not run an older executable on an upgraded database.

This is not an in-place migration utility for existing installations with
data spread over multiple directories. Do not point it at a running or
unmanaged deployment. For an existing site, inventory all application paths
and make a private staging copy first. Plan path changes and prove login,
profiles and channels on that copy. Check the platform compatibility of the
new release binary in addition to its checksum.

## Prepare a managed installation

Requirements: Linux with a local filesystem supporting
`renameat2(RENAME_EXCHANGE)` for rollback, Python 3.11+, and a dedicated
unprivileged service user. The parent and instance directories must be
owned by that user and have mode `0700`. The account database, Vault, device
keys, and other files under the instance must be private, regular,
single-link files. Provide enough free disk for an additional full copy
during backup and restore. Backups are capped at 4 GiB and 40,000 entries.

```bash
install -d -m 700 "$HOME/lauren-managed"
ROOT="$HOME/lauren-managed/site"
TOOL="/absolute/path/to/lauren/scripts/lauren-maintenance.py"
ARCHIVE="/path/to/trusted/lauren-v0.0.4-linux-x86_64.tar.gz"
SHA="replace_with_the_trusted_release_checksum"

# Without --apply this checks the archive digest but changes nothing.
"$TOOL" --root "$ROOT" init --version 0.0.4 --archive "$ARCHIVE" --sha256 "$SHA"
"$TOOL" --root "$ROOT" init --version 0.0.4 --archive "$ARCHIVE" --sha256 "$SHA" --apply

# First enrollment: run from a private terminal, not a shared service log.
"$TOOL" --root "$ROOT" run -- setup
```

The SHA-256 must be independently trusted; a checksum bundled by the same
untrusted party is not proof of provenance. The script copies and hashes
the exact archive before inspecting it, accepts only the release's known
regular entries, and runs the checked binary's `--version` before install.
It does not download anything or check a publisher signature.

The guard sets `LAUREN_HOME=$ROOT/state`. Default local owner files sit in
`$ROOT/state.accounts`; for a reverse-proxy deployment place custom account
directories, bootstrap and MFA files, and Vault unlock material inside
`$ROOT`. Keep profile, knowledge, credentials and other referenced files
inside that boundary; do not point configuration at untracked external
policy or secret stores. The guard rejects common external configuration,
owner, and Vault path arguments but does not discover every path in TOML.
Keep deployment units, certificates and proxy configuration backed up by
your normal deployment process. Do not store sockets or transient runtime
files in the persistent instance; use a dedicated private runtime directory.

## Gate all service starts

Use the same absolute root and the maintenance wrapper for **every** portal,
gateway, or maintenance launch that can touch this instance. A systemd unit
must use the wrapper in `ExecStart`, for example:

```ini
[Service]
UMask=0077
ExecStart=/absolute/path/to/lauren/scripts/lauren-maintenance.py --root /home/service/lauren-managed/site run -- setup
```

Use your normal HTTPS / team-account options as needed. After the first
owner enrollment, the setup command can reopen the existing local workspace
without replacing account state. Keep the service inaccessible during a
fresh claim and never route a private setup link into shared logs.

Guarded services take a shared kernel lock for their entire lifetime.
Maintenance takes an exclusive lock and refuses while a guarded service is
running. This lock is **not** a substitute for stopping external writers
that launch Lauren directly or manipulate the SQLite databases independently.
Stop the timer, socket or service supervisor that can restart the application
before maintenance. Never replace or remove the external lock file while an
instance may be active.

## Upgrade and verify

1. Run `upgrade` without `--apply` to confirm the expected package digest.
   Stop the portal and gateway cleanly and pause supervisors.
2. Run the same command with `--apply`, a strictly higher numeric version,
   and the exact archive checksum. The tool validates the candidate, verifies
   a complete snapshot, then swaps only the executable. Save the printed
   snapshot ID. A separately scheduled `backup --apply` is also supported.
3. Verify the backup with `verify SNAPSHOT_ID`. Each file must match the
   SHA-256 manifest and each saved SQLite DB must pass `PRAGMA quick_check`.
   Active/stale SQLite WAL, shared-memory and journal sidecars are refused;
   cleanly stop and checkpoint using the application's supported procedure
   instead of deleting journals. Snapshot verification does not execute a
   backup's program.
4. Start the guarded service on a private or otherwise restricted ingress.
   Verify the version, sign in with the existing owner and test MFA, sign in
   as an invited fixture account, reopen a saved chat, check durable schedules,
   and send one controlled message through enabled channels before restoring
   normal ingress. This operator acceptance is separate from file/SQLite
   verification.

```bash
"$TOOL" --root "$ROOT" upgrade --version "$NEXT" --archive "$ARCHIVE" --sha256 "$SHA" --apply
"$TOOL" --root "$ROOT" verify "$SNAPSHOT_ID"
"$TOOL" --root "$ROOT" inspect  # version check while guarded services are stopped
```

## Roll back

Stop all guarded services and their supervisors. Verify the named snapshot,
then use `rollback SNAPSHOT_ID --apply`. The script assembles and checks the old
state in a sibling directory and atomically swaps the complete directories.
If the filesystem refuses the exchange, the original instance is not
overwritten. This does not run the possibly broken installed binary.
Start the old guarded service and repeat ingress, owner MFA and member checks.

Rollback restores the snapshot point, not the writes made after it. The
replaced instance is preserved in a private sibling directory printed by the
script, so an operator can investigate/recover later changes out of band.
If the instance directory was lost, recreate an **empty** `0700` placeholder
at the same absolute path before rolling back. Never start that placeholder.

Snapshots and retained directories contain private account, chat, linked
device and possibly unlock material, **not an encrypted portable backup**.
Keep them out of Git, shared logs, and general log collection. Use encrypted
storage with protected retention or copy completed snapshots to already
authorized encrypted backup storage. Do not automatically delete the only
known-good snapshot.

## Test in a disposable Linux directory

```bash
python3 tests/lauren_maintenance.py
```

The suite repeats install → snapshot → version/schema change → atomic restore
with fixture releases and SQLite data. It also checks lock contention,
manifest corruption, a bad checksum, unsupported archive entries, and
refusal to snapshot SQLite sidecars. It never loads live account credentials
or restarts a production service.

To exercise the same wrapper with a real release package in Chromium, provide
the package, its version, and its trusted digest. This uses the existing team
browser fixture, with a synthetic provider and no real credentials. Use the
same Playwright setup as [the development guide](DEVELOPMENT.md) and leave
loopback port 11434 free.

```bash
sh tests/lauren_maintenance_browser.sh "$ARCHIVE" 0.0.4 "$SHA"
# Or use two independently known archives to exercise real upgrade and rollback:
sh tests/lauren_maintenance_browser.sh "$OLD_ARCHIVE" "$OLD" "$OLD_SHA" \
  "$NEXT_ARCHIVE" "$NEXT" "$NEXT_SHA"
```

The test enrolls an owner and invited member, stops the guarded portal, checks
a complete backup, simulates a failed account database migration in the test
workspace, and restores the snapshot. It then signs in from a new browser
context with the same owner password and a fresh MFA code. This does not
promise a migration path for a future, unreleased executable or verify a
physical WhatsApp device.
