#!/usr/bin/env bash
# Build the Linux release archive of yamp (spec 037).
#
# Usage: contrib/linux-release.sh <version>        build, check and package
#        contrib/linux-release.sh --check <binary>  only run the dependency check
#
# Needs: zig, cargo-zigbuild, cargo-about, ALSA headers (libasound2-dev / alsa-lib),
# pkg-config, binutils (readelf, objdump). Writes yamp-<version>-linux-x86_64.tar.gz and
# its .sha256 into the current directory.
#
# Optional environment, for custom builds that embed providers (spec 044):
#   YAMP_MANIFEST  Cargo.toml to build and list licenses from (default: this repo's)
#   YAMP_PACKAGE   package whose `yamp` binary is packaged (default: yamp)
#   YAMP_ARCHIVE   archive name prefix: <prefix>-<version>-linux-x86_64 (default: yamp)
# README.md, LICENSE, yamp.service and the license template always come from this repo.
set -euo pipefail

TARGET=x86_64-unknown-linux-gnu
GLIBC_MAX=2.28
ALLOWED_LIBS="libasound.so.2 libc.so.6 libm.so.6 libgcc_s.so.1 ld-linux-x86-64.so.2
libpthread.so.0 libdl.so.2 librt.so.1"

die() { echo "error: $*" >&2; exit 1; }

check_binary() {
    local bin=$1 ok=1 lib max
    [[ -f $bin ]] || die "no such binary: $bin"

    echo "shared libraries needed by $bin:"
    while read -r lib; do
        if grep -qxF "$lib" <<<"${ALLOWED_LIBS// /$'\n'}"; then
            echo "  $lib"
        else
            echo "  $lib  <- not allowed" >&2
            ok=0
        fi
    done < <(readelf -d "$bin" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p')

    max=$(objdump -T "$bin" | grep -o 'GLIBC_[0-9][0-9.]*' | sed 's/GLIBC_//' | sort -uV | tail -n1)
    echo "highest glibc symbol version: ${max:-none} (max allowed $GLIBC_MAX)"
    if [[ -n $max && $(printf '%s\n%s\n' "$max" "$GLIBC_MAX" | sort -V | tail -n1) != "$GLIBC_MAX" ]]; then
        echo "  glibc $max is above $GLIBC_MAX" >&2
        ok=0
    fi

    ((ok)) || die "dependency check failed for $bin"
    echo "dependency check passed"
}

if [[ ${1:-} == --check ]]; then
    [[ $# -eq 2 ]] || die "usage: $0 --check <binary>"
    check_binary "$2"
    exit 0
fi

[[ $# -eq 1 && -n $1 ]] || die "usage: $0 <version>"
version=$1
root=$(cd "$(dirname "$0")/.." && pwd)
out=$PWD
manifest=${YAMP_MANIFEST:-$root/Cargo.toml}
package=${YAMP_PACKAGE:-yamp}
archive=${YAMP_ARCHIVE:-yamp}
[[ -f $manifest ]] || die "no such manifest: $manifest"
manifest=$(cd "$(dirname "$manifest")" && pwd)/$(basename "$manifest")

# The build host's libasound.so references glibc symbols newer than GLIBC_MAX. They are
# libasound's own needs, met by the user's libasound at run time, so don't let the
# linker reject them. Our own references stay pinned (checked below).
RUSTFLAGS="${RUSTFLAGS:-} -C link-arg=-Wl,--allow-shlib-undefined" \
cargo zigbuild --manifest-path "$manifest" --release --locked --package "$package" \
    --target "$TARGET.$GLIBC_MAX"

target_dir=$(cargo metadata --manifest-path "$manifest" --format-version 1 --no-deps \
    | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
bin="$target_dir/$TARGET/release/yamp"
check_binary "$bin"

name="$archive-$version"
asset="$name-linux-x86_64.tar.gz"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/$name"
install -m755 "$bin" "$stage/$name/yamp"
install -m644 "$root/README.md" "$root/LICENSE" "$root/contrib/yamp.service" "$stage/$name/"
cargo about generate --locked --manifest-path "$manifest" -c "$root/about.toml" \
    -o "$stage/$name/THIRD-PARTY-LICENSES.txt" "$root/contrib/about.hbs"
tar -C "$stage" --owner=0 --group=0 -czf "$out/$asset" "$name"
(cd "$out" && sha256sum "$asset" >"$asset.sha256")
echo "wrote $out/$asset and $asset.sha256"
