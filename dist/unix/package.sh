#!/usr/bin/env bash
# Usage: package.sh BINARY PLATFORM TESTED_SHA OUTPUT_DIRECTORY
set -euo pipefail
if [ "$#" -ne 4 ]; then
  echo "usage: $0 BINARY {linux-x86_64|macos-x86_64|macos-aarch64} TESTED_SHA OUTPUT_DIRECTORY" >&2
  exit 2
fi
binary=$1 platform=$2 revision=$3 output=$4
root=$(cd "$(dirname "$0")/../.." && pwd)
case "$revision" in *[!0-9a-f]*|'') echo 'invalid tested SHA' >&2; exit 2;; esac
[ "${#revision}" -eq 40 ] || { echo 'invalid tested SHA' >&2; exit 2; }
case "$platform" in
  linux-x86_64|macos-x86_64|macos-aarch64) ;;
  *) echo 'invalid platform' >&2; exit 2;;
esac
description=$(file -b "$binary")
case "$platform:$description" in
  linux-x86_64:*ELF*64-bit*x86-64*|macos-x86_64:*Mach-O*64-bit*x86_64*|macos-aarch64:*Mach-O*64-bit*arm64*) ;;
  *) echo "binary architecture does not match $platform: $description" >&2; exit 1;;
esac
name="asciimural-$platform-$revision"
mkdir -p "$output"
output=$(cd "$output" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/$name"
cp "$binary" "$tmp/$name/asciimural"
chmod 755 "$tmp/$name/asciimural"
cp "$root/LICENSE" "$root/assets/fonts/Inter-OFL.txt" "$root/assets/fonts/JetBrainsMono-OFL.txt" "$tmp/$name/"
printf '%s\n' "$revision" > "$tmp/$name/REVISION"
tar -czf "$output/$name.tar.gz" -C "$tmp" "$name"
(cd "$output" && shasum -a 256 "$name.tar.gz" > SHA256SUMS)
