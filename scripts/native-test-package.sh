#!/bin/sh
# Build and verify a local candidate on the current machine.
set -eu
cd "$(dirname "$0")/.."

case "$(uname -s)" in
    Darwin)
        platform=macos
        xcode-select -p >/dev/null
        ;;
    Linux) platform=linux ;;
    *) printf >&2 'Run this script on macOS or Linux.\n'; exit 1 ;;
esac

case "$(uname -m)" in
    arm64|aarch64) arch=aarch64 ;;
    x86_64|amd64) arch=x86_64 ;;
    *) printf >&2 'Lauren supports ARM64 and x86-64.\n'; exit 1 ;;
esac

host=$(rustc -vV | awk '/^host:/ {print $2}')
case "$platform/$host" in
    "macos/$arch-apple-darwin"|"linux/$arch-unknown-linux-gnu") ;;
    *) printf >&2 'Rust host %s does not match this native build (%s %s).\n' "$host" "$platform" "$arch"; exit 1 ;;
esac

target_dir=${CARGO_TARGET_DIR:-target}
(unset CARGO_BUILD_TARGET; cargo build --release --locked --target-dir "$target_dir")
binary="$target_dir/release/lauren"
version=$("$binary" --version)
archive="lauren-v${version#lauren }-$platform-$arch.tar.gz"

sh tests/install.sh
sh tests/package.sh "$binary"
out=$(mktemp -d "$target_dir/lauren-test.XXXXXX")
sh scripts/package.sh "$binary" "$out/$archive"
(
    cd "$out"
    if [ "$platform" = macos ]; then
        shasum -a 256 "$archive" > SHA256SUMS
        shasum -a 256 -c SHA256SUMS
    else
        sha256sum "$archive" > SHA256SUMS
        sha256sum -c SHA256SUMS
    fi
    mkdir extracted
    tar -xzf "$archive" -C extracted
)
test "$("$out/extracted/lauren" --version)" = "$version"
python3 tests/stream_cli.py "$out/extracted/lauren"
python3 tests/fallback_cli.py "$out/extracted/lauren"
python3 tests/portal_cli.py "$out/extracted/lauren"
python3 tests/automatic_memory.py "$out/extracted/lauren"
python3 tests/a2a_local.py "$out/extracted/lauren"
python3 tests/knowledge_models.py "$out/extracted/lauren"
python3 tests/local_chat_pty.py "$out/extracted/lauren"
python3 tests/voice_cli.py "$out/extracted/lauren"
mkdir "$out/first-run"
python3 tests/first_run_acceptance.py "$out/first-run" "$PWD" "$out/$archive"

printf '%s\n' "$version ($host)"
printf 'Package: %s/%s\nChecksum: %s/SHA256SUMS\nBinary: %s/extracted/lauren\n' "$out" "$archive" "$out" "$out"
