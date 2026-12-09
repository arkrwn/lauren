#!/usr/bin/env python3
"""Verify every locked crates.io release against the official sparse index."""

import concurrent.futures
import json
from pathlib import Path
import re
import sys
import tomllib
import urllib.error
import urllib.request

CRATES_SOURCES = frozenset({
    "registry+https://github.com/rust-lang/crates.io-index",
    "registry+sparse+https://index.crates.io/",
})
INDEX = "https://index.crates.io/"
MAX_INDEX = 12 * 1024 * 1024


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


def entry_path(name):
    if not re.fullmatch("[A-Za-z0-9_-]{1,64}", name):
        raise ValueError("Unexpected crate name")
    p = name.lower()
    if len(p) <= 2:
        return f"{len(p)}/{p}"
    if len(p) == 3:
        return f"3/{p[0]}/{p}"
    return f"{p[:2]}/{p[2:4]}/{p}"


def inspect(expected, body):
    found = {}
    for row in body.splitlines():
        obj = json.loads(row)
        version = obj["vers"]
        if version in expected:
            if version in found:
                raise ValueError("Duplicate index version row")
            found[version] = obj

    problems = []
    for version, checksum in sorted(expected.items()):
        row = found.get(version)
        if row is None:
            problems.append(f"{version}: missing from index")
        elif row.get("cksum") != checksum:
            problems.append(f"{version}: registry checksum differs from Cargo.lock")
        elif type(row.get("yanked")) is not bool:
            problems.append(f"{version}: registry yank status unavailable")
        elif row["yanked"]:
            problems.append(f"{version}: yanked")
    return problems


def verify(item):
    name, expected = item
    try:
        request = urllib.request.Request(INDEX + entry_path(name),
                                         headers={"User-Agent": "lauren-release-gate/1"})
        with urllib.request.build_opener(NoRedirect()).open(request, timeout=12) as res:
            body = res.read(MAX_INDEX + 1)
        if len(body) > MAX_INDEX:
            raise ValueError("Index entry exceeds bounded transfer size")
        return name, inspect(expected, body)
    except (OSError, ValueError, KeyError) as err:
        return name, [f"registry proof unavailable ({type(err).__name__})"]


def main():
    lock = Path(sys.argv[1] if len(sys.argv) > 1 else "Cargo.lock")
    dependencies = {}
    for p in tomllib.loads(lock.read_text(encoding="utf-8"))["package"]:
        source = p.get("source")
        if not source:
            continue  # local workspace package, not a crates.io release
        if source not in CRATES_SOURCES:
            raise SystemExit("Registry gate does not have verification for a non-crates.io source.")
        digest = p.get("checksum")
        if not isinstance(digest,str) or not re.fullmatch("[0-9a-f]{64}", digest):
            raise SystemExit("Registry gate requires a full Cargo.lock crate checksum.")
        prior = dependencies.setdefault(p["name"],{}).setdefault(p["version"],digest)
        if prior != digest:
            raise SystemExit("Conflicting checksums for the same package and version.")

    with concurrent.futures.ThreadPoolExecutor(max_workers=10) as executor:
        results = list(executor.map(verify, sorted(dependencies.items())))
    failures = 0
    for name, issues in results:
        for issue in issues:
            print(f"{name}: {issue}", file=sys.stderr)
            failures += 1
    count = sum(map(len, dependencies.values()))
    print(f"crates.io locked-version proof: {count} package versions, {failures} issues or unavailable results.")
    return int(failures > 0)


if __name__ == "__main__":
    raise SystemExit(main())
