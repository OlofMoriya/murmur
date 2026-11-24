#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ $# -ne 2 || ! -f "$1" ]]; then echo "Usage: $0 /absolute/path/to/Murmur-VERSION-macos-ARCH.zip URL" >&2; exit 1; fi
if [[ ! $(basename "$1") =~ ^Murmur-([0-9]+\.[0-9]+\.[0-9]+)-macos-(arm64|x86_64|universal)\.zip$ ]]; then
  echo "Unexpected archive name" >&2; exit 1
fi
export PG_VERSION="${BASH_REMATCH[1]}"
arch="${BASH_REMATCH[2]}"
export PG_ARCH=""
case "$arch" in
  arm64) PG_ARCH="  depends_on arch: :arm64";;
  x86_64) PG_ARCH="  depends_on arch: :intel";;
esac
export PG_SHA256=$(shasum -a 256 "$1" | cut -d ' ' -f 1)
[[ "$PG_SHA256" =~ ^[0-9a-f]{64}$ ]] || exit 1
export PG_URL="$2"
if [[ ! "$PG_URL" =~ ^(https://|file:///) || "$PG_URL" =~ [\"\#\\[:space:]] ]]; then
  echo "Expected a quoted HTTPS or file URL; percent-encode spaces and special characters" >&2; exit 1
fi
perl -ne 'next if /\@ARCH\@/ && $ENV{PG_ARCH} eq q{}; s/\@(VERSION|ARCH|SHA256|URL)\@/$ENV{"PG_$1"}/ge; print' packaging/murmur.rb.in
