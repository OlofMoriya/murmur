#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ $# -gt 1 ]]; then echo "Usage: $0 [--universal]" >&2; exit 1; fi
zip=$(scripts/package.sh "$@")
tap=olofmoriya/murmur-local
if ! brew tap | grep -Fxq "$tap"; then brew tap-new --no-git "$tap"; fi
repo=$(brew --repository "$tap")
mkdir -p "$repo/Casks"
url=$(perl -e '$p=$ARGV[0]; $p =~ s/([^A-Za-z0-9_.~\/-])/sprintf("%%%02X",ord($1))/ge; print "file://$p"' "$zip")
cask=$(mktemp "$repo/Casks/.murmur.XXXXXXXX")
trap 'rm -f "$cask"' EXIT
scripts/cask.sh "$zip" "$url" > "$cask"
mv -f "$cask" "$repo/Casks/murmur.rb"
if brew list --cask murmur >/dev/null 2>&1; then
  echo "Cask updated. To replace the installed build: brew reinstall --cask $tap/murmur"
else
  brew install --cask "$tap/murmur"
fi
printf 'To test the locally built bundle: open "%s/dist/Murmur.app"\n' "$PWD"
