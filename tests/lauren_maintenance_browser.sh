#!/bin/sh
# Use an independently trusted SHA-256 for the exact Linux package to test.
set -eu
{ test "$#" = 3 || test "$#" = 6; } || {
    printf >&2 'Usage: %s ARCHIVE VERSION SHA256 [NEXT_ARCHIVE NEXT_VERSION NEXT_SHA256]\n' "$0"; exit 2;
}
archive=$(realpath -- "$1")
version=$2
sha256=$3
if [ "$#" = 6 ]; then
    LAUREN_TEST_MAINTENANCE_NEXT_ARCHIVE=$(realpath -- "$4")
    LAUREN_TEST_MAINTENANCE_NEXT_VERSION=$5
    LAUREN_TEST_MAINTENANCE_NEXT_SHA=$6
    export LAUREN_TEST_MAINTENANCE_NEXT_ARCHIVE LAUREN_TEST_MAINTENANCE_NEXT_VERSION LAUREN_TEST_MAINTENANCE_NEXT_SHA
fi
cd "$(dirname -- "$0")/.."
repo="$PWD"
test_home=$(mktemp -d "${TMPDIR:-/tmp}/lauren-maintenance-browser.XXXXXX")
trap 'rm -rf -- "$test_home"' EXIT
trap 'exit 1' HUP INT TERM
chmod 700 "$test_home"
root="$test_home/site"
tool="$repo/scripts/lauren-maintenance.py"
"$tool" --root "$root" init --archive "$archive" --version "$version" --sha256 "$sha256" --apply
cat > "$test_home/wrapped-lauren" <<WRAP
#!/bin/sh
exec "\$LAUREN_TEST_MAINTENANCE_TOOL" --root "\$LAUREN_TEST_MAINTENANCE_ROOT" run -- "\$@"
WRAP
chmod 700 "$test_home/wrapped-lauren"
export LAUREN_TEST_MAINTENANCE_TOOL="$tool"
export LAUREN_TEST_MAINTENANCE_ROOT="$root"
export LAUREN_TEST_MAINTENANCE_VERSION="$version"
node tests/portal_team_browser.cjs "$test_home/wrapped-lauren"
