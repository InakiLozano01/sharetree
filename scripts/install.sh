#!/bin/sh
set -eu

repo=${SHARETREE_REPO_URL:-https://github.com/InakiLozano01/sharetree}
bin=${SHARETREE_BIN_DIR:-$HOME/.local/bin}
tag=${1:-}

fail() {
    echo "sharetree install: $*" >&2
    exit 1
}

fetch() {
    curl -fsSL --retry 3 -o "$2" "$1" || fail "cannot download $1"
}

case "$(uname -s)-$(uname -m)" in
    Linux-x86_64) target=x86_64-unknown-linux-musl ;;
    Linux-aarch64 | Linux-arm64) target=aarch64-unknown-linux-musl ;;
    Darwin-x86_64) target=x86_64-apple-darwin ;;
    Darwin-arm64) target=aarch64-apple-darwin ;;
    *) fail "no release binary for $(uname -s) $(uname -m)" ;;
esac

if [ -z "$tag" ]; then
    latest=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "$repo/releases/latest") ||
        fail "cannot find the latest release; pass a tag such as v0.2.0"
    tag=${latest##*/}
fi
case "$tag" in
    v[0-9]*) ;;
    *) fail "'$tag' is not a release tag such as v0.2.0" ;;
esac

name=sharetree-$tag-$target
work=$(mktemp -d)
staged=
trap 'rm -rf "$work"; [ -z "$staged" ] || rm -f "$staged"' EXIT
trap 'exit 1' HUP INT TERM

fetch "$repo/releases/download/$tag/$name.tar.gz" "$work/$name.tar.gz"
fetch "$repo/releases/download/$tag/$name.tar.gz.sha256" "$work/$name.tar.gz.sha256"
(
    cd "$work"
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum -c "$name.tar.gz.sha256" >/dev/null
    else
        shasum -a 256 -c "$name.tar.gz.sha256" >/dev/null
    fi
) || fail "the checksum of $name.tar.gz does not match; nothing was installed"
tar -xzf "$work/$name.tar.gz" -C "$work"
version=$("$work/$name/sharetree" --version) || fail "the downloaded binary does not run here"

mkdir -p "$bin"
for program in sharetree git-sharetree; do
    staged=$bin/.$program.new.$$
    cp "$work/$name/$program" "$staged"
    chmod 755 "$staged"
    mv -f "$staged" "$bin/$program"
    staged=
done
echo "installed $version in $bin"

found=$(command -v sharetree || :)
if [ "$found" != "$bin/sharetree" ]; then
    echo "sharetree install: PATH finds '${found:-no sharetree}' instead of $bin/sharetree; put $bin first" >&2
fi
