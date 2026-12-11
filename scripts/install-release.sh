#!/bin/bash
# Install a private GitHub release through the local Homebrew tap.
set -euo pipefail
repo=OlofMoriya/murmur
tap=olofmoriya/murmur-local
if [[ $# -gt 1 || ( $# -eq 1 && ! "$1" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ) ]]; then
  echo "Usage: $0 [vVERSION]" >&2
  exit 2
fi
for tool in brew gh; do command -v "$tool" >/dev/null || { echo "Missing $tool" >&2; exit 1; }; done
gh auth status --hostname github.com >/dev/null
cd "$(dirname "$0")/.."
tag=${1:-$(gh api "repos/$repo/releases?per_page=30" --jq '[.[] | select(.draft | not) | select(.tag_name | test("^v[0-9]+\\.[0-9]+\\.[0-9]+$")) | select(any(.assets[]; .name == "SHA256SUMS")) | select(.tag_name as $tag | any(.assets[]; .name == ("Murmur-" + ($tag | ltrimstr("v")) + "-macos-universal.zip"))) | .tag_name] | first // empty')}
if [[ ! "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo 'No downloadable Murmur release found.' >&2
  exit 1
fi
version=${tag#v}
asset="Murmur-$version-macos-universal.zip"
cache="${XDG_CACHE_HOME:-$HOME/Library/Caches}/murmur-releases/$tag"
mkdir -p "$cache"
stage=$(mktemp -d "$cache/.download.XXXXXXXX")
staged_cask=
trap 'rm -rf -- "$stage"; if [[ -n "$staged_cask" ]]; then rm -f -- "$staged_cask"; fi' EXIT
gh release download "$tag" --repo "$repo" --pattern "$asset" --pattern SHA256SUMS --dir "$stage"
expected=$(awk -v asset="$asset" '$2 == asset || $2 == "*" asset { print $1 }' "$stage/SHA256SUMS")
actual=$(shasum -a 256 "$stage/$asset" | awk '{print $1}')
if [[ ! "$expected" =~ ^[0-9a-f]{64}$ || "$expected" != "$actual" ]]; then
  echo "Checksum verification failed: $asset" >&2
  exit 1
fi
mv -f "$stage/$asset" "$cache/$asset"
if ! brew tap | grep -Fxq "$tap"; then brew tap-new --no-git "$tap"; fi
casks="$(brew --repository "$tap")/Casks"
mkdir -p "$casks"
url=$(perl -e '$p=$ARGV[0]; $p =~ s/([^A-Za-z0-9_.~\/-])/sprintf("%%%02X",ord($1))/ge; print "file://$p"' "$cache/$asset")
staged_cask=$(mktemp "$casks/.murmur.XXXXXXXX")
scripts/cask.sh "$cache/$asset" "$url" > "$staged_cask"
mv -f "$staged_cask" "$casks/murmur.rb"
if brew command trust >/dev/null 2>&1; then brew trust --cask "$tap/murmur"; fi
installed=$(brew list --cask --versions murmur 2>/dev/null || true)
case "$installed" in
  "murmur $version") echo "Murmur $version is already installed." ;;
  '') brew install --cask "$tap/murmur" ;;
  *) brew upgrade --cask "$tap/murmur" ;;
esac
brew list --cask --versions murmur
