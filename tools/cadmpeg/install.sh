#!/usr/bin/env bash
# Builds cadmpeg's command line (https://github.com/cadmpeg/cadmpeg), which Import runs to read
# other CAD programs' files (SolidWorks, Fusion, Inventor, …), at the commit in REV here, and
# copies it where cadrs looks for it (cadrs_cadmpeg::program):
#
#   tools/cadmpeg/install.sh                    → target/release/cadmpeg, beside `cargo build -r`'s cadrs
#   tools/cadmpeg/install.sh --target <triple>  → target/<triple>/release/cadmpeg[.exe]
#   tools/cadmpeg/install.sh [--target <triple>] --out <dir>   → <dir>/cadmpeg[.exe]
#
# cadmpeg is a program of its own, not a library of the app: its build is about half of a cold
# build of everything, which the app's builds, CI and the browser build go without. The release
# archives carry it beside cadrs (.github/workflows/release.yml, tools/release/build.sh); a
# checkout without it imports no native files (`cadrs` offers none).
#
# To move to a newer cadmpeg: its commit in REV, then this script, `target/release/cadmpeg formats
# > crates/cadrs_cadmpeg/tests/formats.txt`, and `cargo test -r -p cadrs_cadmpeg` (which also
# notices when `cadmpeg convert` changes what it is asked; see cadrs_cadmpeg::to_step).
#
# A new REV rebuilds it; the same one only copies it again. The build is kept in target/cadmpeg/
# (or $CADMPEG_DIR); CI caches its <target>/ folder (the program) by this folder's files.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
rev="$(tr -d '[:space:]' < "$here/REV")"
target=""
out=""
while [[ $# -gt 0 ]]; do
    case "$1" in
        --target) target="$2"; shift 2 ;;
        --out) out="$2"; shift 2 ;;
        *) echo "usage: $0 [--target <triple>] [--out <dir>]" >&2; exit 2 ;;
    esac
done

exe=cadmpeg
[[ "$target" == *windows* ]] && exe=cadmpeg.exe
if [[ -z "$out" ]]; then
    out="$root/target${target:+/$target}/release"
fi
# Its build and the installed program, apart from the app's (CI puts them outside target/, which
# rust-cache keeps for the app's build).
base="${CADMPEG_DIR:-$root/target/cadmpeg}"
install_root="$base/${target:-host}"

# As the app built it when it was one of its libraries: opt-level 1 (cadmpeg is about 3M lines;
# its decoders do little arithmetic, and a file converts in well under a second), with its own
# overflow checks on, as its readers parse files from anywhere; without LTO across its crates
# (the release builds of cadrs ask for ThinLTO). cargo install reads no .cargo/config.toml of
# this checkout, so mold and the incremental release builds stay with the app's builds.
export CARGO_PROFILE_RELEASE_OPT_LEVEL="${CARGO_PROFILE_RELEASE_OPT_LEVEL_CADMPEG:-1}"
export CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS=true
export CARGO_PROFILE_RELEASE_LTO=false
export CARGO_PROFILE_RELEASE_DEBUG=false
export CARGO_PROFILE_RELEASE_STRIP=true
export CARGO_INCREMENTAL=0

# Built at this REV already (here, or in a CI cache of <target>/): no cargo,
# which would fetch cadmpeg's repository only to find it has nothing to do.
if [[ "$(cat "$install_root/rev" 2>/dev/null)" != "$rev" || ! -f "$install_root/bin/$exe" ]]; then
    cargo install --locked --force --git https://github.com/cadmpeg/cadmpeg --rev "$rev" cadmpeg \
        --root "$install_root" --target-dir "$base/build" \
        ${target:+--target "$target"}
    echo "$rev" > "$install_root/rev"
fi

mkdir -p "$out"
cp "$install_root/bin/$exe" "$out/$exe"
echo "cadmpeg ${rev:0:12} → $out/$exe"
