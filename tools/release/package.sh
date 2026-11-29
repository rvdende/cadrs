#!/usr/bin/env bash
# Packages a built executable into dist/ as a release archive:
#   package.sh linux <cadrs>       → dist/cadrs-v<version>-x86_64-linux.tar.gz
#   package.sh windows <cadrs.exe> → dist/cadrs-v<version>-x86_64-windows.zip
#   package.sh macos-aarch64 <cadrs> → dist/cadrs-v<version>-aarch64-macos.dmg (on macOS, from
#   package.sh macos-x86_64 <cadrs>  → dist/cadrs-v<version>-x86_64-macos.dmg   an executable for
#                                      Apple silicon or Intel)
#   package.sh web <dir>           → dist/cadrs-v<version>-web.tar.gz (the browser build's folder,
#                                    tools/web/build.sh; the site at https://cadrs.net)
# Each holds the stripped executable, the built-in libraries/, README.md and the licenses, and
# cadmpeg (the program Import reads other CAD programs' files with, tools/cadmpeg), which has to
# be beside the executable given, as tools/cadmpeg/install.sh puts it, with its license as
# LICENSE-cadmpeg; the macOS one holds them as the app bundle cadrs.app (`cadrs --bundle`, as `cadrs --install` makes
# it), ad-hoc signed, beside a link to /Applications to drag it to. Used by
# tools/release/build.sh and .github/workflows/release.yml.
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"
platform="$1"
exe="$2"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
name="cadrs-v$version-x86_64-$platform"
dist="$root/dist"
dir="$dist/$name"

case "$platform" in
    web)
        name="cadrs-v$version-web"
        dir="$dist/$name"
        rm -rf "$dir"
        mkdir -p "$dir"
        cp -r "$exe"/. "$dir/"
        cp LICENSE-APACHE LICENSE-MIT "$dir/"
        tar -C "$dist" -czf "$dist/$name.tar.gz" "$name"
        ls -l "$dist/$name.tar.gz"
        exit 0
        ;;
    linux) exe_name=cadrs strip=strip ;;
    windows) exe_name=cadrs.exe strip=x86_64-w64-mingw32-strip ;;
esac
case "$platform" in
    windows) cadmpeg="$(dirname "$exe")/cadmpeg.exe" ;;
    *) cadmpeg="$(dirname "$exe")/cadmpeg" ;;
esac
[[ -f "$cadmpeg" ]] || { echo "no $cadmpeg: tools/cadmpeg/install.sh builds it" >&2; exit 1; }

case "$platform" in
    linux | windows) ;;
    macos-aarch64 | macos-x86_64)
        name="cadrs-v$version-${platform#macos-}-macos"
        dir="$dist/$name"
        rm -rf "$dir" "$dist/$name.dmg"
        mkdir -p "$dir"
        # Stripped, then signed again (ad hoc: no Apple Developer ID yet): Apple silicon runs
        # nothing unsigned, and stripping drops the linker's signature.
        tmp="$dist/cadrs-macos-bin"
        cp "$exe" "$tmp"
        strip -x "$tmp"
        codesign --force --sign - "$tmp"
        # cadmpeg beside it, where `--bundle` takes it from into Contents/MacOS, signed as
        # nested code has to be before the bundle is.
        cp "$cadmpeg" "$dist/cadmpeg"
        codesign --force --sign - "$dist/cadmpeg"
        "$tmp" --bundle "$dir/cadrs.app" --libraries "$root/libraries"
        rm -f "$tmp" "$dist/cadmpeg"
        [[ -f "$dir/cadrs.app/Contents/MacOS/cadmpeg" ]] || { echo "no cadmpeg in cadrs.app" >&2; exit 1; }
        # The executables are the bundle's only code (`libraries/` is in Contents/Resources), so
        # no --deep: that signs whatever looks like nested code.
        codesign --force --sign - "$dir/cadrs.app"
        codesign --verify --deep --strict "$dir/cadrs.app"
        cp README.md LICENSE-APACHE LICENSE-MIT "$dir/"
        cp tools/cadmpeg/LICENSE "$dir/LICENSE-cadmpeg"
        ln -s /Applications "$dir/Applications"
        hdiutil create -volname "cadrs $version" -srcfolder "$dir" -ov -format UDZO "$dist/$name.dmg"
        ls -l "$dist/$name.dmg"
        exit 0
        ;;
    *) echo "unknown platform: $platform" >&2; exit 1 ;;
esac

rm -rf "$dir"
mkdir -p "$dir"
cp "$exe" "$dir/$exe_name"
"$strip" "$dir/$exe_name"
cp "$cadmpeg" "$dir/"
cp README.md LICENSE-APACHE LICENSE-MIT "$dir/"
cp tools/cadmpeg/LICENSE "$dir/LICENSE-cadmpeg"
# The built-in symbols, footprints and 3D models: the app reads them from `libraries/` beside
# the executable.
cp -r libraries "$dir/"

cd "$dist"
case "$platform" in
    linux) rm -f "$name.tar.gz" && tar czf "$name.tar.gz" "$name" ;;
    windows) rm -f "$name.zip" && zip -qr "$name.zip" "$name" ;;
esac
ls -l "$dist/$name".*
