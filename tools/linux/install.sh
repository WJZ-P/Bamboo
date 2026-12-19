#!/usr/bin/env bash
# Install only the two programs from the unpacked, verified archive.
set -euo pipefail
prefix=${HOME:+$HOME/.local}
replace=no
usage() {
  echo 'Usage: bash install.sh [--prefix DIRECTORY] [--replace]'
  echo 'Default: $HOME/.local/bin. Existing different binaries require --replace.'
}
while (($#)); do
  case $1 in
    --prefix) [[ $# -ge 2 && -n $2 && $2 != -* ]] || { usage >&2; exit 2; }
      prefix=$2; shift 2 ;;
    --replace) replace=yes; shift ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; exit 2 ;;
  esac
done

if [[ -z $prefix ]]; then
  echo 'HOME is unset. Choose the destination with --prefix DIRECTORY.' >&2
  exit 2
fi
if [[ $(uname -s) != Linux || $(uname -m) != x86_64 ]]; then
  echo 'This package is for x86_64 Linux.' >&2
  exit 1
fi
source_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/bin" && pwd -P)
dest=$prefix/bin
programs=(bamboo bamboo-panel)

# Check both destinations before replacing either program. Never follow a
# destination symlink or copy a new binary directly over a running process.
for name in "${programs[@]}"; do
  file=$dest/$name
  if [[ ! -f $source_dir/$name || ! -s $source_dir/$name ]]; then
    echo "Missing program in package: $name" >&2
    exit 1
  fi
  if [[ -L $file || ( -e $file && ! -f $file ) ]]; then
    echo "Refusing to overwrite non-regular file: $file" >&2
    exit 1
  fi
  if [[ -e $file && $replace != yes ]] && ! cmp -s "$file" "$source_dir/$name"; then
    echo "Already installed: $file. Stop your server and rerun with --replace to upgrade." >&2
    exit 1
  fi
done

mkdir -p -- "$dest"
stage=$(mktemp -d "$dest/.bamboo-install.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
for name in "${programs[@]}"; do
  install -m 0755 -- "$source_dir/$name" "$stage/$name"
done
for name in "${programs[@]}"; do
  mv -fT -- "$stage/$name" "$dest/$name"
done
printf 'Installed in %s\n' "$dest"
printf 'Terminal:  %q --server-dir "$HOME/bamboo-server"\n' "$dest/bamboo"
printf 'Web panel: set BAMBOO_PANEL_TOKEN first, then run %q --server-dir "$HOME/bamboo-server"\n' "$dest/bamboo-panel"
printf 'Choose one. The panel listens on http://127.0.0.1:8765/ by default.\n'
