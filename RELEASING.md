# Releasing xmem Launcher

Two workflows run in GitHub Actions:

- **CI** (`.github/workflows/ci.yml`) runs `cargo fmt --check`, Clippy, the tests and the translation check on every
  pull request and every push to `main`.
- **Release** (`.github/workflows/release.yml`) builds the AppImage, creates the tag and publishes the GitHub
  Release. It runs the tests again first, in the release profile, so the AppImage build reuses that compile.

Both cache the cargo registry and `target/` with `actions/cache`. A release run only restores: CI's `release-build`
job saves the release-profile cache on `main`, because a tag's own cache is invisible to the next tag. A release
right after a push to `main` is quickest once that job has finished.

## Stable releases

1. Bump `version` in `Cargo.toml` (and `Cargo.lock`, via `cargo check`), commit, and merge to `main`.
2. Either push the tag yourself (`git tag v0.2.0 && git push origin v0.2.0`; it must match `Cargo.toml`), or open
   **Actions → Release → Run workflow**, pick `stable`, and the workflow creates `v<version>` on the selected commit.
   It refuses a version that is already tagged.

The release's asset is `xmem-launcher-vX.Y.Z-x86_64.AppImage` (the tag is in the name: the updater looks for it),
with `SHA256SUMS` and, when signing is configured, `SHA256SUMS.sig`. Stable releases are marked Latest.

## Nightlies

Every day at 05:17 UTC the Release workflow builds `main` if it changed since the last nightly tag; **Run workflow**
with `nightly` builds one on demand. Tags have the form `nightly-<commit-count>-<8-hex-sha>` and the AppImage is
`xmem-launcher-nightly-<count>-<sha8>-x86_64.AppImage`. The build bakes the count in (`XMEM_LAUNCHER_NIGHTLY`) so a
nightly offers only later nightlies. Nightlies are never marked Latest, and are not GitHub prereleases because the
updater skips prereleases.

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

The current key's private half is in 1Password (Private vault, "xmem Launcher release signing key (P-256)"); v0.1.1
is the first release signed with it, so v0.1.0 installs must be updated by hand once.

Add the public key to `assets/keys/release_keys.json`. The file is a list of base64-encoded DER
(SubjectPublicKeyInfo) P-256 public keys; the updater accepts a release signed by any of them:

```sh
openssl ec -in release-private.pem -pubout -outform DER | base64 -w0
```

```json
{"keys": ["MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE..."]}
```

Until the file holds a key, launchers report new releases but refuse to install them. To rotate, add the new key,
release, then remove the old one in a later release.

Maintainers can verify a downloaded release with:

```sh
packaging/verify.sh release-public.pem SHA256SUMS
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
