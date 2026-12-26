#!/usr/bin/env bash
set -euo pipefail

cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."
project_dir=$PWD
if [[ $(dpkg --print-architecture) != amd64 ]]; then
    printf 'The Debian package targets amd64.\n' >&2
    exit 1
fi

package_id=$(cargo pkgid --locked)
package_ref=${package_id##*#}
version=${package_ref##*@}-1
app_id=local.refiled.Refiled
target=x86_64-unknown-linux-gnu
target_dir="$project_dir/target/debian"
destination="$project_dir/dist/debian"
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
package="$stage/debian/refiled"
mkdir -p "$destination" "$package/DEBIAN"

export CARGO_ENCODED_RUSTFLAGS=$'-C\x1ftarget-cpu=x86-64'
if [[ ${1:-} == --test ]]; then
    cargo test --locked --release --target "$target" --target-dir "$target_dir"
fi
cargo build --locked --release --target "$target" --target-dir "$target_dir"
binary="$target_dir/$target/release/refiled"

install -Dm755 "$binary" "$package/usr/bin/refiled"
strip --strip-unneeded "$package/usr/bin/refiled"
install -Dm644 "data/$app_id.desktop" "$package/usr/share/applications/$app_id.desktop"
install -Dm644 "data/$app_id.png" "$package/usr/share/icons/hicolor/256x256/apps/$app_id.png"
install -Dm644 LICENSE "$package/usr/share/doc/refiled/copyright"
install -Dm644 data/material-symbols/LICENSE "$package/usr/share/doc/refiled/Material-Symbols"

cp packaging/debian/control.in "$stage/debian/control"
depends=$(cd -- "$stage" && dpkg-shlibdeps -O -edebian/refiled/usr/bin/refiled)
if [[ $depends != shlibs:Depends=?* ]]; then
    printf 'Could not determine the Debian shared-library dependencies.\n' >&2
    exit 1
fi

installed_size=$(du -sk "$package/usr" | cut -f1)
sed -e '/^Source:/,/^$/d' \
    -e "/^Package: /a Version: $version" \
    -e 's/^Architecture: any$/Architecture: amd64/' \
    -e "/^Architecture: amd64/a Installed-Size: $installed_size" \
    -e "s|@SHLIBS@|${depends#shlibs:Depends=}|" \
    packaging/debian/control.in > "$package/DEBIAN/control"
(
    cd -- "$package"
    find usr -type f -print0 | sort -z | xargs -0 md5sum > DEBIAN/md5sums
)

filename="refiled_${version}_amd64.deb"
dpkg-deb --root-owner-group --build "$package" "$stage/$filename"
install -m644 "$stage/$filename" "$destination/$filename"
printf '\nPacked %s\n' "$destination/$filename"
