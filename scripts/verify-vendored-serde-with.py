#!/usr/bin/env python3
"""Verify the narrowly scoped Cargo #10801 workaround against the official crate."""

import hashlib
from pathlib import Path, PurePosixPath
import sys
import tarfile
import tomllib

VERSION = "3.25.0"
SHA256 = "56cb1ca7c93ae63d6439b5250f6b6b040f7e121f32e5dd2f5d523dd4149b3204"
SOURCE = "registry+https://github.com/rust-lang/crates.io-index"
FILES = frozenset(("Cargo.toml", "LICENSE-APACHE", "LICENSE-MIT", "README.md"))
VENDOR = Path("vendor/serde_with")
EDGES = (b'    "chrono_0_4?/alloc",\n', b'    "chrono_0_4?/clock",\n', b'    "chrono_0_4?/std",\n')


def require(valid, message):
    if not valid:
        raise ValueError(message)


def verify(archive):
    require(archive.stat().st_size < 2_000_000, "Unexpected archive size.")
    require(hashlib.sha256(archive.read_bytes()).hexdigest() == SHA256,
            "Official serde_with archive checksum mismatch.")
    require(VENDOR.is_dir() and not VENDOR.is_symlink(), "Missing regular vendor directory.")
    expected = {}
    prefix = f"serde_with-{VERSION}"
    with tarfile.open(archive, mode="r:gz") as tar:
        for member in tar:
            path = PurePosixPath(member.name)
            require(path.parts and path.parts[0] == prefix and ".." not in path.parts,
                    "Unexpected upstream tar entry.")
            rel = PurePosixPath(*path.parts[1:]).as_posix()
            if member.isdir() or not (rel in FILES or rel.startswith("src/")):
                continue
            require(member.isfile() and rel not in expected and member.size < 600_000,
                    "Invalid upstream serde_with file.")
            with tar.extractfile(member) as stream:
                expected[rel] = stream.read()
    require(FILES <= expected.keys() and "src/lib.rs" in expected,
            "Incomplete official serde_with archive.")
    manifest = expected["Cargo.toml"]
    for edge in EDGES:
        require(manifest.count(edge) == 1, "Upstream feature layout changed; review required.")
        manifest = manifest.replace(edge, b"")
    expected["Cargo.toml"] = manifest
    actual = {}
    for path in VENDOR.rglob("*"):
        require(not path.is_symlink(), "Links are not permitted in the vendored source.")
        if not path.is_dir():
            require(path.is_file(), "Unexpected non-file in the vendored source.")
            rel = path.relative_to(VENDOR).as_posix()
            require(rel in expected and path.stat().st_size == len(expected[rel]),
                    f"Unexpected vendored file or size: {rel}")
            actual[rel] = path.read_bytes()
    require(actual.keys() == expected.keys(), "Missing vendored files.")
    for rel, data in actual.items():
        require(data == expected[rel], f"Unreviewed changes in vendored file: {rel}")

    root = tomllib.loads(Path("Cargo.toml").read_text())
    require(root.get("replace", {}) == {f"serde_with:{VERSION}": {"path":"vendor/serde_with"}},
            "Unexpected package replacement; review and update the integrity gate.")
    lock = tomllib.loads(Path("Cargo.lock").read_text())["package"]
    crates = [p for p in lock if p["name"] == "serde_with"]
    require(len(crates) == 2, "Expected one original and one local serde_with lock entry.")
    require(any(p.get("source") == SOURCE and p.get("checksum") == SHA256
                and p.get("version") == VERSION and p.get("replace") == f"serde_with {VERSION}"
                for p in crates), "Registry identity required for official crate advisory checks.")
    require(any("source" not in p and "replace" not in p and p.get("version") == VERSION
                for p in crates), "Cargo did not resolve the verified replacement.")
    require(not any(p["name"] == "chrono" for p in lock), "The inactive chrono edge returned.")
    print(f"Verified {len(actual)} vendored files against serde_with {VERSION}; "
          "only three inactive chrono feature links differ.")


if __name__ == "__main__":
    try:
        require(len(sys.argv) == 2, "Usage: verify-vendored-serde-with.py OFFICIAL.crate")
        verify(Path(sys.argv[1]))
    except (OSError, ValueError, KeyError, tarfile.TarError) as exc:
        print(f"Vendor verification failed: {exc}", file=sys.stderr)
        raise SystemExit(1)
