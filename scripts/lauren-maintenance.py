#!/usr/bin/env python3
"""Offline Linux install, verified snapshot, and atomic rollback."""
import argparse
from contextlib import closing, contextmanager
import ctypes
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import stat
import subprocess
import sys
import tarfile
import tempfile
import time
import uuid


MAX_STATE_BYTES = 4 * 1024**3
MAX_ENTRIES = 40_000
MAX_ARCHIVE_BYTES = 512 * 1024**2
VERSION = re.compile(r"(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})")
SHA256 = re.compile(r"[a-f0-9]{64}")
SNAPSHOT_ID = re.compile(r"snapshot-[0-9a-f]{32}")
NAMES = {"lauren", "LICENSE", "LICENSES/Astryx-MIT.txt", "ATTRIBUTION.md", "DEPENDENCY-LICENSES.txt"}
DB_EXTENSIONS = {".db", ".sqlite", ".sqlite3"}
DB_HEADER = b"SQLite format 3\x00"


class Refused(Exception):
    pass


def need(condition, message):
    if not condition:
        raise Refused(message)


def canonical_root(raw, allow_missing=False):
    root = Path(raw)
    need(root.is_absolute() and root.name not in {"", ".", ".."}, "Use a canonical absolute instance path.")
    need(root.resolve(strict=False) == root, "Instance path cannot use symbolic links.")
    parent = root.parent
    trusted_dir(parent)
    for ancestor in parent.parents:
        info = ancestor.lstat()
        mode = stat.S_IMODE(info.st_mode)
        need(stat.S_ISDIR(info.st_mode) and info.st_uid in {0, os.geteuid()}
             and (not mode & 0o022 or (info.st_uid == 0 and mode & stat.S_ISVTX)),
             "Instance ancestors must be trusted; use a private directory outside shared writable trees.")
    if root.exists() or not allow_missing:
        trusted_dir(root)
    return root


def trusted_dir(path):
    info = path.lstat()
    need(stat.S_ISDIR(info.st_mode) and info.st_uid == os.geteuid()
         and stat.S_IMODE(info.st_mode) == 0o700,
         "The managed directories and instance parent must be caller-owned mode 0700.")


def sync_dir(path):
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def safe_fd(path, flags):
    fd = os.open(path, flags | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC, 0o600)
    info = os.fstat(fd)
    if not (stat.S_ISREG(info.st_mode) and info.st_uid == os.geteuid() and info.st_nlink == 1
            and not stat.S_IMODE(info.st_mode) & 0o7077):
        os.close(fd)
        raise Refused("Expected a private, caller-owned regular file without hard links.")
    return fd


@contextmanager
def maintenance_lock(root, exclusive):
    path = root.parent / ("." + root.name + ".maintenance.lock")
    fd = safe_fd(path, os.O_RDWR | os.O_CREAT)
    try:
        try:
            fcntl.flock(fd, (fcntl.LOCK_EX if exclusive else fcntl.LOCK_SH) | fcntl.LOCK_NB)
        except BlockingIOError as exc:
            raise Refused("Instance is running or maintenance is active. Stop all guarded services before retrying.") from exc
        yield fd
    finally:
        os.close(fd)


def managed(root):
    fd = safe_fd(root / ".lauren-managed", os.O_RDONLY)
    with os.fdopen(fd, encoding="ascii") as source:
        need(source.read(32) == "lauren-maintenance-v1\n", "Not a recognized managed instance.")


def executable(root):
    path = root / "bin" / "lauren"
    trusted_dir(path.parent)
    fd = safe_fd(path, os.O_RDONLY)
    try:
        need(bool(os.fstat(fd).st_mode & stat.S_IXUSR), "Installed binary is not executable.")
    finally:
        os.close(fd)
    return path


def version_of(path):
    result = subprocess.run([path, "--version"], text=True, stdout=subprocess.PIPE,
                            stderr=subprocess.DEVNULL, timeout=10, check=False)
    line = result.stdout.strip()
    need(result.returncode == 0 and line.startswith("lauren ") and len(line) <= 45,
         "Binary did not report a valid Lauren version.")
    version = line.removeprefix("lauren ")
    number(version)
    return version


