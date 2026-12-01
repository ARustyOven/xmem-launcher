# Releasing xmem Launcher

Stable releases use tags of the form `vX.Y.Z`. Push a stable tag after its commit is on the release branch; the
workflow builds and publishes the AppImage automatically. Its asset is
`xmem-launcher-X.Y.Z-x86_64.AppImage`, accompanied by `SHA256SUMS` and, when signing is configured,
`SHA256SUMS.sig`.

Nightlies are created by the scheduled workflow from the default branch when `launcher/` has changed since the last
nightly tag. Their tags have the form `nightly-<commit-count>-<8-hex-sha>`. The release assets use the same package
version-based AppImage name and checksum/signature names.

## Release signing

Create a P-256 key pair on a trusted machine and keep the private key offline:

```sh
umask 077
openssl ecparam -name prime256v1 -genkey -noout -out release-private.pem
openssl ec -in release-private.pem -pubout -out release-public.pem
```

Store the complete PEM contents of `release-private.pem` in the repository Actions secret named
`RELEASE_SIGNING_KEY`. The workflow signs the exact bytes of `SHA256SUMS` with ECDSA/SHA-256 and publishes the
base64-encoded DER signature as `SHA256SUMS.sig`. If the secret is absent, the release is published unsigned.

Add the public key to `launcher/assets/keys/release_keys.json` using task 3A's format, for example:

```json
{"id": "release-2026", "public_key_pem": "-----BEGIN PUBLIC KEY-----\n...\n-----END PUBLIC KEY-----\n"}
```

Match the exact schema and serialization format defined by task 3A before committing the key. The key ID should be
unique. Keep the public key PEM corresponding to the Actions private key.

Maintainers can verify a downloaded release with:

```sh
launcher/packaging/verify.sh release-public.pem SHA256SUMS
sha256sum --check SHA256SUMS
```

## Runtime requirements and compatibility

The AppImage does not bundle GPU drivers, Mesa, Vulkan, Proton, or any emulator build products. The host must provide
fontconfig, FreeType, libxkbcommon, and the display stack used by the session: Wayland or X11 (including the matching
X11/XCB libraries). The controller integration also uses libudev. A working graphics driver and Vulkan stack are
provided by the host. The launcher builds VIctory-xmem's dependencies separately when the player uses it.

The release workflow builds on Ubuntu 22.04, whose glibc 2.35 provides an older build baseline than current Ubuntu
and Arch-family systems. The AppImage does not include glibc; hosts need glibc 2.35 or newer. Runtime GUI libraries
remain host dependencies.

## Workflow permissions and owner setup

Pull request and push checks run without release secrets and need only repository read access. The release job has
`contents: write` so GitHub Actions can create releases from the stable or nightly tag. Configure
`RELEASE_SIGNING_KEY` as an Actions secret to enable signed releases. No token beyond the workflow's scoped
`GITHUB_TOKEN` is required.
