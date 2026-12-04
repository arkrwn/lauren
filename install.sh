#!/bin/sh
set -eu

version=${1:-v0.0.4}
case "$version" in *[!v0-9.]*)
    printf >&2 'Invalid version.\n'
    exit 2 ;;
esac
if [ "$#" -gt 1 ] || ! printf '%s\n' "$version" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+$'; then
    printf >&2 'Usage: sh install.sh [vMAJOR.MINOR.PATCH]\n'
    exit 2
fi

case "$(uname -s)" in
    Linux) os=linux ;;
    Darwin) os=macos ;;
    *) printf >&2 'Lauren supports macOS and Linux.\n'; exit 1 ;;
esac
case "$(uname -m)" in
    x86_64|amd64) arch=x86_64 ;;
    arm64|aarch64) arch=aarch64 ;;
    *) printf >&2 'Lauren supports x86_64 and ARM64.\n'; exit 1 ;;
esac

base="https://github.com/arkrwn/lauren/releases/download/$version"
archive="lauren-$version-$os-$arch.tar.gz"
destination=${LAUREN_INSTALL_DIR:-"$HOME/.local/bin"}
work=$(mktemp -d)
staged=''
trap 'rm -rf "$work"; if [ -n "$staged" ]; then rm -f "$staged"; fi' EXIT
trap 'exit 1' HUP INT TERM
download() {
    if [ -n "${LAUREN_RELEASE_DIR:-}" ]; then
        # An unpublished candidate can be installed from a local release bundle.
        cat "$LAUREN_RELEASE_DIR/${1##*/}" > "$2"
        return
    fi
    curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
        --tlsv1.2 --connect-timeout 15 --max-time 180 --retry 2 "$1" -o "$2"
}
download "$base/$archive" "$work/$archive"
download "$base/SHA256SUMS" "$work/SHA256SUMS"
expected=$(awk -v name="$archive" '$2 == name {print $1}' "$work/SHA256SUMS")
if ! printf '%s\n' "$expected" | grep -Eq '^[0-9a-f]{64}$' || [ "${#expected}" -ne 64 ]; then
    printf >&2 'Missing or ambiguous SHA-256 checksum for %s\n' "$archive"
    exit 1
fi
if command -v sha256sum >/dev/null 2>&1; then
    actual=$(sha256sum "$work/$archive" | awk '{print $1}')
else
    actual=$(shasum -a 256 "$work/$archive" | awk '{print $1}')
fi
if [ "$actual" != "$expected" ]; then
    printf >&2 'Checksum mismatch. No binary installed.\n'
    exit 1
fi

mkdir -p "$destination"
staged=$(mktemp "$destination/.lauren-install.XXXXXX")
tar -xzOf "$work/$archive" lauren > "$staged"
chmod 0755 "$staged"
if [ "$("$staged" --version)" != "lauren ${version#v}" ]; then
    printf >&2 'Downloaded binary did not report the requested version.\n'
    exit 1
fi
if [ -d "$destination/lauren" ]; then
    printf >&2 'Install path already contains a lauren directory.\n'
    exit 1
fi
if "$staged" --help 2>&1 | grep -Eq '(^[[:space:]]*(lauren[[:space:]]+)?bootstrap([[:space:]]|$)|[|]bootstrap[|])'; then
    if ! "$staged" bootstrap; then
        printf >&2 'Lauren starter setup failed. Existing binary left unchanged.\n'
        exit 1
    fi
fi
mv -f "$staged" "$destination/lauren"
staged=''
printf 'Installed %s\nNext: "%s" setup\n' "$version" "$destination/lauren"