def number(version):
    match = VERSION.fullmatch(version)
    need(match is not None, "Use a numeric version such as 0.0.4.")
    return tuple(map(int, match.groups()))


def open_artifact(path):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC)
    info = os.fstat(fd)
    if not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= MAX_ARCHIVE_BYTES:
        os.close(fd)
        raise Refused("The artifact must be a regular file no larger than 512 MiB.")
    return os.fdopen(fd, "rb")


def install_binary(root, artifact, expected, version):
    need(SHA256.fullmatch(expected), "Supply the exact trusted lowercase SHA-256.")
    number(version)
    bin_dir = root / "bin"
    trusted_dir(bin_dir)
    # Copy the archive so it cannot change between checksum and extraction.
    with open_artifact(artifact) as src, tempfile.TemporaryFile(dir=bin_dir) as spool:
        digest = hashlib.sha256()
        for block in iter(lambda: src.read(1024**2), b""):
            need(spool.tell() + len(block) <= MAX_ARCHIVE_BYTES, "Artifact exceeds the size limit.")
            digest.update(block)
            spool.write(block)
        need(digest.hexdigest() == expected, "Artifact checksum mismatch; nothing changed.")
        spool.seek(0)
        fd, candidate = tempfile.mkstemp(prefix=".candidate-", dir=bin_dir)
        try:
            found = set()
            with os.fdopen(fd, "wb") as output, tarfile.open(fileobj=spool, mode="r:gz") as tar:
                total = 0
                for member in tar:
                    need(member.isfile() and member.name in NAMES and member.name not in found,
                         "The archive has unexpected or duplicate entries.")
                    found.add(member.name)
                    total += member.size
                    need(0 <= member.size and total <= MAX_ARCHIVE_BYTES, "Archive contents exceed the size limit.")
                    if member.name == "lauren":
                        need(member.size > 0, "The archive contains an empty binary.")
                        with tar.extractfile(member) as source:
                            shutil.copyfileobj(source, output)
                need(found == NAMES, "The archive is not a complete Lauren release package.")
                os.fchmod(output.fileno(), 0o700)
                output.flush()
                os.fsync(output.fileno())
            need(version_of(candidate) == version, "Artifact binary version does not match the requested version.")
            os.replace(candidate, bin_dir / "lauren")
            sync_dir(bin_dir)
        finally:
            Path(candidate).unlink(missing_ok=True)


def digest_file(src, dest, limit):
    fd = safe_fd(src, os.O_RDONLY)
    with os.fdopen(fd, "rb") as in_file:
        info = os.fstat(in_file.fileno())
        need(info.st_size <= limit, "State exceeds the snapshot byte limit.")
        digest = hashlib.sha256()
        size = 0
        header = b""
        out_file = None if dest is None else open(dest, "xb")
        try:
            for block in iter(lambda: in_file.read(1024**2), b""):
                size += len(block)
                need(size <= limit, "State exceeds the snapshot byte limit.")
                if not header:
                    header = block[:len(DB_HEADER)]
                digest.update(block)
                if out_file is not None:
                    out_file.write(block)
            after = os.fstat(in_file.fileno())
            need((info.st_size, info.st_mtime_ns, info.st_ctime_ns) ==
                 (after.st_size, after.st_mtime_ns, after.st_ctime_ns) and size == info.st_size,
                 "State changed while reading; stop the instance and retry.")
            if out_file is not None:
                os.fchmod(out_file.fileno(), stat.S_IMODE(info.st_mode))
                out_file.flush()
                os.fsync(out_file.fileno())
            return size, digest.hexdigest(), header, stat.S_IMODE(info.st_mode)
        finally:
            if out_file is not None:
                out_file.close()


