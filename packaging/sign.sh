#!/usr/bin/env bash
# Sign the exact SHA256SUMS bytes using an ECDSA P-256 private key.
set -euo pipefail
if (($# != 1)); then echo "usage: sign.sh SHA256SUMS" >&2; exit 2; fi
sums=$1
if [[ -z ${RELEASE_SIGNING_KEY:-} ]]; then
    rm -f -- "${sums}.sig"
    echo "Release is unsigned (RELEASE_SIGNING_KEY is not set)."
    exit 0
fi
[[ -f $sums ]] || { echo "checksums file not found: $sums" >&2; exit 1; }
tmp=$(mktemp -d "${TMPDIR:-/tmp}/xmem-sign.XXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
chmod 700 "$tmp"
key="$tmp/release-key.pem"
printf '%s\n' "$RELEASE_SIGNING_KEY" > "$key"
chmod 600 "$key"
openssl ec -in "$key" -noout -check >/dev/null
curve=$(openssl pkey -in "$key" -text -noout 2>/dev/null | sed -n 's/^ASN1 OID: //p')
[[ $curve == prime256v1 ]] || { echo "RELEASE_SIGNING_KEY must be an EC P-256 key" >&2; exit 1; }
openssl dgst -sha256 -sign "$key" "$sums" | openssl base64 -A > "${sums}.sig"
echo "Signed $(basename "$sums") to $(basename "${sums}.sig")."
