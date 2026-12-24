#!/usr/bin/env bash
set -euo pipefail
shopt -s nullglob

cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."
: "${GITHUB_REPOSITORY:?}" "${GH_TOKEN:?}" "${REFILED_PACMAN_SIGNING_KEY:?}"
public_key="$PWD/packaging/arch/refiled-pacman.asc"
work=$(mktemp -d)
export GNUPGHOME="$work/gnupg"
trap 'gpgconf --kill all; find "$work" -depth -delete' EXIT
install -d -m700 "$GNUPGHOME"
mkdir "$work/assets"
site="$work/site"

tag=$(gh release view --repo "$GITHUB_REPOSITORY" --json tagName --jq .tagName)
gh release download "$tag" --repo "$GITHUB_REPOSITORY" --dir "$work/assets" \
    --pattern 'refiled-bin-*-x86_64.pkg.tar.zst' --pattern SHA256SUMS
packages=("$work/assets/"refiled-bin-*-x86_64.pkg.tar.zst)
if (( ${#packages[@]} != 1 )); then
    printf 'Expected one Arch package for %s.\n' "$tag" >&2
    exit 1
fi
package=${packages[0]}
(
    cd "$work/assets"
    awk -v package="${package##*/}" '$2 == package' SHA256SUMS | sha256sum --check
)
read -r name version <<< "$(pacman -Qp -- "$package")"
if [[ $name != refiled-bin || $version != "${tag#v}-"* ]]; then
    printf 'The Arch package identity does not match release %s.\n' "$tag" >&2
    exit 1
fi

git init -q --initial-branch=pacman "$site"
git -C "$site" remote add origin "https://github.com/$GITHUB_REPOSITORY.git"
if git -C "$site" ls-remote --exit-code --branches origin refs/heads/pacman >/dev/null; then
    git -C "$site" fetch --no-tags origin refs/heads/pacman
    git -C "$site" switch -C pacman FETCH_HEAD
elif [[ $? != 2 ]]; then
    printf 'Could not read the Pacman branch from GitHub.\n' >&2
    exit 1
fi

repo="$site/x86_64"
mkdir -p "$repo"
if [[ -f $repo/.version ]]; then
    current=$(<"$repo/.version")
    order=$(vercmp "$version" "$current")
    if (( order < 0 )); then
        printf 'Pacman already serves a newer release (%s).\n' "$current"
        exit 0
    fi
    if (( order == 0 )); then
        if cmp -s -- "$package" "$repo/${package##*/}"; then
            printf 'Pacman already serves %s.\n' "$version"
            exit 0
        fi
        printf 'The bytes of published package %s changed. Publish a new version.\n' "$version" >&2
        exit 1
    fi
fi

fingerprint=$(gpg --batch --with-colons --show-keys "$public_key" | awk -F: '$1 == "fpr" {print $10}')
printf '%s\n' "$REFILED_PACMAN_SIGNING_KEY" | gpg --batch --import
unset REFILED_PACMAN_SIGNING_KEY
gpg --batch --local-user "$fingerprint" --detach-sign "$package"
repo-add --sign --key "$fingerprint" "$work/refiled.db.tar.gz" "$package"

# Serve regular files because GitHub's raw endpoint does not follow Git symlinks.
for index in refiled.db refiled.files; do
    install -m644 "$work/$index" "$work/$index.sig" "$repo/"
done
install -m644 "$package" "$package.sig" "$repo/"
printf '%s\n' "$version" > "$repo/.version"

git -C "$site" add -- x86_64
git -C "$site" -c user.name='github-actions[bot]' \
    -c user.email='41898282+github-actions[bot]@users.noreply.github.com' \
    commit -m "Publish refiled-bin $version"
git -C "$site" -c credential.helper= -c 'credential.helper=!gh auth git-credential' \
    push origin HEAD:refs/heads/pacman
