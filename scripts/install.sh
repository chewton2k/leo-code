#!/bin/sh
# Installs or updates Leo Code.app from the latest GitHub release.
# curl -fsSL https://github.com/chewton2k/leo-code/releases/latest/download/install.sh | sh
# A curl download carries no quarantine flag, so macOS opens the app without the unidentified-developer prompt.
set -eu
REPO=chewton2k/leo-code
APPLICATIONS=${LEO_APPLICATIONS_DIR:-/Applications}
fail() { printf 'Leo Code could not be installed: %s\n' "$*" >&2; exit 1; }
[ "$(uname -s)-$(uname -m)" = Darwin-arm64 ] || fail 'Leo Code needs a Mac with Apple Silicon. Nothing was changed.'
case "$APPLICATIONS" in /*) ;; *) fail 'LEO_APPLICATIONS_DIR must be an absolute folder.' ;; esac
if [ -z "${LEO_APPLICATIONS_DIR:-}" ] && ! [ -w /Applications ]; then APPLICATIONS="$HOME/Applications"; fi
app="$APPLICATIONS/Leo Code.app"
running() { ps -axo comm= 2>/dev/null | grep -Fxq "$app/Contents/MacOS/leo-code"; }
running && fail 'Quit Leo Code first, then run the installer again.'

work=$(mktemp -d)
staged=''
parked=''
ok=''
cleanup() {
    status=$?
    trap - EXIT
    if [ -z "$ok" ] && [ -n "$parked" ] && [ -d "$parked" ] && [ ! -e "$app" ]; then mv "$parked" "$app"; fi
    [ -z "$staged" ] || rm -rf "$staged"
    rm -rf "$work"
    exit "$status"
}
trap cleanup EXIT
trap 'exit 130' HUP INT TERM

fetch() { curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' --connect-timeout 15 --max-time 600 --retry 2 --output "$2" "$1"; }
archive="$work/leo.app.tar.gz"
if [ -n "${LEO_INSTALL_ARCHIVE:-}" ]; then
    cp "$LEO_INSTALL_ARCHIVE" "$archive"
else
    fetch "https://github.com/$REPO/releases/latest/download/latest.json" "$work/latest.json" || fail 'GitHub did not answer. Check your connection and try again.'
    field() { plutil -extract "$1" raw -o - "$work/latest.json" 2>/dev/null; }
    version=$(field version) && url=$(field url) && sha256=$(field sha256) || fail 'The release manifest could not be read.'
    case "$url" in "https://github.com/$REPO/releases/download/v$version/"*) ;; *) fail 'The release points somewhere unexpected.' ;; esac
    printf 'Downloading Leo Code %s...\n' "$version"
    fetch "$url" "$archive" || fail 'The download failed. Check your connection and try again.'
    [ "$(shasum -a 256 "$archive" | awk '{print $1}')" = "$sha256" ] || fail 'The download is damaged. Try again.'
fi
# Only plain files and folders under Leo Code.app/, nothing that climbs out of it.
tar -tvzf "$archive" | awk '$1 !~ /^[-d]/ {exit 1}' || fail 'The archive contains links or special files.'
tar -tzf "$archive" | awk '$0 !~ /^Leo Code[.]app(\/|$)/ || $0 ~ /(^|\/)[.][.](\/|$)/ {bad=1} END {exit bad || NR == 0}' || fail 'The archive contains unexpected paths.'
mkdir "$work/unpacked"
tar -xzf "$archive" -C "$work/unpacked" || fail 'The app could not be unpacked.'
new="$work/unpacked/Leo Code.app"
[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$new/Contents/Info.plist" 2>/dev/null)" = dev.leo.code ] || fail 'This archive is not the Leo Code app.'
codesign --verify --deep --strict "$new" || fail 'The app signature is damaged. Try again.'

mkdir -p "$APPLICATIONS" || fail "$APPLICATIONS is not writable."
[ ! -L "$app" ] || fail "$app is a link. Remove it and try again."
if [ -e "$app" ]; then
    [ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$app/Contents/Info.plist" 2>/dev/null)" = dev.leo.code ] ||
        fail "$app belongs to another application. Move it aside first."
fi
running && fail 'Quit Leo Code first, then run the installer again.'
staged=$(mktemp -d "$APPLICATIONS/.leo-install.XXXXXX") || fail "$APPLICATIONS is not writable."
ditto "$new" "$staged/app" || fail 'The app could not be copied. Check free disk space.'
xattr -dr com.apple.quarantine "$staged/app" 2>/dev/null || true
if [ -e "$app" ]; then parked="$staged/previous.app"; mv "$app" "$parked" || fail 'The previous app could not be moved aside.'; fi
mv "$staged/app" "$app" || fail "The app could not be put in $APPLICATIONS."
ok=1
printf 'Leo Code is installed in %s. Open it from Applications or run: open "%s"\nIt updates itself from now on.\n' "$app" "$app"
