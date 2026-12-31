#!/bin/sh
# Tests install.sh with a local "release". Usage: tests/install.sh <netglobe binary>
# Uses a temporary home folder and does not touch the real one.
# shellcheck disable=SC2016 # single quotes are intended, other shells expand them
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/release" "$work/home"
cp "$1" "$work/release/netglobe-linux-x86_64"
cp "$here/assets/icon.png" "$work/release/netglobe.png"
(cd "$work/release" && sha256sum netglobe-linux-x86_64 >netglobe-linux-x86_64.sha256)

run() {
    env -i HOME="$work/home" PATH="${TEST_PATH:-/usr/bin:/bin}" NETGLOBE_ALLOW_ROOT=1 \
        NETGLOBE_SOURCE="file://$work/release" sh "$here/install.sh" "$@"
}
must_fail() {
    if run >"$work/out" 2>&1; then echo "should have failed"; exit 1; fi
    cat "$work/out"
}

echo "== wrong checksum"
cp "$work/release/netglobe-linux-x86_64.sha256" "$work/good"
echo "0000  netglobe-linux-x86_64" >"$work/release/netglobe-linux-x86_64.sha256"
must_fail
grep -q "checksum does not match" "$work/out"
[ ! -e "$work/home/.local/bin/netglobe" ]
cp "$work/good" "$work/release/netglobe-linux-x86_64.sha256"

echo "== wrong architecture"
mkdir "$work/fake"
printf '#!/bin/sh\n[ "$1" = -m ] && echo riscv64 || echo Linux\n' >"$work/fake/uname"
chmod +x "$work/fake/uname"
TEST_PATH="$work/fake:/usr/bin:/bin" must_fail
grep -q "riscv64" "$work/out"

echo "== release is missing"
mv "$work/release" "$work/gone"
must_fail
grep -q "cannot download" "$work/out"
mv "$work/gone" "$work/release"

echo "== install"
echo "# my own line" >"$work/home/.bashrc"
run
"$work/home/.local/bin/netglobe" --version
grep -q "^Exec=\"$work/home/.local/bin/netglobe\"" "$work/home/.local/share/applications/netglobe.desktop"
if command -v desktop-file-validate >/dev/null; then desktop-file-validate "$work/home/.local/share/applications/netglobe.desktop"; fi
found=$(env -i HOME="$work/home" PATH=/usr/bin:/bin sh -c '. "$HOME/.profile"; command -v netglobe')
[ "$found" = "$work/home/.local/bin/netglobe" ]

echo "== update while running"
"$work/home/.local/bin/netglobe" --console --demo >/dev/null &
pid=$!
run
kill "$pid"
[ "$(grep -c "added by netglobe" "$work/home/.bashrc")" = 1 ]

echo "== uninstall"
mkdir -p "$work/home/.config/netglobe" "$work/home/.local/share/netglobe"
run --uninstall
[ ! -e "$work/home/.local/bin/netglobe" ] && [ ! -e "$work/home/.local/share/applications/netglobe.desktop" ]
[ -d "$work/home/.config/netglobe" ]
grep -q "my own line" "$work/home/.bashrc"
if grep -q netglobe "$work/home/.bashrc" "$work/home/.profile"; then exit 1; fi
run --uninstall --purge
[ ! -e "$work/home/.config/netglobe" ] && [ ! -e "$work/home/.local/share/netglobe" ]
echo "all installer tests passed"
