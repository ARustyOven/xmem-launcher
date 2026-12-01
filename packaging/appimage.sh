#!/usr/bin/env bash
# Build an xmem Launcher AppImage. Pins follow Longshot Launcher scripts/package.sh.
set -euo pipefail
SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
LAUNCHER_DIR=$(cd -- "$SCRIPT_DIR/.." && pwd)
OUT="$LAUNCHER_DIR/dist"
while (($#)); do
    case "$1" in
        --out)
            (($# >= 2)) || { echo "--out needs a directory" >&2; exit 2; }
            OUT=$2
            shift 2
            ;;
        *) echo "usage: appimage.sh [--out DIR]" >&2; exit 2 ;;
    esac
done
mkdir -p -- "$OUT"
OUT=$(cd -- "$OUT" && pwd)

# Pinned tools from Longshot Launcher's scripts/package.sh (GPL-3.0-or-later).
APPIMAGETOOL_URL='https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage'
APPIMAGETOOL_SHA256='ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0'
APPIMAGE_RUNTIME_URL='https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64'
APPIMAGE_RUNTIME_SHA256='2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d'

WORK=$(mktemp -d "${TMPDIR:-/tmp}/xmem-appimage.XXXXXX")
trap 'rm -rf -- "$WORK"' EXIT
TOOLS="$WORK/tools"
mkdir -p -- "$TOOLS"
fetch_pinned() {
    local dest=$1 url=$2 digest=$3
    curl --fail --location --silent --show-error --retry 5 "$url" --output "$dest"
    printf '%s  %s\n' "$digest" "$dest" | sha256sum --check --status || {
        echo "SHA-256 mismatch for $url" >&2
        return 1
    }
}
appimagetool=${APPIMAGETOOL:-}
if [[ -z $appimagetool ]]; then
    appimagetool="$TOOLS/appimagetool-x86_64.AppImage"
    fetch_pinned "$appimagetool" "$APPIMAGETOOL_URL" "$APPIMAGETOOL_SHA256"
    chmod 755 "$appimagetool"
fi
[[ -x $appimagetool ]] || { echo "APPIMAGETOOL must name an executable file" >&2; exit 1; }
runtime=${APPIMAGE_RUNTIME:-}
if [[ -z $runtime ]]; then
    runtime="$TOOLS/runtime-x86_64"
    fetch_pinned "$runtime" "$APPIMAGE_RUNTIME_URL" "$APPIMAGE_RUNTIME_SHA256"
    chmod 755 "$runtime"
fi
[[ -f $runtime && -r $runtime ]] || { echo "APPIMAGE_RUNTIME must name a readable runtime file" >&2; exit 1; }
for library in fontconfig libudev; do
    libdir=$(pkg-config --variable=libdir "$library")
    if [[ $library == fontconfig ]]; then soname=libfontconfig.so; else soname=libudev.so; fi
    [[ -e "$libdir/$soname" ]] || { echo "Missing $library development library" >&2; exit 1; }
done
version=$(sed -nE 's/^version = "([0-9]+\.[0-9]+\.[0-9]+)"$/\1/p' "$LAUNCHER_DIR/Cargo.toml" | head -n 1)
[[ -n $version ]] || { echo "Could not read package version from Cargo.toml" >&2; exit 1; }
(cd "$LAUNCHER_DIR" && cargo build --release --locked)

binary="$LAUNCHER_DIR/target/release/xmem-launcher"
[[ -x $binary ]] || { echo "Cargo did not produce $binary" >&2; exit 1; }
appdir="$WORK/AppDir"
mkdir -p "$appdir/usr/bin" "$appdir/usr/share/icons/hicolor/scalable/apps" "$appdir/usr/share/metainfo"
install -m 755 "$binary" "$appdir/usr/bin/xmem-launcher"
install -m 644 "$LAUNCHER_DIR/assets/icon.svg" "$appdir/xmem-launcher.svg"
install -m 644 "$LAUNCHER_DIR/assets/icon.svg" "$appdir/usr/share/icons/hicolor/scalable/apps/xmem-launcher.svg"
cat > "$appdir/xmem-launcher.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=xmem Launcher
Comment=Build and launch VIctory-xmem
Exec=xmem-launcher
Icon=xmem-launcher
Categories=Game;
Terminal=false
StartupWMClass=xmem-launcher
DESKTOP
cat > "$appdir/usr/share/metainfo/uy.revolucionario.xmem-launcher.metainfo.xml" <<METADATA
<?xml version="1.0" encoding="UTF-8"?>
<component type="desktop-application">
  <id>uy.revolucionario.xmem-launcher</id>
  <name>xmem Launcher</name>
  <summary>Build and launch VIctory-xmem</summary>
  <metadata_license>CC0-1.0</metadata_license>
  <project_license>GPL-3.0-or-later</project_license>
  <launchable type="desktop-id">xmem-launcher.desktop</launchable>
  <provides><binary>xmem-launcher</binary></provides>
  <releases><release version="$version"/></releases>
</component>
METADATA
cat > "$appdir/AppRun" <<'APPRUN'
#!/usr/bin/env sh
here=$(dirname "$(readlink -f "$0")")
exec "$here/usr/bin/xmem-launcher" "$@"
APPRUN
chmod 755 "$appdir/AppRun"
if command -v rsvg-convert >/dev/null 2>&1; then
    rsvg-convert -w 256 -h 256 "$LAUNCHER_DIR/assets/icon.svg" > "$appdir/xmem-launcher.png"
elif command -v convert >/dev/null 2>&1; then
    convert -background none -resize 256x256 "$LAUNCHER_DIR/assets/icon.svg" "$appdir/xmem-launcher.png"
else
    echo "No SVG renderer found; packaging without the optional 256 px PNG icon" >&2
fi
# The file name carries the release tag the updater looks for (update/mod.rs): vX.Y.Z or nightly-<count>-<sha8>.
release_tag=${XMEM_RELEASE_TAG:-v$version}
appimage="$OUT/xmem-launcher-$release_tag-x86_64.AppImage"
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$appimagetool" --no-appstream --runtime-file "$runtime" "$appdir" "$appimage"
chmod 755 "$appimage"
(cd "$OUT" && sha256sum "$(basename "$appimage")" > SHA256SUMS)
printf 'Built %s\n' "$appimage"
