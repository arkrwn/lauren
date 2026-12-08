"""Exercise the release manifest gate using disposable Git repositories."""
import datetime as dt
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ENTRY = Path(__file__).resolve().parents[1] / "scripts/verify-release-evidence.py"
SPEC = importlib.util.spec_from_file_location("verify_release", ENTRY)
gate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gate)
NOW = dt.datetime(2026, 12, 7, 0, 2, 0, tzinfo=dt.timezone.utc)


class ReleaseEvidenceTest(unittest.TestCase):
    def setUp(self):
        self.root = tempfile.TemporaryDirectory()
        self.addCleanup(self.root.cleanup)
        before = Path.cwd()
        os.chdir(self.root.name)
        self.addCleanup(os.chdir, before)
        self.git("init", "-q")
        self.git("config", "user.name", "Disposable Release Fixture")
        self.git("config", "user.email", "fixture@example.invalid")
        self.git("config", "core.hooksPath", "/dev/null")
        Path("Cargo.toml").write_text('[package]\nname = "fixture"\nversion = "0.0.5"\n')
        self.commit()
        self.payload = self.git("rev-parse", "HEAD").strip()
        self.git("tag", "-am", "Test RC", "v0.0.5-rc.1", self.payload)
        self.evidence = {
            "schema": gate.SCHEMA,
            "version": "0.0.5",
            "candidate_tag": "v0.0.5-rc.1",
            "payload_commit": self.payload,
            "linux_archive_sha256": "a" * 64,
            "open_security_findings": 0,
            "open_dependabot_alerts": 0,
            "checks": {
                k: {"status": "pass", "evidence": "Synthetic release fixture evidence", "checked_at": "2026-12-07T00:00:00Z"}
                for k in gate.REQUIRED_CHECKS
            },
        }
        Path(gate.PATH).parent.mkdir()

    def git(self, *args):
        return subprocess.run(["git", *args], capture_output=True, check=True, text=True).stdout

    def commit(self):
        self.git("add", "--all")
        self.git("commit", "-qm", "Fixture")

    def put_evidence(self):
        Path(gate.PATH).write_text(json.dumps(self.evidence))
        self.commit()

    def test_only_attested_release_branch_allowed(self):
        self.put_evidence()
        self.assertEqual(gate.validate("release/v0.0.5", NOW), ("0.0.5", self.payload))
        for branch in ("fix/42-member-session", "nightly/v0.0.5-rc1", "main", "release/v00.0.5"):
            with self.subTest(branch=branch), self.assertRaises(gate.GateError):
                gate.validate(branch, NOW)

    def test_non_rc_and_missing_tags_are_rejected(self):
        for tag in ("v0.0.5-nightly.20261207.1", "v0.0.6-rc.1", "v0.0.5-rc.01", "v0.0.5-rc.2"):
            with self.subTest(tag=tag), self.assertRaises(gate.GateError):
                self.evidence["candidate_tag"] = tag
                self.put_evidence()
                gate.validate("release/v0.0.5", NOW)

    def test_lightweight_tag_and_wrong_rc_commit_are_rejected(self):
        self.put_evidence()
        self.git("tag", "v0.0.5-rc.2", self.payload)
        self.git("tag", "-am", "Wrong payload", "v0.0.5-rc.3", "HEAD")
        for tag, message in [("v0.0.5-rc.2", "must be annotated"),
                             ("v0.0.5-rc.3", "exact tested payload")]:
            with self.subTest(tag=tag), self.assertRaisesRegex(gate.GateError, message):
                self.evidence["candidate_tag"] = tag
                self.put_evidence()
                gate.validate("release/v0.0.5", NOW)

    def test_dependency_status_cannot_be_unknown_or_nonzero(self):
        for field, value in [("open_dependabot_alerts", None), ("open_dependabot_alerts", 2),
                             ("open_security_findings", False), ("open_security_findings", 1)]:
            with self.subTest(field=field, value=value):
                self.evidence[field] = value
                self.put_evidence()
                with self.assertRaisesRegex(gate.GateError, field):
                    gate.validate("release/v0.0.5", NOW)
                self.evidence[field] = 0

    def apply_v005_owner_exception(self):
        self.evidence["open_dependabot_alerts"] = None
        self.evidence["checks"]["dependabot"].update(
            status="waived", evidence="Owner-approved v0.0.5 waiver in release review."
        )
        del self.evidence["checks"]["live_integrations"]
        self.evidence["checks"]["simulated_integrations"] = {
            "status": "pass", "evidence": "Loopback protocol fixtures and JSON audit file.",
            "checked_at": "2026-12-07T00:00:00Z",
        }

    def test_v005_can_record_simulator_acceptance_without_claiming_live_or_dependabot(self):
        self.apply_v005_owner_exception()
        self.put_evidence()
        self.assertEqual(gate.validate("release/v0.0.5", NOW), ("0.0.5", self.payload))

    def test_v005_exception_does_not_clear_other_checks_or_invent_zero_alerts(self):
        self.apply_v005_owner_exception()
        self.evidence["open_dependabot_alerts"] = 0
        self.put_evidence()
        with self.assertRaisesRegex(gate.GateError, "open_dependabot_alerts"):
            gate.validate("release/v0.0.5", NOW)
        self.evidence["open_dependabot_alerts"] = None
        self.evidence["open_security_findings"] = 1
        self.put_evidence()
        with self.assertRaisesRegex(gate.GateError, "open_security_findings"):
            gate.validate("release/v0.0.5", NOW)
        self.evidence["open_security_findings"] = 0
        for name, status in [("dependabot", "pass"), ("simulated_integrations", "pending"),
                             ("rustsec", "waived")]:
            with self.subTest(name=name):
                saved = self.evidence["checks"][name]["status"]
                self.evidence["checks"][name]["status"] = status
                self.put_evidence()
                with self.assertRaisesRegex(gate.GateError, name):
                    gate.validate("release/v0.0.5", NOW)
                self.evidence["checks"][name]["status"] = saved

    def test_owner_exception_cannot_be_used_for_v006(self):
        cargo = Path("Cargo.toml")
        cargo.write_text(cargo.read_text().replace("0.0.5", "0.0.6"))
        self.commit()
        payload = self.git("rev-parse", "HEAD").strip()
        self.git("tag", "-am", "Test v0.0.6 RC", "v0.0.6-rc.1", payload)
        self.evidence.update(version="0.0.6", candidate_tag="v0.0.6-rc.1", payload_commit=payload)
        self.apply_v005_owner_exception()
        self.put_evidence()
        with self.assertRaisesRegex(gate.GateError, "only for v0.0.5"):
            gate.validate("release/v0.0.6", NOW)

    def test_source_changes_invalidate_attestation(self):
        self.put_evidence()
        Path("unreviewed.txt").write_text("new payload\n")
        self.commit()
        with self.assertRaisesRegex(gate.GateError, "Only the evidence"):
            gate.validate("release/v0.0.5", NOW)

    def test_missing_or_stale_verification_is_rejected(self):
        self.evidence["checks"]["rustsec"]["checked_at"] = "2026-11-01T00:00:00Z"
        self.put_evidence()
        with self.assertRaisesRegex(gate.GateError, "stale"):
            gate.validate("release/v0.0.5", NOW)
        self.evidence["checks"].pop("live_integrations")
        self.put_evidence()
        with self.assertRaisesRegex(gate.GateError, "every required check"):
            gate.validate("release/v0.0.5", NOW)

    def test_template_is_not_a_pass(self):
        self.evidence["checks"]["rollback"]["evidence"] = "TODO: fill in real rollback"
        self.put_evidence()
        with self.assertRaisesRegex(gate.GateError, "non-placeholder"):
            gate.validate("release/v0.0.5", NOW)


if __name__ == "__main__":
    unittest.main(verbosity=2)
