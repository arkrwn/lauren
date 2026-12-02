#!/bin/sh
# Installer fixture. No network, no writes outside the temporary directory.
set -eu
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
mkdir -p "$root/mock" "$root/assets" "$root/payload"
FAKE_ASSETS=$root/assets
export FAKE_ASSETS
cat > "$root/mock/uname" <<'SH'
#!/bin/sh
case "$1" in -s) echo "$FAKE_OS";; -m) echo "$FAKE_ARCH";; *) exit 1;; esac
SH
cat > "$root/mock/curl" <<'SH'
#!/bin/sh
set -eu
until [ "$#" -eq 0 ]; do
    case "$1" in
        https://github.com/arkrwn/lauren/releases/download/v0.0.6/*) source=${1##*/}; shift;;
        -o) dest=$2; shift 2;;
        *) shift;;
    esac
done
cp "$FAKE_ASSETS/$source" "$dest"
SH
cat > "$root/payload/lauren" <<'SH'
#!/bin/sh
[ "$1" = "--version" ] && printf '%s\n' 'lauren 0.0.6'
SH
chmod +x "$root/mock/curl" "$root/mock/uname" "$root/payload/lauren"
for os in linux macos; do
    case "$os" in linux) FAKE_OS=Linux;; macos) FAKE_OS=Darwin;; esac
    for arch in x86_64 aarch64; do
        FAKE_ARCH=$arch
        if [ "$os:$arch" = macos:aarch64 ]; then FAKE_ARCH=arm64; fi
        export FAKE_OS FAKE_ARCH
        name="lauren-v0.0.6-$os-$arch.tar.gz"
        tar -czf "$root/assets/$name" -C "$root/payload" lauren
        if command -v sha256sum >/dev/null; then hash=$(sha256sum "$root/assets/$name")
        else hash=$(shasum -a 256 "$root/assets/$name"); fi
        printf '%s  %s\n' "${hash%% *}" "$name" > "$root/assets/SHA256SUMS"
        PATH="$root/mock:$PATH" LAUREN_INSTALL_DIR="$root/bin" sh install.sh v0.0.6
        test "$("$root/bin/lauren" --version)" = 'lauren 0.0.6'
    done
done
printf 'bad\n' > "$root/assets/SHA256SUMS"
if PATH="$root/mock:$PATH" LAUREN_INSTALL_DIR="$root/bin" sh install.sh v0.0.6; then exit 1; fi
test "$("$root/bin/lauren" --version)" = 'lauren 0.0.6'

# A well-formed digest for different bytes must leave the installed file intact.
name="lauren-v0.0.6-macos-aarch64.tar.gz"
printf '%064d  %s\n' 0 "$name" > "$root/assets/SHA256SUMS"
printf 'previous installation\n' > "$root/bin/lauren"
if PATH="$root/mock:$PATH" LAUREN_INSTALL_DIR="$root/bin" sh install.sh v0.0.6; then exit 1; fi
test "$(cat "$root/bin/lauren")" = 'previous installation'
