#!/usr/bin/env bash
# Package already-built binaries. Never copy the server directory or Cargo target tree.
set -euo pipefail
umask 022

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd -P)
bin=${BAMBOO_BIN_DIR:-"$root/target/dist"}
out=${BAMBOO_OUT_DIR:-"$root/target/linux"}
name=bamboo-linux-x86_64
archive=$name.tar.gz

for program in bamboo bamboo-panel; do
  if [[ ! -f "$bin/$program" || ! -s "$bin/$program" ]]; then
    printf 'Missing binary: %s\n' "$bin/$program" >&2
    exit 1
  fi
  if ! LC_ALL=C readelf -h "$bin/$program" | grep -E 'Machine:.*X86-64' >/dev/null; then
    printf 'Expected x86_64 Linux ELF: %s\n' "$program" >&2
    exit 1
  fi
  glibc=$(LC_ALL=C readelf --version-info "$bin/$program" | grep -oE 'GLIBC_[0-9.]+' | sort -Vu | tail -1)
  if [[ $(printf '%s\n' "$glibc" GLIBC_2.35 | sort -V | tail -1) != GLIBC_2.35 ]]; then
    printf '%s needs %s; build on Ubuntu 22.04 for glibc 2.35 compatibility.\n' "$program" "$glibc" >&2
    exit 1
  fi
done
commit=$(git -C "$root" rev-parse --verify 'HEAD^{commit}')
timestamp=$(git -C "$root" show -s --format=%ct "$commit")
repository=${GITHUB_REPOSITORY:-WJZ-P/Bamboo}

mkdir -p -- "$out"
out=$(cd -- "$out" && pwd -P)
work=$(mktemp -d "$out/.bamboo-package.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
stage=$work/$name
mkdir -p "$stage/bin" "$stage/licenses"
printf 'Bamboo portable server root\n' > "$stage/bamboo.portable"
install -m 0755 -- "$bin/bamboo" "$bin/bamboo-panel" "$stage/bin/"
install -m 0755 -- "$root/tools/linux/install.sh" "$stage/"
install -m 0644 -- "$root/tools/linux/README.md" "$root/LICENSE" "$stage/"
install -m 0644 -- "$root"/apps/desktop/src/assets/fonts/licenses/* "$stage/licenses/"
printf 'Commit: %s\nSource: https://github.com/%s/archive/%s.tar.gz\nTarget: x86_64-unknown-linux-gnu\n' \
  "$commit" "$repository" "$commit" > "$stage/SOURCE"
if [[ -n $(git -C "$root" status --porcelain -- Cargo.toml Cargo.lock crates apps/desktop 'plugins/bamboo-*' plugins/wasm-host tools/linux) ]]; then
  printf 'Local development build with changes on top of the commit above.\n' >> "$stage/SOURCE"
fi

# Deliberately opt-in, and never bundle arbitrary local or community ZIPs.
if [[ -n ${BAMBOO_PLUGIN_DIR:-} ]]; then
  mkdir "$stage/optional-plugins"
  for id in bamboo_lands bamboo_essentials bamboo_welcome bamboo_menus wasm_host; do
    install -m 0644 -- "$BAMBOO_PLUGIN_DIR/$id.zip" "$stage/optional-plugins/"
  done
fi

# Stable metadata and a checksum containing only the filename, usable after download.
(
  cd "$work"
  tar --sort=name --mtime="@$timestamp" --owner=0 --group=0 --numeric-owner -cf - "$name" | gzip -n > "$archive"
  sha256sum "$archive" > "$archive.sha256"
)
mv -fT -- "$work/$archive" "$out/$archive"
mv -fT -- "$work/$archive.sha256" "$out/$archive.sha256"
printf 'Created %s and %s\n' "$out/$archive" "$out/$archive.sha256"
