#!/usr/bin/env bash
# The bundle `imkr wabe install` downloads, for the Wabe that wabe.pin names:
#
#   wabe-bundle.sh pack WABE_CHECKOUT OUT_DIR   from a built checkout, if it is what the pin says
#   wabe-bundle.sh check                        the published one is there and is what the pin says
#   wabe-bundle.sh get KEY                      one value of wabe.pin
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
SYSTEM=x86_64-linux

die() { echo "$1" >&2; exit 1; }

get() {
    local value
    value=$(sed -n "s/^$1 = \"\(.*\)\"$/\1/p" "$root/wabe.pin")
    [[ -n $value ]] || die "no $1 in wabe.pin"
    echo "$value"
}

version=$(get version)
name=imkr-wabe-$version-$SYSTEM.tar.gz
url=https://github.com/bastianhenneberg/imkr/releases/download/wabe-v$version/$name

# as_pinned DIR: whether DIR holds the program and the install.sh of the pin.
# --strict: a sum sha256sum cannot read is otherwise skipped, and its file
# passes unchecked.
as_pinned() {
    local wabe install_sh
    wabe=$(get wabe) || return 1
    install_sh=$(get install_sh) || return 1
    (cd "$1" && printf '%s  wabe\n%s  install.sh\n' "$wabe" "$install_sh" | sha256sum --strict -c -)
}

stage=$(mktemp -d)
trap 'rm -rf "${stage:?}"' EXIT

pack() {
    local checkout=$1 out=$2 commit
    commit=$(git -C "$checkout" rev-parse HEAD)
    [[ $commit == "$(get commit)" ]] || die "the checkout is $commit, wabe.pin names $(get commit)"
    local built=$checkout/dist/wabe-$(git -C "$checkout" rev-parse --short=12 HEAD).tar.zst
    [[ -f $built ]] || die "no $built: run deploy/build-release.sh wabe there first"
    tar --zstd -xf "$built" -C "$stage" --strip-components=1
    cp "$checkout/packaging/install.sh" "$checkout/LICENSE-MIT" "$checkout/LICENSE-APACHE" "$stage/"
    as_pinned "$stage" || die "this build is not the Wabe wabe.pin names; nothing packed"
    (cd "$stage" && sha256sum wabe >wabe.sha256)
    mkdir -p "$out"
    # The same bytes for the same commit: names in order, owner and time fixed.
    tar -C "$stage" --sort=name --owner=0 --group=0 --numeric-owner \
        --mtime="@$(git -C "$checkout" log -1 --format=%ct)" \
        -c LICENSE-APACHE LICENSE-MIT REVISION install.sh wabe wabe.sha256 | gzip -9n >"$out/$name"
    (cd "$out" && sha256sum "$name" >"$name.sha256" && cat "$name.sha256")
}

check() {
    curl --proto =https -fsSL --retry 3 "$url" -o "$stage/$name" ||
        die "no bundle of the Wabe $version at $url: publish it first (tag wabe-v$version, see wabe.yml)"
    local file
    for file in wabe install.sh; do
        tar -xzOf "$stage/$name" "$file" >"$stage/$file" || die "no $file in $name"
    done
    as_pinned "$stage" || die "$url is not the Wabe wabe.pin names"
}

case ${1:-} in
pack) [[ $# == 3 ]] || die "usage: $0 pack WABE_CHECKOUT OUT_DIR"; pack "$2" "$3" ;;
check) check ;;
get) get "${2:?name a key of wabe.pin}" ;;
*) die "usage: $0 pack WABE_CHECKOUT OUT_DIR | check | get KEY" ;;
esac
