#!/usr/bin/env python3
"""Disposable offline Linux lab for the managed instance updater."""
import hashlib
import io
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import sys
import tarfile
import tempfile
import time
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "lauren-maintenance.py"
PACKAGE_NAMES = ("lauren", "LICENSE", "LICENSES/Astryx-MIT.txt", "ATTRIBUTION.md", "DEPENDENCY-LICENSES.txt")


def write_fixture_binary(version):
    return (f"""#!/usr/bin/env python3
import os, pathlib, sqlite3, sys, time
VERSION={version!r}
if sys.argv[1:] == ["--version"]:
    print("lauren " + VERSION)
    sys.exit(0)
state=pathlib.Path(os.environ["LAUREN_HOME"])
if sys.argv[1:] == ["setup"]:
    state.mkdir(mode=0o700, exist_ok=True)
    with sqlite3.connect(state / "owners.sqlite3") as owner:
        owner.execute("CREATE TABLE IF NOT EXISTS members (username TEXT, enrolled INTEGER)")
        if not owner.execute("SELECT COUNT(*) FROM members").fetchone()[0]:
            owner.execute("INSERT INTO members VALUES ('fixture-member', 1)")
        owner.execute("PRAGMA user_version=" + ("6" if VERSION == "0.0.5" else "5"))
    with sqlite3.connect(state / "chat.sqlite3") as chat:
        chat.execute("CREATE TABLE IF NOT EXISTS message (body TEXT)")
        chat.execute("INSERT INTO message VALUES (?)", ("state from " + VERSION,))
    return_code=0
elif sys.argv[1:] == ["portal"]:
    print("Listening", flush=True)
    time.sleep(20)
    return_code=0
else:
    return_code=1
sys.exit(return_code)
""").encode()


def archive(path, version, extra=None):
    with tarfile.open(path, "w:gz", format=tarfile.USTAR_FORMAT) as output:
        for name in PACKAGE_NAMES:
            data = write_fixture_binary(version) if name == "lauren" else b"Test license\n"
            info = tarfile.TarInfo(name)
            info.size = len(data)
            output.addfile(info, io.BytesIO(data))
        if extra:
            output.addfile(extra)
    return path, hashlib.sha256(path.read_bytes()).hexdigest()