def sqlite_integrity(path):
    # A clean stop must not leave journals. Immutable mode cannot modify the
    # archived DB, and is used only after the offline walker excludes sidecars.
    deadline = time.monotonic() + 20
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro&immutable=1", uri=True)) as db:
        db.set_progress_handler(lambda: int(time.monotonic() > deadline), 5000)
        db.execute("PRAGMA trusted_schema=OFF")
        need(db.execute("PRAGMA quick_check(1)").fetchall() == [("ok",)],
             "A saved SQLite database did not pass its integrity check.")
        return db.execute("PRAGMA user_version").fetchone()[0]


def walk(root, copy_to=None, check_db=False):
    records = {}
    databases = {}
    total = 0

    def visit(directory, copy_dir, depth):
        nonlocal total
        need(depth <= 64, "State directory nesting exceeds the snapshot limit.")
        trusted_dir(directory)
        before = directory.stat()
        for entry in sorted(directory.iterdir()):
            need(len(records) < MAX_ENTRIES, "State exceeds the snapshot file-count limit.")
            relative = entry.relative_to(root).as_posix()
            mode = entry.lstat().st_mode
            target = None if copy_dir is None else copy_dir / entry.name
            if stat.S_ISDIR(mode):
                records[relative] = {"type": "dir"}
                if target is not None:
                    target.mkdir(mode=0o700)
                visit(entry, target, depth + 1)
            else:
                need(not entry.name.endswith(("-wal", "-shm", "-journal")),
                     "Found a SQLite journal or WAL sidecar. Stop cleanly and checkpoint before snapshotting.")
                size, digest, header, permissions = digest_file(entry, target, MAX_STATE_BYTES - total)
                total += size
                records[relative] = {"type": "file", "size": size, "sha256": digest, "mode": permissions}
                if header == DB_HEADER or (size and entry.suffix in DB_EXTENSIONS):
                    databases[relative] = None
        after = directory.stat()
        need((before.st_mtime_ns, before.st_ctime_ns) == (after.st_mtime_ns, after.st_ctime_ns),
             "State directory changed while reading; stop the instance and retry.")
        if copy_dir is not None:
            sync_dir(copy_dir)

    visit(root, copy_to, 0)
    if check_db:
        for name in databases:
            databases[name] = sqlite_integrity(root / name)
    return records, databases


def capsule_dir(root):
    return root.parent / ("." + root.name + ".snapshots")


def backup(root, installed_version):
    collection = capsule_dir(root)
    collection.mkdir(mode=0o700, exist_ok=True)
    trusted_dir(collection)
    stage = Path(tempfile.mkdtemp(prefix=".snapshot-stage-", dir=collection))
    snapshot_id = "snapshot-" + uuid.uuid4().hex
    try:
        payload = stage / "payload"
        payload.mkdir(mode=0o700)
        original, _ = walk(root, copy_to=payload)
        verified, databases = walk(payload, check_db=True)
        need(verified == original, "Snapshot verification found a changed or incomplete file.")
        manifest = {
            "format": 1, "instance": str(root), "version": installed_version,
            "created_at": int(time.time()), "files": verified, "sqlite_versions": databases,
        }
        with open(stage / "manifest.json", "x", encoding="utf-8") as out:
            json.dump(manifest, out, sort_keys=True, separators=(",", ":"))
            out.write("\n")
            out.flush()
            os.fsync(out.fileno())
        sync_dir(stage)
        os.rename(stage, collection / snapshot_id)
        sync_dir(collection)
        sync_dir(root.parent)
        return snapshot_id, manifest
    finally:
        if stage.exists():
            shutil.rmtree(stage)


def load(root, snapshot_id):
    need(SNAPSHOT_ID.fullmatch(snapshot_id), "Invalid snapshot identifier.")
    collection = capsule_dir(root)
    trusted_dir(collection)
    path = collection / snapshot_id
    trusted_dir(path)
    fd = safe_fd(path / "manifest.json", os.O_RDONLY)
    with os.fdopen(fd, encoding="utf-8") as source:
        need(os.fstat(source.fileno()).st_size <= 16 * 1024**2, "Snapshot manifest exceeds the size limit.")
        manifest = json.load(source)
    need(isinstance(manifest, dict) and manifest.get("format") == 1 and manifest.get("instance") == str(root),
         "Snapshot does not belong to this managed installation.")
    number(manifest.get("version", ""))
    payload = path / "payload"
    files, databases = walk(payload, check_db=True)
    need(files == manifest.get("files") and databases == manifest.get("sqlite_versions")
         and "bin/lauren" in files and ".lauren-managed" in files, "Snapshot manifest does not match its data.")
    return payload, manifest


