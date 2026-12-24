#!/usr/bin/env bash
set -euo pipefail

readonly project=https://raw.githubusercontent.com/gooseDes/refiled
readonly server="$project/pacman/x86_64"
readonly fingerprint=B60367551EFE24C987A4FB0EAF8B32D31671EC49

if (( EUID != 0 )) || [[ $(uname -m) != x86_64 ]] || ! command -v pacman-conf >/dev/null; then
    printf 'Run this script with sudo on an x86-64 system that uses Pacman.\n' >&2
    exit 1
fi

config=$(readlink -f /etc/pacman.conf)
repositories=$(pacman-conf --config "$config" --repo-list)
configured=false
if grep -Fxq refiled <<< "$repositories"; then
    configured=true
    configured_server=$(pacman-conf --config "$config" --repo refiled Server)
    signature_policy=$(pacman-conf --config "$config" --repo refiled SigLevel)
    if [[ $configured_server != "$server" || $signature_policy != $'PackageRequired\nPackageTrustedOnly\nDatabaseRequired\nDatabaseTrustedOnly' ]]; then
        printf 'A different [refiled] repository is already configured. Remove that entry before running this script.\n' >&2
        exit 1
    fi
fi

work=$(mktemp -d)
candidate=
cleanup() {
    gpgconf --homedir "$work/gnupg" --kill all
    if [[ -n $candidate && -f $candidate ]]; then
        rm -- "$candidate"
    fi
    find "$work" -depth -delete
}
trap cleanup EXIT
install -d -m700 "$work/gnupg"
cp --preserve=mode,ownership "$config" "$work/pacman.conf"

# Verify the live catalog with the pinned key before updating system trust.
curl --fail --silent --show-error --location --output "$work/key.asc" "$project/main/packaging/arch/refiled-pacman.asc"
curl --fail --silent --show-error --location --output "$work/refiled.db" "$server/refiled.db"
curl --fail --silent --show-error --location --output "$work/refiled.db.sig" "$server/refiled.db.sig"
gpg=(gpg --batch --homedir "$work/gnupg")
key_fingerprint=$("${gpg[@]}" --with-colons --show-keys "$work/key.asc" |
    awk -F: '$1 == "pub" { primary = 1 } $1 == "fpr" && primary { print $10; primary = 0 }')
if [[ $key_fingerprint != "$fingerprint" ]]; then
    printf 'The repository signing key does not match the pinned fingerprint.\n' >&2
    exit 1
fi
"${gpg[@]}" --import "$work/key.asc"
"${gpg[@]}" --verify "$work/refiled.db.sig" "$work/refiled.db"

pacman-key --config "$config" --init
pacman-key --config "$config" --add "$work/key.asc"
pacman-key --config "$config" --lsign-key "$fingerprint"

if [[ $configured == false ]]; then
    candidate=$(mktemp "$(dirname "$config")/.pacman.conf.refiled.XXXXXX")
    cp --preserve=mode,ownership "$work/pacman.conf" "$candidate"
    printf '\n[refiled]\nSigLevel = Required TrustedOnly\nServer = %s\n' "$server" >> "$candidate"
    pacman-conf --config "$candidate" --repo refiled Server >/dev/null
    if ! cmp -s -- "$work/pacman.conf" "$config"; then
        printf 'Pacman configuration changed during setup. Run the script again.\n' >&2
        exit 1
    fi
    mv -- "$candidate" "$config"
fi
printf '\nRefiled repository is configured. Install or upgrade with: sudo pacman -Syu refiled-bin\n'
