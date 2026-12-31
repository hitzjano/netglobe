#!/bin/sh
# Installs or updates netglobe for the current user. No root needed.
#
#   curl -fsSL https://raw.githubusercontent.com/hitzjano/netglobe/main/install.sh | sh
#
# Uninstall (add --purge to also delete settings and the location database):
#
#   curl -fsSL https://raw.githubusercontent.com/hitzjano/netglobe/main/install.sh | sh -s -- --uninstall

set -eu

url="${NETGLOBE_SOURCE:-https://github.com/hitzjano/netglobe/releases/latest/download}"
name=netglobe-linux-x86_64

fail() {
    echo "netglobe: $*" >&2
    exit 1
}

download() { # url, file
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL --retry 2 -o "$2" "$1"
    elif command -v wget >/dev/null 2>&1; then
        wget -q -O "$2" "$1"
    else
        fail "curl or wget is needed."
    fi
}

uninstall() {
    rm -f "$bin/netglobe" "$data/applications/netglobe.desktop" "$data/icons/hicolor/256x256/apps/netglobe.png"
    for file in $profiles; do
        if [ -f "$file" ] && grep -qF "$marker" "$file"; then
            # Write through the file instead of replacing it, it may be a link to somebody's dotfiles.
            grep -vF "$marker" "$file" >"$tmp/profile" || true
            cat "$tmp/profile" >"$file"
        fi
    done
    if [ "$purge" = yes ]; then
        rm -rf "$data/netglobe" "${XDG_CONFIG_HOME:-$HOME/.config}/netglobe"
        echo "netglobe, its settings and the location database are removed."
    else
        echo "netglobe is removed. Settings and the location database are kept, --purge deletes them too."
    fi
}

add_to_path() {
    case ":$PATH:" in
        *":$bin:"*) return ;;
    esac
    # The line contains the marker, so uninstalling finds it again.
    # shellcheck disable=SC2016 # expanded when the shell starts
    line='case ":$PATH:" in *":$HOME/.local/bin:"*) ;; *) export PATH="$HOME/.local/bin:$PATH" ;; esac '"$marker"
    for file in $profiles; do
        # .profile is always used, the others only if they exist.
        [ -f "$file" ] || [ "$file" = "$HOME/.profile" ] || continue
        grep -qF "$marker" "$file" 2>/dev/null || printf '\n%s\n' "$line" >>"$file"
    done
    echo "Added $bin to PATH. It works in new terminals, or after logging in again."
}

install() {
    [ "$(uname -s)" = Linux ] || fail "this script is for Linux. For Windows see https://github.com/hitzjano/netglobe"
    case "$(uname -m)" in
        x86_64 | amd64) ;;
        *) fail "there is no ready-made program for $(uname -m), only for x86_64. You can build it with cargo, see the README." ;;
    esac
    command -v sha256sum >/dev/null 2>&1 || fail "sha256sum is needed."
    if ldd --version 2>&1 | grep -qi musl; then
        fail "this system uses musl. The ready-made program needs glibc 2.35 or newer."
    fi

    echo "Downloading netglobe ..."
    for file in "$name" "$name.sha256" netglobe.png; do
        download "$url/$file" "$tmp/$file" || fail "cannot download $url/$file"
    done
    want=$(cut -d ' ' -f 1 "$tmp/$name.sha256")
    have=$(sha256sum "$tmp/$name" | cut -d ' ' -f 1)
    [ "$want" = "$have" ] || fail "the checksum does not match. Nothing was installed."

    chmod 755 "$tmp/$name"
    version=$("$tmp/$name" --version) || fail "the program does not start here. It needs glibc 2.35 or newer. Nothing was installed."

    mkdir -p "$bin" "$data/applications" "$data/icons/hicolor/256x256/apps"
    # Copy next to the target first: replacing by renaming also works while netglobe is running.
    cp "$tmp/$name" "$bin/.netglobe.new"
    mv -f "$bin/.netglobe.new" "$bin/netglobe"
    cp "$tmp/netglobe.png" "$data/icons/hicolor/256x256/apps/netglobe.png"
    cat >"$data/applications/netglobe.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=netglobe
Comment=See which program talks to which server
Exec="$bin/netglobe"
Icon=$data/icons/hicolor/256x256/apps/netglobe.png
Terminal=false
Categories=Network;Monitor;
StartupWMClass=netglobe
EOF
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database "$data/applications" 2>/dev/null || true
    fi
    echo "Installed $version in $bin"
    add_to_path
    echo "Start it from the menu or with: netglobe"
}

# Everything runs from here, so a download that was cut off does nothing.
main() {
    [ -n "${HOME:-}" ] || fail "HOME is not set."
    [ "$(id -u)" != 0 ] || [ -n "${NETGLOBE_ALLOW_ROOT:-}" ] || fail "please run it as your normal user, without sudo."
    bin="$HOME/.local/bin"
    data="${XDG_DATA_HOME:-$HOME/.local/share}"
    marker='# added by netglobe'
    profiles="$HOME/.profile $HOME/.bash_profile $HOME/.bashrc $HOME/.zshrc"
    action=install
    purge=no
    for arg in "$@"; do
        case "$arg" in
            --uninstall) action=uninstall ;;
            --purge) purge=yes ;;
            *) fail "unknown option: $arg" ;;
        esac
    done
    [ "$purge" = no ] || [ "$action" = uninstall ] || fail "--purge only works together with --uninstall."
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM
    "$action"
}

main "$@"
