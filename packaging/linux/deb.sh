#!/usr/bin/env bash
# Packs a built Quota as a .deb: deb.sh <binary> <version> <output folder>
set -euo pipefail
binary=$1 version=$2 out=$3
here=$(cd "$(dirname "$0")" && pwd)
icons=$here/../../app/icons
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
root=$work/root

install -Dm755 "$binary" "$root/usr/bin/Quota"
install -Dm644 "$here/Quota.desktop" "$root/usr/share/applications/Quota.desktop"
install -Dm644 "$icons/32x32.png" "$root/usr/share/icons/hicolor/32x32/apps/Quota.png"
install -Dm644 "$icons/128x128.png" "$root/usr/share/icons/hicolor/128x128/apps/Quota.png"
install -Dm644 "$icons/128x128@2x.png" "$root/usr/share/icons/hicolor/256x256@2/apps/Quota.png"

# What it's linked to, worked out from the binary.
mkdir "$work/debian"
echo 'Source: quota' >"$work/debian/control"
depends=$(cd "$work" && dpkg-shlibdeps -O --ignore-missing-info root/usr/bin/Quota | sed -n 's/^shlibs:Depends=//p')

mkdir "$root/DEBIAN"
cat >"$root/DEBIAN/control" <<CONTROL
Package: quota
Version: $version
Architecture: amd64
Maintainer: Quota
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: $depends, libvulkan1
Recommends: mesa-vulkan-drivers, gnome-keyring | libpam-kwallet5
Section: utils
Priority: optional
Description: See how much AI usage you have left
 Quota shows the remaining usage of your Claude, ChatGPT, Anthropic API,
 OpenAI API, OpenRouter and DeepSeek accounts in one place.
CONTROL
mkdir -p "$out"
dpkg-deb --root-owner-group --build "$root" "$out/Quota_${version}_amd64.deb"
