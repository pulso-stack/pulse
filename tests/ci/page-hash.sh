#!/usr/bin/env bash
# The page embedded in the binary must be index.html, byte for byte (plan 6.2, job `policy`).
# Prints the SHA-256 that `pulso-headless --print-page-hash` reports, compares it with the
# SHA-256 of index.html in this checkout, and writes it as the step output named $HASH_KEY
# so that the `page-hash` job can compare the value across operating systems.
set -euo pipefail

key="${HASH_KEY:?HASH_KEY is required}"

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d' ' -f1
  else
    shasum -a 256 "$1" | cut -d' ' -f1
  fi
}

out="$(cargo run --locked --quiet -p pulso-cli -- --print-page-hash)"
embedded="$(printf '%s\n' "$out" | grep -Eo '[0-9A-Fa-f]{64}' | head -n 1 | tr 'A-F' 'a-f' || true)"
if [ -z "$embedded" ]; then
  echo "::error title=Page hash::pulso-headless --print-page-hash did not print a SHA-256."
  printf '%s\n' "$out"
  exit 1
fi

on_disk="$(sha256_of index.html | tr 'A-F' 'a-f' | tr -d '\\')"
echo "embedded page: $embedded"
echo "index.html:    $on_disk"
if [ "$embedded" != "$on_disk" ]; then
  echo "::error title=Page hash::The embedded page differs from index.html in this checkout."
  exit 1
fi

echo "$key=$embedded" >> "${GITHUB_OUTPUT:-/dev/stdout}"
