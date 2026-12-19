#!/usr/bin/env bash
# Isolated offline checks: initial install, repeat, replacement and failure handling.
set -euo pipefail
script=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)/install.sh
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
bundle="$work/test bundle"
prefix="$work/test prefix"
mkdir -p "$bundle/bin" "$prefix/world"
cp "$script" "$bundle/"
echo "test world" > "$prefix/world/level.dat"
for name in bamboo bamboo-panel; do
  echo "$name-1" > "$bundle/bin/$name"
done
run() { bash "$bundle/install.sh" --prefix "$prefix" "$@" >/dev/null; }
reject() {
  if run "$@" 2>/dev/null; then echo 'Installer unexpectedly succeeded' >&2; exit 1; fi
}
run
run
HOME="$work/home" bash "$bundle/install.sh" >/dev/null
test -x "$work/home/.local/bin/bamboo-panel"
if env -u HOME bash "$bundle/install.sh" >/dev/null 2>&1; then exit 1; fi
test -x "$prefix/bin/bamboo-panel"
echo "bamboo-panel-2" > "$bundle/bin/bamboo-panel"
reject
grep -qx 'bamboo-panel-1' "$prefix/bin/bamboo-panel"
run --replace
grep -qx 'bamboo-panel-2' "$prefix/bin/bamboo-panel"
reject --unknown
rm -- "$prefix/bin/bamboo-panel"
ln -s "$prefix/world/level.dat" "$prefix/bin/bamboo-panel"
echo "bamboo-2" > "$bundle/bin/bamboo"
reject --replace
grep -qx 'bamboo-1' "$prefix/bin/bamboo"
grep -qx 'test world' "$prefix/world/level.dat"
test -L "$prefix/bin/bamboo-panel"
rm -- "$bundle/bin/bamboo-panel" "$prefix/bin/bamboo-panel"
reject --replace
grep -qx 'bamboo-1' "$prefix/bin/bamboo"
echo 'Linux installation checks passed.'
