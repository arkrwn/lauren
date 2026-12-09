#!/bin/sh
# Installer fixture. No network, no writes outside the temporary directory.
set -eu
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
mkdir -p "$root/mock" "$root/assets" "$root/payload"
FAKE_ASSETS=$root/assets
FAKE_VERSION=$(sed -n 's/^version = "\([0-9][0-9.]*\)"$/\1/p' Cargo.toml)
test -n "$FAKE_VERSION"
candidate_version=$FAKE_VERSION
published_version=$(sed -n 's/^version=${1:-v\([0-9][0-9.]*\)}$/\1/p' install.sh)
test -n "$published_version"
export FAKE_ASSETS FAKE_VERSION
HOME=$root/home
LAUREN_HOME=$HOME/.lauren
export HOME LAUREN_HOME
mkdir -p "$HOME"
cat > "$root/mock/uname" <<'SH'
#!/bin/sh
case "$1" in -s) echo "$FAKE_OS";; -m) echo "$FAKE_ARCH";; *) exit 1;; esac
SH
cat > "$root/mock/curl" <<'SH'
#!/bin/sh
set -eu
until [ "$#" -eq 0 ]; do
    case "$1" in
        https://github.com/arkrwn/lauren/releases/download/v"$FAKE_VERSION"/*) source=${1##*/}; shift;;
        -o) dest=$2; shift 2;;
        *) shift;;
    esac
done
cp "$FAKE_ASSETS/$source" "$dest"
SH
cat > "$root/fixture-lauren" <<'SH'
#!/bin/sh
set -eu
case "$1" in
    --version) printf '%s\n' 'lauren @FIXTURE_VERSION@' ;;
    --help) printf 'Usage:\n  lauren setup\n'
            if [ "${FAKE_LEGACY:-}" != 1 ]; then printf '  lauren bootstrap [DIR]\n'; fi ;;
    bootstrap) [ "${FAKE_BOOTSTRAP_FAIL:-}" != 1 ] || exit 9
               mkdir -p "$LAUREN_HOME"
               if [ ! -e "$LAUREN_HOME/lauren.toml" ]; then
                   printf 'fixture starter\n' > "$LAUREN_HOME/lauren.toml"
               fi ;;
    *) exit 2 ;;
esac
SH
chmod +x "$root/mock/curl" "$root/mock/uname"
make_asset() {
    name="lauren-v$FAKE_VERSION-$1-$2.tar.gz"
    sed "s/@FIXTURE_VERSION@/$FAKE_VERSION/g" "$root/fixture-lauren" > "$root/payload/lauren"
    chmod +x "$root/payload/lauren"
    tar -czf "$root/assets/$name" -C "$root/payload" lauren
    if command -v sha256sum >/dev/null; then hash=$(sha256sum "$root/assets/$name")
    else hash=$(shasum -a 256 "$root/assets/$name"); fi
    printf '%s  %s\n' "${hash%% *}" "$name" > "$root/assets/SHA256SUMS"
}
for os in linux macos; do
    case "$os" in linux) FAKE_OS=Linux;; macos) FAKE_OS=Darwin;; esac
    for arch in x86_64 aarch64; do
        FAKE_ARCH=$arch
        if [ "$os:$arch" = macos:aarch64 ]; then FAKE_ARCH=arm64; fi
        export FAKE_OS FAKE_ARCH
        make_asset "$os" "$arch"
        PATH="$root/mock:$PATH" LAUREN_INSTALL_DIR="$root/bin" sh install.sh "v$FAKE_VERSION"
        test "$("$root/bin/lauren" --version)" = "lauren $FAKE_VERSION"
    done
done
test "$(cat "$LAUREN_HOME/lauren.toml")" = 'fixture starter'
printf 'custom starter\n' > "$LAUREN_HOME/lauren.toml"
# A no-argument install targets the published default, not this candidate.
FAKE_VERSION=$published_version
make_asset macos aarch64
PATH="$root/mock:$PATH" LAUREN_INSTALL_DIR="$root/bin" sh install.sh
test "$("$root/bin/lauren" --version)" = "lauren $FAKE_VERSION"
test "$(cat "$LAUREN_HOME/lauren.toml")" = 'custom starter'

# An older artifact might report the same version without the new command.
FAKE_LEGACY=1 PATH="$root/mock:$PATH" LAUREN_HOME="$root/legacy" \
    LAUREN_INSTALL_DIR="$root/bin" sh install.sh
test ! -e "$root/legacy"

# A failed automatic scaffold must not replace the current installation.
FAKE_VERSION=$candidate_version
make_asset macos aarch64
cp "$root/bin/lauren" "$root/previous"
if FAKE_BOOTSTRAP_FAIL=1 PATH="$root/mock:$PATH" LAUREN_INSTALL_DIR="$root/bin" \
    sh install.sh "v$FAKE_VERSION"; then exit 1; fi
cmp "$root/previous" "$root/bin/lauren"

printf 'bad\n' > "$root/assets/SHA256SUMS"
if PATH="$root/mock:$PATH" LAUREN_INSTALL_DIR="$root/bin" sh install.sh "v$FAKE_VERSION"; then exit 1; fi
test "$("$root/bin/lauren" --version)" = "lauren $published_version"

# A well-formed digest for different bytes must leave the installed file intact.
name="lauren-v$FAKE_VERSION-macos-aarch64.tar.gz"
printf '%064d  %s\n' 0 "$name" > "$root/assets/SHA256SUMS"
printf 'previous installation\n' > "$root/bin/lauren"
if PATH="$root/mock:$PATH" LAUREN_INSTALL_DIR="$root/bin" sh install.sh "v$FAKE_VERSION"; then exit 1; fi
test "$(cat "$root/bin/lauren")" = 'previous installation'