class Workflow(unittest.TestCase):
    def setUp(self):
        self.box = tempfile.TemporaryDirectory()
        self.addCleanup(self.box.cleanup)
        self.parent = Path(self.box.name).resolve()
        self.root = self.parent / "workspace"
        self.first = archive(self.parent / "release-4.tar.gz", "0.0.4")
        self.second = archive(self.parent / "release-5.tar.gz", "0.0.5")
        self.env = {**os.environ, "PYTHONDONTWRITEBYTECODE": "1"}

    def invoke(self, *args, succeeds=True):
        result = subprocess.run([sys.executable, SCRIPT, "--root", self.root, *args],
                                capture_output=True, text=True, env=self.env, timeout=12)
        self.assertEqual(result.returncode, 0 if succeeds else 1, result.stderr)
        return result.stdout + result.stderr

    @staticmethod
    def artifact(package, version):
        path, digest = package
        return ["--archive", path, "--sha256", digest, "--version", version]

    def initial_state(self):
        self.invoke("init", *self.artifact(self.first, "0.0.4"), "--apply")
        self.invoke("run", "--", "setup")
        state = self.root / "state"
        private = state / "secrets.vault"
        private.write_bytes(b"opaque-vault-fixture")
        private.chmod(0o600)
        return state

    def read_db(self, database, query):
        with sqlite3.connect(database) as db:
            return db.execute(query).fetchall()

    def cycle(self):
        state = self.initial_state()
        plan = self.invoke("upgrade", *self.artifact(self.second, "0.0.5"))
        self.assertIn("Plan only", plan)
        self.assertFalse((self.parent / ".workspace.snapshots").exists())
        result = self.invoke("upgrade", *self.artifact(self.second, "0.0.5"), "--apply")
        identifier = re.search(r"snapshot-[a-f0-9]{32}", result).group()
        self.assertIn("2 SQLite databases", self.invoke("verify", identifier))
        self.invoke("run", "--", "setup")
        self.assertEqual(self.read_db(state / "owners.sqlite3", "PRAGMA user_version"), [(6,)])
        self.assertEqual(self.read_db(state / "chat.sqlite3", "SELECT COUNT(*) FROM message"), [(2,)])
        # A failed/new binary must not be executed again during rollback.
        installed = self.root / "bin" / "lauren"
        installed.write_text("#!/bin/sh\nexit 71\n")
        self.assertIn("Restored: Lauren 0.0.4", self.invoke("rollback", identifier, "--apply"))
        self.assertIn("Installed: Lauren 0.0.4", self.invoke("inspect"))
        self.assertEqual(self.read_db(state / "owners.sqlite3", "PRAGMA user_version"), [(5,)])
        self.assertEqual(self.read_db(state / "owners.sqlite3", "SELECT * FROM members"), [("fixture-member", 1)])
        self.assertEqual(self.read_db(state / "chat.sqlite3", "SELECT * FROM message"), [("state from 0.0.4",)])
        self.assertEqual((state / "secrets.vault").read_bytes(), b"opaque-vault-fixture")
        self.assertEqual(len(list(self.parent.glob(".workspace.pre-rollback-*"))), 1)
        self.assertIn("2 SQLite databases", self.invoke("verify", identifier))

    def test_end_to_end(self):
        self.cycle()

    def test_independent_repeat(self):
        self.cycle()

    def test_wrong_digest_requested_version_symlink_and_database_sidecar(self):
        state = self.initial_state()
        self.invoke("upgrade", *self.artifact(self.second, "0.0.6"), "--apply", succeeds=False)
        self.invoke("upgrade", *self.artifact((self.second[0], "a" * 64), "0.0.5"), "--apply", succeeds=False)
        self.invoke("upgrade", *self.artifact(self.first, "0.0.4"), "--apply", succeeds=False)
        outside = self.parent / "outside"
        outside.write_text("fixture only")
        pointer = state / "not-owned"
        pointer.symlink_to(outside)
        self.invoke("backup", "--apply", succeeds=False)
        pointer.unlink()
        sidecar = state / "owners.sqlite3-wal"
        sidecar.touch(mode=0o600)
        self.assertIn("sidecar", self.invoke("backup", "--apply", succeeds=False))
        sidecar.unlink()
        self.assertIn("Installed: Lauren 0.0.4", self.invoke("inspect"))
        self.assertEqual(outside.read_text(), "fixture only")

    def test_modified_archive_cannot_replace_state(self):
        state = self.initial_state()
        result = self.invoke("backup", "--apply")
        identifier = re.search(r"snapshot-[a-f0-9]{32}", result).group()
        payload = self.parent / ".workspace.snapshots" / identifier / "payload"
        (payload / "state" / "secrets.vault").write_text("changed fixture")
        self.invoke("verify", identifier, succeeds=False)
        self.invoke("rollback", identifier, "--apply", succeeds=False)
        self.assertEqual((state / "secrets.vault").read_bytes(), b"opaque-vault-fixture")

    def test_runtime_lock_and_external_config(self):
        self.initial_state()
        self.invoke("run", "--", "portal", "--config", "/tmp/outside-lauren-config", succeeds=False)
        service = subprocess.Popen([sys.executable, SCRIPT, "--root", self.root, "run", "--", "portal"],
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        try:
            start = time.monotonic()
            self.assertEqual(service.stdout.readline().strip(), "Listening")
            self.assertLess(time.monotonic() - start, 5.0)
            self.assertIn("Instance is running", self.invoke("backup", "--apply", succeeds=False))
            self.assertIn("Instance is running", self.invoke("upgrade", *self.artifact(self.second, "0.0.5"),
                                                           "--apply", succeeds=False))
        finally:
            service.terminate()
            service.communicate(timeout=5)
        self.assertIn("Verified backup", self.invoke("backup", "--apply"))

    def test_unexpected_archive_member_never_extracted(self):
        extra = tarfile.TarInfo("wrong-entry")
        path, digest = archive(self.parent / "unexpected.tar.gz", "0.0.4", extra=extra)
        self.assertIn("unexpected", self.invoke("init", *self.artifact((path, digest), "0.0.4"), "--apply",
                                               succeeds=False))
        self.assertFalse(self.root.exists())


if __name__ == "__main__":
    unittest.main(verbosity=2)
