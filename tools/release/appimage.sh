#!/usr/bin/env bash
# Wraps the Linux release folder that `package.sh linux` leaves in dist/ into an AppImage:
#   appimage.sh → dist/cadrs-v<version>-x86_64.AppImage
#
# One file to download, mark executable and run, on the Linux systems the archive runs on (x86_64,
# glibc 2.35 or newer). It carries the archive's files as they are (cadrs, libraries/, the
# licenses, and whatever else package.sh puts beside cadrs) and nothing of the system's:
# graphics (Vulkan, Wayland, X11) come from the system, as for the archive. Its AppRun starts
# cadrs, which reads libraries/ beside itself as always. The app updates it by replacing the
# AppImage file (cadrs_app::update, with the file the runtime names in $APPIMAGE).
#
# Built with appimagetool and the static type-2 runtime (which needs no libfuse2 on the user's
# system, only fusermount; without FUSE, `./cadrs-….AppImage --appimage-extract-and-run`), both
# downloaded once into target/appimage/ and checked against the SHA-256 below. Used by
# .github/workflows/release.yml and tools/release/build.sh.
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
dist="$root/dist"
src="$dist/cadrs-v$version-x86_64-linux"
out="$dist/cadrs-v$version-x86_64.AppImage"
[[ -x "$src/cadrs" ]] || { echo "no $src/cadrs: tools/release/package.sh linux <cadrs> first" >&2; exit 1; }

# appimagetool 1.9.1 (2025-11-18) and the type-2 runtime release 20251108.
tool_url=https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage
tool_sha=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
runtime_url=https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64
runtime_sha=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d

tools="$root/target/appimage"
mkdir -p "$tools"
# Downloads $1 to $3 unless it is there with the SHA-256 $2.
fetch() {
    if ! echo "$2  $3" | sha256sum -c --status 2>/dev/null; then
        curl -fsSL -o "$3.part" "$1"
        echo "$2  $3.part" | sha256sum -c --quiet
        mv "$3.part" "$3"
    fi
}
fetch "$tool_url" "$tool_sha" "$tools/appimagetool-1.9.1-x86_64.AppImage"
fetch "$runtime_url" "$runtime_sha" "$tools/runtime-20251108-x86_64"
chmod +x "$tools/appimagetool-1.9.1-x86_64.AppImage"

appdir="$dist/cadrs.AppDir"
rm -rf "$appdir" "$out"
mkdir -p "$appdir"
cp -a "$src"/. "$appdir/"
cat > "$appdir/AppRun" <<'EOF'
#!/bin/sh
# Starts cadrs from the mounted AppImage ($APPDIR, set by the AppImage runtime).
here="${APPDIR:-$(dirname "$(readlink -f "$0")")}"
exec "$here/cadrs" "$@"
EOF
chmod +x "$appdir/AppRun"
# The desktop entry `cadrs --install` writes (tools/linux/cadrs.desktop), naming the executable
# and the icon as an AppImage does: by name, at the AppDir's root.
sed -e 's/@EXEC@/cadrs/' -e 's/@ICON@/cadrs/' tools/linux/cadrs.desktop > "$appdir/cadrs.desktop"
cp assets/icons/cadrs.png "$appdir/cadrs.png"
ln -s cadrs.png "$appdir/.DirIcon"

# appimagetool is an AppImage itself: extracted and run, as a runner (or a container) may have
# no FUSE. No AppStream metadata (cadrs has none yet).
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$tools/appimagetool-1.9.1-x86_64.AppImage" \
    --no-appstream --runtime-file "$tools/runtime-20251108-x86_64" "$appdir" "$out"
rm -rf "$appdir"
chmod +x "$out"
ls -l "$out"
