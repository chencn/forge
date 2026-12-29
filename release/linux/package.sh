#!/usr/bin/env bash
# Native Rust packages: an AppImage with bundled libraries, and a system-managed deb.
set -euo pipefail
target="${1:?a Rust target triple is required}"
root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"
source release/linux/target.sh
source release/linux/baseline.env
version="$(node release/common/version.mjs)"
deb_version="$(printf '%s' "$version" | tr '-' '~')"
release="$root/target/$target/release"
bundle="$release/bundle"
tools="$root/target/release-tools"
stem="Forge-$version-$platform"
workdir="$(mktemp -d)"
trap 'rm -rf "$workdir"' EXIT
appdir="$workdir/winc.AppDir"
mkdir -p "$appdir/usr/bin" "$appdir/usr/share/applications" "$appdir/usr/share/icons/hicolor/256x256/apps"
install -m755 "$release/forge" "$appdir/usr/bin/winc"
install -m755 "$release/winc-pty" "$appdir/usr/bin/"
install -m644 "$bundle/icons/winc.png" "$appdir/usr/share/icons/hicolor/256x256/apps/winc.png"
install -m644 release/linux/winc.desktop "$appdir/usr/share/applications/winc.desktop"
desktop-file-validate "$appdir/usr/share/applications/winc.desktop"

# Keep the deb independent of AppImage's patched RPATHs and bundled libraries.
deb="$workdir/deb"
mkdir -p "$deb/DEBIAN" "$deb/usr/share/doc/winc" "$bundle/deb" "$bundle/appimage"
cp -a "$appdir/usr" "$deb/"
# File manager context menus and the forge:// link handler belong to the installed package only: the
# AppImage installs nothing.
install -m644 release/linux/winc-url-handler.desktop "$deb/usr/share/applications/"
# The .forge-project type; the shared-mime-info trigger updates the database.
install -Dm644 release/linux/winc.xml "$deb/usr/share/mime/packages/winc.xml"
install -Dm644 crates/winc-app/assets/file-icons/project.svg \
  "$deb/usr/share/icons/hicolor/scalable/mimetypes/application-x-forge-project.svg"
desktop-file-validate "$deb/usr/share/applications/winc-url-handler.desktop"
install -Dm644 release/linux/file-manager/winc-open-file.desktop release/linux/file-manager/winc-open-folder.desktop \
  -t "$deb/usr/share/kio/servicemenus"
install -Dm644 release/linux/file-manager/*.nemo_action -t "$deb/usr/share/nemo/actions"
# Forge 不带 LICENSE/NOTICE（既定决定）；存在才装进 deb，缺失不报错。
for doc in LICENSE NOTICE; do
  if [ -f "$doc" ]; then install -m644 "$doc" "$deb/usr/share/doc/winc/"; fi
done
cat > "$deb/DEBIAN/control" <<EOF
Package: winc
Version: $deb_version
Section: editors
Priority: optional
Architecture: $deb_arch
Maintainer: DEEIX-AI <41963680+Noxiven@users.noreply.github.com>
Homepage: https://winc.si
Depends: libc6 (>= $GLIBC_FLOOR), libgcc-s1, fontconfig, libxkbcommon0, libxkbcommon-x11-0, libx11-6, libx11-xcb1, libxcb1, libxcursor1, libxi6, libxrandr2, libwayland-client0
Recommends: fonts-dejavu-core, poppler-utils
Description: A lighter, faster desktop code editor
 A native Rust editor with its own rendering engine, Git integration and terminal.
EOF
dpkg-deb --root-owner-group --build "$deb" "$bundle/deb/$stem.deb"

APPIMAGE_EXTRACT_AND_RUN=1 "$tools/linuxdeploy.AppImage" --appimage-extract-and-run \
  --appdir "$appdir" --executable "$appdir/usr/bin/winc" --executable "$appdir/usr/bin/winc-pty" \
  --desktop-file "$appdir/usr/share/applications/winc.desktop" \
  --icon-file "$appdir/usr/share/icons/hicolor/256x256/apps/winc.png" \
  --exclude-library 'libwayland-*' 2>&1 | tee "${LINUXDEPLOY_DEBUG_LOG:-$workdir/linuxdeploy.log}"
rm -f "$appdir/AppRun"
install -m755 release/linux/AppRun "$appdir/AppRun"
# The architecture of the AppImage is named rather than inferred from the files in the AppDir.
ARCH="$machine" APPIMAGE_EXTRACT_AND_RUN=1 "$tools/appimagetool.AppImage" --appimage-extract-and-run \
  --runtime-file "$tools/runtime" "$appdir" "$bundle/appimage/$stem.AppImage"
