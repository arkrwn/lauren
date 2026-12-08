#!/usr/bin/env python3
"""Validate a production release's evidence manifest; no deploy or publication."""

import datetime as dt
import json
from pathlib import Path
import re
import subprocess
import sys
import tomllib

PATH = ".release/evidence.json"
SCHEMA = "lauren.release-evidence.v2"
REQUIRED_CHECKS = frozenset({
    "agent37_browser",
    "dependabot",
    "live_integrations",
    "operations_runbook",
    "rollback",
    "rustsec",
    "static_review",
    "white_box_defensive",
})
MANIFEST_KEYS = frozenset({"schema", "version", "candidate_tag", "payload_commit", "linux_archive_sha256",
                           "checks","open_security_findings","open_dependabot_alerts"})
CHECK_KEYS = frozenset({"status","evidence","checked_at"})


class GateError(Exception):
    pass


def git(*args):
    try:
        return subprocess.run(["git", *args], check=True, capture_output=True, text=True).stdout.strip()
    except subprocess.CalledProcessError as err:
        raise GateError("Could not verify Git ancestry or commit identity.") from err


def require(ok, message):
    if not ok:
        raise GateError(message)


def key_unique(pairs):
    obj = {}
    for key, value in pairs:
        require(key not in obj, "Duplicate manifest key.")
        obj[key] = value
    return obj


def validate(branch, now):
    match = re.fullmatch(r"release/v((?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*))", branch)
    require(match is not None, "Production CI requires a same-repository release/vX.Y.Z source branch.")
    version = match.group(1)
    manifest = Path(PATH)
    require(manifest.is_file() and not manifest.is_symlink() and manifest.stat().st_size <= 32768,
            "Missing or invalid release evidence file.")
    evidence = json.loads(manifest.read_text(encoding="utf-8"), object_pairs_hook=key_unique)
    require(isinstance(evidence,dict) and set(evidence)==MANIFEST_KEYS and evidence["schema"]==SCHEMA,
            "Incorrect evidence schema.")
    require(evidence["version"]==version, "Manifest and branch versions differ.")
    package = tomllib.loads(Path("Cargo.toml").read_text(encoding="utf-8"))
    require(package["package"]["version"]==version, "Package and branch versions differ.")
    payload = evidence["payload_commit"]
    require(isinstance(payload,str) and re.fullmatch("[0-9a-f]{40}", payload),
            "Evidence must pin the complete tested Git commit SHA.")
    candidate = evidence["candidate_tag"]
    require(isinstance(candidate, str)
            and re.fullmatch(r"v" + re.escape(version) + r"-rc\.[1-9][0-9]*", candidate),
            "Evidence must name a version-matched RC tag (vX.Y.Z-rc.N).")
    ref = f"refs/tags/{candidate}"
    require(git("cat-file", "-t", ref) == "tag", "The RC tag must be annotated.")
    require(git("rev-parse", f"{ref}^{{commit}}") == payload,
            "The RC tag must point to the exact tested payload.")
    git("merge-base", "--is-ancestor", payload, "HEAD")
    # No code or dependency changes may be introduced after the tested payload.
    # If main drift changes a merge-check tree, refresh the evidence, don't bypass.
    require(git("diff","--name-only",payload,"HEAD").splitlines()==[PATH],
            "Only the evidence manifest can change after the tested payload.")
    digest = evidence["linux_archive_sha256"]
    require(isinstance(digest,str) and re.fullmatch("[0-9a-f]{64}",digest),
            "Linux acceptance archive must have a full SHA-256.")
    require(type(evidence["open_security_findings"]) is int
            and evidence["open_security_findings"] == 0,
            "open_security_findings must be verified as zero.")
    checks = evidence["checks"]
    require(isinstance(checks, dict),
            "Add every required check; do not add placeholders for missing evidence.")
    simulated = "simulated_integrations" in checks
    if simulated:
        # The owner accepted these two exceptions for this release only.
        require(version == "0.0.5", "Simulator and Dependabot exception is only for v0.0.5.")
        require(evidence["open_dependabot_alerts"] is None,
                "open_dependabot_alerts must be null when the check is waived, not asserted as zero.")
        required_checks = (REQUIRED_CHECKS - {"live_integrations"}) | {"simulated_integrations"}
    else:
        require(type(evidence["open_dependabot_alerts"]) is int
                and evidence["open_dependabot_alerts"] == 0,
                "open_dependabot_alerts must be verified as zero.")
        required_checks = REQUIRED_CHECKS
    require(set(checks) == required_checks,
            "Add every required check; do not add placeholders for missing evidence.")
    for name, result in sorted(checks.items()):
        status = "waived" if simulated and name == "dependabot" else "pass"
        require(isinstance(result, dict) and set(result) == CHECK_KEYS and result["status"] == status,
                f"{name}: must be an explicit, evidenced {status} status.")
        ref=result["evidence"]
        require(isinstance(ref,str) and 12<=len(ref)<=320 and not any(ord(c)<32 for c in ref)
                and not re.search(r"\b(?:TODO|PLACEHOLDER|TBD|NOT TESTED)\b",ref,re.I),
                f"{name}: add a non-placeholder run or review reference.")
        raw=result["checked_at"]
        require(isinstance(raw,str) and re.fullmatch(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ",raw),
                f"{name}: use a UTC timestamp.")
        checked=dt.datetime.fromisoformat(raw)
        require(now-dt.timedelta(days=7)<=checked<=now+dt.timedelta(minutes=5),f"{name}: evidence is stale or in the future.")
    return version,payload


def main():
    try:
        require(len(sys.argv)==2,"Usage: verify-release-evidence.py release/vX.Y.Z")
        version,payload=validate(sys.argv[1],dt.datetime.now(dt.timezone.utc))
    except (GateError,ValueError,OSError,KeyError,TypeError) as err:
        print(f"Release evidence rejected: {err}",file=sys.stderr)
        return 1
    print(f"Evidence manifest is structurally valid for Lauren {version}, payload {payload}.")
    print("Human review must confirm the referenced results. This check does not publish or merge.")
    return 0


if __name__=="__main__":
    raise SystemExit(main())
