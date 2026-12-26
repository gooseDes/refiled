#!/usr/bin/env bash
set -euo pipefail

cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."
project_dir=$PWD
arch=$(uname -m)
if [[ $arch != x86_64 ]]; then
    printf 'The Arch binary package targets x86_64.\n' >&2
    exit 1
fi
if (( EUID == 0 )); then
    printf 'Run this script as an ordinary user so makepkg can package with fakeroot.\n' >&2
    exit 1
fi

package_id=$(cargo pkgid --locked)
package_ref=${package_id##*#}
version=${package_ref##*@}
app_id=local.refiled.Refiled
target=x86_64-unknown-linux-gnu
target_dir="$project_dir/target/arch"
destination="$project_dir/dist/arch"
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
mkdir -p "$destination" "$stage/out" "$stage/build"

# Compile project code for baseline x86-64 even on tuned Arch derivatives.
export CARGO_ENCODED_RUSTFLAGS=$'-C\x1ftarget-cpu=x86-64'
if [[ ${1:-} == --test ]]; then
    cargo test --locked --release --target "$target" --target-dir "$target_dir"
fi
cargo build --locked --release --target "$target" --target-dir "$target_dir"
binary="$target_dir/$target/release/refiled"
glibc=$(objdump -T "$binary" | awk 'match($0, /\(GLIBC_[0-9.]+\)/) {
    print substr($0, RSTART + 7, RLENGTH - 8)
}' | sort -V | tail -n 1)
if [[ -z $glibc ]]; then
    printf 'Could not determine the required glibc version.\n' >&2
    exit 1
fi

payload="$stage/payload"
install -Dm755 "$binary" "$payload/usr/bin/refiled"
install -Dm644 "data/$app_id.desktop" "$payload/usr/share/applications/$app_id.desktop"
install -Dm644 "data/$app_id.png" "$payload/usr/share/icons/hicolor/256x256/apps/$app_id.png"
install -Dm644 LICENSE "$payload/usr/share/licenses/refiled-bin/LICENSE"
install -Dm644 data/material-symbols/LICENSE "$payload/usr/share/licenses/refiled-bin/Material-Symbols"

archive="refiled-$version-$arch.tar.gz"
tar --owner=0 --group=0 --numeric-owner -C "$payload" -czf "$stage/$archive" usr
checksum=$(sha256sum "$stage/$archive")
sed -e "s/@VERSION@/$version/g" -e "s/@ARCH@/$arch/g" \
    -e "s/@GLIBC@/$glibc/g" -e "s/@SHA256@/${checksum%% *}/g" \
    packaging/arch/PKGBUILD.in >"$stage/PKGBUILD"

(
    cd -- "$stage"
    export PKGDEST="$stage/out" SRCDEST="$stage" BUILDDIR="$stage/build"
    makepkg --clean --nosign
    makepkg --printsrcinfo > .SRCINFO
)
install -m644 "$stage/PKGBUILD" "$stage/.SRCINFO" "$stage/$archive" "$stage/out/"*.pkg.tar.* "$destination/"
printf '\nPacked %s\n' "$destination/$(basename -- "$stage/out/"*.pkg.tar.*)"