def atomic_exchange(a, b):
    library = ctypes.CDLL(None, use_errno=True)
    exchange = getattr(library, "renameat2", None)
    need(exchange is not None, "Linux renameat2 is unavailable; instance not swapped.")
    exchange.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_uint]
    exchange.restype = ctypes.c_int
    if exchange(-100, os.fsencode(a), -100, os.fsencode(b), 2) != 0:
        raise Refused("The filesystem refused atomic directory exchange; instance not swapped.")


def rollback(root, snapshot_id):
    payload, manifest = load(root, snapshot_id)
    retained = Path(tempfile.mkdtemp(prefix=f".{root.name}.pre-rollback-", dir=root.parent))
    swapped = False
    try:
        copied, _ = walk(payload, copy_to=retained)
        verified, databases = walk(retained, check_db=True)
        need(copied == verified == manifest["files"] and databases == manifest["sqlite_versions"],
             "Staged restore does not match the verified snapshot.")
        # Flush the staging directory entry before the point of no return.
        sync_dir(root.parent)
        atomic_exchange(root, retained)
        swapped = True
        sync_dir(root.parent)
        return manifest, retained.name
    finally:
        if not swapped:
            shutil.rmtree(retained)


def guard_runtime(root, args, lock_fd):
    managed(root)
    args = args[1:] if args and args[0] == "--" else args
    need(bool(args), "Specify a Lauren command after --.")
    need(args[0] in {"setup", "portal", "run", "check", "doctor"},
         "Command is not supported in the managed wrapper.")
    # Account keys, unlock material, and explicit config need to stay in the
    # snapshot boundary. Other external deployment inputs (TLS/socket) are
    # operator-managed; the guide prohibits untracked application resources.
    def inside(value):
        path = Path(value)
        return bool(value and path.is_absolute() and path.resolve().is_relative_to(root))
    key_options = {"--config", "--owner-accounts", "--owner-bootstrap-key", "--owner-totp-key"}
    for i, arg in enumerate(args):
        k, sep, val = arg.partition("=")
        if k in key_options:
            need(inside(val if sep else (args[i + 1] if i + 1 < len(args) else "")),
                 "External configuration and account keys are outside this managed snapshot.")
    for env in ("LAUREN_VAULT_PASSWORD_FILE", "LAUREN_PORTAL_UNLOCK_DIR"):
        value = os.environ.get(env)
        if value:
            need(inside(value), "External Vault unlock paths are outside this managed snapshot.")
    os.environ["LAUREN_HOME"] = str(root / "state")
    binary = executable(root)
    os.set_inheritable(lock_fd, True)
    os.execv(binary, [str(binary), *args])


