#!/usr/bin/env bash
# Verify SHA256SUMS.sig against a maintainer-provided public key PEM.
set -euo pipefail
if (($# < 2 || $# > 3)); then
    echo "usage: verify.sh PUBLIC_KEY_PEM SHA256SUMS [SIGNATURE]" >&2
    exit 2
fi
public_key=$1
sums=$2
signature=${3:-"${sums}.sig"}
for file in "$public_key" "$sums" "$signature"; do
    [[ -f $file ]] || { echo "file not found: $file" >&2; exit 1; }
done
tmp=$(mktemp -d "${TMPDIR:-/tmp}/xmem-verify.XXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
openssl base64 -d -A -in "$signature" -out "$tmp/signature.der"
openssl dgst -sha256 -verify "$public_key" -signature "$tmp/signature.der" "$sums"
