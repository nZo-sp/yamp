#!/usr/bin/env bash
# Build the macOS (Apple Silicon) release archive of yamp (spec 048 D2).
#
# Usage: contrib/macos-release.sh <version>             build and package
#        contrib/macos-release.sh <version> <binary>    only package <binary> (dry runs)
#
# Needs: cargo with the aarch64-apple-darwin target (a macOS host to build), cargo-about,
# tar, shasum. Writes yamp-<version>-macos-aarch64.tar.gz and its .sha256 into the current
# directory. The binary is unsigned (see README: Gatekeeper quarantine).
set -euo pipefail

TARGET=aarch64-apple-darwin

die() { echo "error: $*" >&2; exit 1; }

[[ $# -ge 1 && $# -le 2 && -n $1 ]] || die "usage: $0 <version> [binary]"
version=$1
root=$(cd "$(dirname "$0")/.." && pwd)
out=$PWD

if [[ $# -eq 2 ]]; then
    bin=$2
else
    cargo build --manifest-path "$root/Cargo.toml" --release --locked --package yamp \
        --target "$TARGET"
    target_dir=$(cargo metadata --manifest-path "$root/Cargo.toml" --format-version 1 \
        --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
    bin="$target_dir/$TARGET/release/yamp"
fi
[[ -f $bin ]] || die "no such binary: $bin"

name="yamp-$version"
asset="$name-macos-aarch64.tar.gz"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/$name"
install -m755 "$bin" "$stage/$name/yamp"
install -m644 "$root/README.md" "$root/LICENSE" "$stage/$name/"
(cd "$root" && cargo about generate --locked -o "$stage/$name/THIRD-PARTY-LICENSES.txt" \
    contrib/about.hbs)
# Root-owned entries: bsdtar (macOS) and GNU tar spell it differently.
if tar --version 2>/dev/null | grep -q bsdtar; then
    owner=(--uid 0 --gid 0)
else
    owner=(--owner=0 --group=0)
fi
tar -C "$stage" "${owner[@]}" -czf "$out/$asset" "$name"
(cd "$out" && shasum -a 256 "$asset" >"$asset.sha256")
echo "wrote $out/$asset and $asset.sha256"
