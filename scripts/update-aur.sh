#!/bin/bash
set -euo pipefail

version=${1:?usage: scripts/update-aur.sh <version without v>}
repo=${SHARETREE_REPO_URL:-https://github.com/InakiLozano01/sharetree}
cd -- "$(dirname -- "$0")/../packaging/aur"

checked() {
    [[ $1 =~ ^[0-9a-f]{64}$ ]] || {
        echo "update-aur: unexpected checksum '$1' for $2" >&2
        exit 1
    }
}

binary_sum() {
    curl -fsSL "$repo/releases/download/v$version/sharetree-v$version-$1-unknown-linux-musl.tar.gz.sha256" | cut -d' ' -f1
}

x86_64=$(binary_sum x86_64)
aarch64=$(binary_sum aarch64)
source=$(curl -fsSL "$repo/archive/refs/tags/v$version.tar.gz" | sha256sum | cut -d' ' -f1)
checked "$x86_64" x86_64
checked "$aarch64" aarch64
checked "$source" source

for package in sharetree-bin sharetree; do
    old=$(sed -n 's/^pkgver=//p' "$package/PKGBUILD")
    sed -i -E \
        -e "s/^pkgver=.*/pkgver=$version/" \
        -e "s/^pkgrel=.*/pkgrel=1/" \
        -e "s/^(sha256sums_x86_64=).*/\1('$x86_64')/" \
        -e "s/^(sha256sums_aarch64=).*/\1('$aarch64')/" \
        -e "s/^(sha256sums=).*/\1('$source')/" "$package/PKGBUILD"
    sed -i -E \
        -e "/pkgver|source/s/${old//./\\.}/$version/g" \
        -e "s/(pkgrel = ).*/\11/" \
        -e "s/(sha256sums_x86_64 = ).*/\1$x86_64/" \
        -e "s/(sha256sums_aarch64 = ).*/\1$aarch64/" \
        -e "s/(sha256sums = ).*/\1$source/" "$package/.SRCINFO"
done
echo "updated the AUR packages to $version; build both with makepkg on Arch before publishing"
