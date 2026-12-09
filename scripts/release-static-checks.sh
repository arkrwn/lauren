#!/bin/sh
# Run on trusted Lauren source in a restricted workspace, with no release credentials.
set -eu

: "${CARGO_AUDIT:=cargo-audit}"
: "${GITLEAKS:=gitleaks}"

# Do not permit local exception/config files to suppress release-gate findings.
for f in .cargo/audit.toml .audit.toml .gitleaks.toml .gitleaksignore; do
    if test -e "$f" || test -L "$f"; then
        printf >&2 'Release gate refuses local scanner exceptions: %s\n' "$f"
        exit 1
    fi
done

# Static gate must fail if the advisory feed cannot be fetched. A successful
# cargo-audit command does not establish a zero on GitHub Dependabot.
source_root=$(pwd -P)
audit_tmp=$(mktemp -d)
trap 'rm -rf "$audit_tmp"' EXIT
mkdir "$audit_tmp/home"
mkdir -p "$audit_tmp/cargo/registry/index"
: > "$audit_tmp/gitleaksignore"
# Remove inherited switches that could inject exemptions, alternate source,
# or bypass fetching. Keep PATH/HOME/Cargo cache for pinned executables.
unset GITLEAKS_CONFIG GITLEAKS_CONFIG_TOML CARGO_AUDIT_NO_FETCH       CARGO_AUDIT_IGNORE CARGO_AUDIT_FILE CARGO_AUDIT_DATABASE CARGO_AUDIT_IGNORE_DB 2>/dev/null || :
status=0
# The vendored source is still associated with its registry package in Cargo.lock.
# Authenticate exactly the upstream bytes used by the temporary replacement.
if curl -fsSL --proto '=https' --proto-redir '=https' --max-time 45 \
    https://static.crates.io/crates/serde_with/serde_with-3.25.0.crate \
    -o "$audit_tmp/serde_with.crate"; then
    python3 scripts/verify-vendored-serde-with.py "$audit_tmp/serde_with.crate" || status=1
else
    printf >&2 'Could not verify vendored serde_with against crates.io.\n'
    status=1
fi
# cargo-audit discovers config through HOME/CARGO_HOME and the working tree.
# Use an empty tool home and pass the tracked lockfile by absolute path.
(
    cd "$audit_tmp"
    export HOME="$audit_tmp/home" CARGO_HOME="$audit_tmp/cargo"
    "$CARGO_AUDIT" audit --file "$source_root/Cargo.lock" --db "$audit_tmp/advisories" \
        --url https://github.com/RustSec/advisory-db --deny warnings --no-yanked
) > "$audit_tmp/rustsec.log" 2>&1 || status=1
cat "$audit_tmp/rustsec.log"
# Yank status and checksums are verified independently against the official
# sparse index, not from a potentially stale or absent local Cargo cache.
python3 scripts/check-crates-index.py "$source_root/Cargo.lock" || status=1
if test -d "$audit_tmp/advisories"; then
    git -C "$audit_tmp/advisories" rev-parse HEAD || status=1
fi
# Redact scanner output too. Scan the exact tracked tree, without caching or
# printing old commits, local fixture keys, temp files or build artifacts.
mkdir "$audit_tmp/source"
git archive HEAD | tar -x -C "$audit_tmp/source"
"$GITLEAKS" dir --redact=100 --no-banner --ignore-gitleaks-allow     --gitleaks-ignore-path "$audit_tmp/gitleaksignore" "$audit_tmp/source" || status=1
exit "$status"