def cli(argv):
    os.umask(0o077)
    need(sys.platform == "linux", "This managed maintenance workflow is Linux only.")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", required=True, help="canonical absolute private managed instance path")
    subs = parser.add_subparsers(dest="op", required=True)
    for op in ("init", "upgrade"):
        cmd = subs.add_parser(op)
        cmd.add_argument("--archive", required=True, type=Path)
        cmd.add_argument("--sha256", required=True)
        cmd.add_argument("--version", required=True)
        cmd.add_argument("--apply", action="store_true")
    subs.add_parser("backup").add_argument("--apply", action="store_true")
    subs.add_parser("inspect")
    subs.add_parser("verify").add_argument("snapshot")
    restore = subs.add_parser("rollback")
    restore.add_argument("snapshot")
    restore.add_argument("--apply", action="store_true")
    subs.add_parser("run").add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args(argv)
    root = canonical_root(args.root, allow_missing=args.op == "init")

    if args.op == "inspect":
        with maintenance_lock(root, True):
            managed(root)
            print(f"Installed: Lauren {version_of(executable(root))}")
        return
    if args.op == "verify":
        _, m = load(root, args.snapshot)
        print(f"Verified snapshot: {args.snapshot}; Lauren {m['version']}; {len(m['sqlite_versions'])} SQLite databases.")
        return
    if args.op == "run":
        with maintenance_lock(root, False) as lock_fd:
            guard_runtime(root, args.command, lock_fd)
        return
    if not args.apply:
        if args.op in {"init", "upgrade"}:
            number(args.version)
            need(SHA256.fullmatch(args.sha256), "Supply the exact trusted lowercase SHA-256.")
            with open_artifact(args.archive) as src:
                digest = hashlib.file_digest(src, "sha256").hexdigest()
                need(digest == args.sha256, "Artifact checksum mismatch; nothing changed.")
            print(f"Artifact checksum verified for Lauren {args.version}.")
        if args.op == "rollback":
            need(SNAPSHOT_ID.fullmatch(args.snapshot), "Invalid snapshot identifier.")
        print(f"Plan only: {args.op}. No files changed or artifact executed.")
        print("Stop all guarded application services and repeat with --apply after reviewing the plan.")
        return
    with maintenance_lock(root, True):
        if args.op == "init":
            need(not root.exists(), "Managed instance already exists; use upgrade.")
            stage = Path(tempfile.mkdtemp(prefix=f".{root.name}.init-", dir=root.parent))
            try:
                (stage / "bin").mkdir(mode=0o700)
                install_binary(stage, args.archive, args.sha256, args.version)
                with open(stage / ".lauren-managed", "x", encoding="ascii") as marker:
                    marker.write("lauren-maintenance-v1\n")
                    marker.flush()
                    os.fsync(marker.fileno())
                sync_dir(stage)
                os.rename(stage, root)
                sync_dir(root.parent)
            finally:
                if stage.exists():
                    shutil.rmtree(stage)
            print(f"Initialized: Lauren {args.version}. Start setup through run.")
            return
        if args.op != "rollback" or any(root.iterdir()):
            managed(root)
        if args.op == "backup":
            installed = version_of(executable(root))
            identifier, manifest = backup(root, installed)
            print(f"Verified backup: {identifier}; Lauren {installed}; {len(manifest['sqlite_versions'])} SQLite databases.")
            return
        if args.op == "upgrade":
            installed = version_of(executable(root))
            need(number(args.version) > number(installed), "Upgrade requires a strictly newer version; rollback must restore a snapshot.")
            with tempfile.TemporaryDirectory(prefix=f".{root.name}.upgrade-", dir=root.parent) as stage:
                stage = Path(stage)
                (stage / "bin").mkdir(mode=0o700)
                install_binary(stage, args.archive, args.sha256, args.version)
                identifier, manifest = backup(root, installed)
                print(f"Verified backup: {identifier}; Lauren {installed}; {len(manifest['sqlite_versions'])} SQLite databases.", flush=True)
                os.replace(stage / "bin" / "lauren", root / "bin" / "lauren")
                sync_dir(root / "bin")
            print(f"Installed: Lauren {args.version}. Start the guarded service and verify the upgrade before reopening traffic.")
            return
        manifest, retained = rollback(root, args.snapshot)
        print(f"Restored: Lauren {manifest['version']}. Replaced state retained privately as sibling {retained}.")


if __name__ == "__main__":
    try:
        cli(sys.argv[1:])
    except Refused as error:
        print(f"Maintenance refused: {error}", file=sys.stderr)
        raise SystemExit(1)
    except (OSError, sqlite3.Error, subprocess.SubprocessError, ValueError, TypeError, tarfile.TarError):
        # Avoid sending private filenames, process output or content to journald.
        print("Maintenance failed. Check private ownership, available space, and package/snapshot integrity.", file=sys.stderr)
        raise SystemExit(1)
