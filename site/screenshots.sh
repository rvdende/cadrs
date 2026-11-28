#!/usr/bin/env bash
# Retakes the site's screenshots (site/images/): runs the scenarios below in the light and the
# dark theme, headless (they need a GPU), and writes each named screenshot as
# site/images/<image>-light.webp and -dark.webp. Build the app first: cargo build -r.
#
#   site/screenshots.sh [image ...]     # all of them, or only the named ones
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
# <image> <scenario> <the scenario's screenshot>
shots="
part-studio site_screenshots         01-part-studio
sketch      site_screenshots         02-sketch
assembly    site_screenshots         03-assembly
drawing     course_drw_ex1_ujoint    17-finished-drawing
pcb         eda_course_views         01-schematic
documents   ui_new_look              01-documents
render      course_pcad_render       08-render-result
"
# An image one theme serves (none now): written as <image>.webp.
single="
"
app=target/release/cadrs
[[ -x "$app" ]] || { echo "build the app first: cargo build -r" >&2; exit 1; }
wanted=("$@")
wants() {
    [[ ${#wanted[@]} -eq 0 ]] && return 0
    local w; for w in "${wanted[@]}"; do [[ "$w" == "$1" ]] && return 0; done; return 1
}

# run <scheme> <scenario>: once for each scenario and theme, however many images it gives.
declare -A ran
run() {
    [[ -n "${ran[$1/$2]:-}" ]] && return 0
    echo "$2 ($1)" >&2
    CADRS_COLOR_SCHEME="$1" "$app" --headless --no-cursor --scenario "$2" --out "target/site-screenshots/$1/$2" \
        > "target/site-screenshots/$1-$2.log" 2>&1 \
        || { echo "$2 failed: target/site-screenshots/$1-$2.log" >&2; exit 1; }
    ran[$1/$2]=1
}
webp() {
    python3 - "$1" "$2" <<'PY'
import sys
from PIL import Image
Image.open(sys.argv[1]).convert("RGB").save(sys.argv[2], "WEBP", quality=88, method=6)
PY
}

mkdir -p target/site-screenshots site/images
while read -r image scenario shot; do
    [[ -z "$image" ]] && continue
    wants "$image" || continue
    for scheme in light dark; do
        run "$scheme" "$scenario"
        webp "target/site-screenshots/$scheme/$scenario/$shot.png" "site/images/$image-$scheme.webp"
    done
done <<< "$shots"
while read -r image scenario shot; do
    [[ -z "$image" ]] && continue
    wants "$image" || continue
    run light "$scenario"
    webp "target/site-screenshots/light/$scenario/$shot.png" "site/images/$image.webp"
done <<< "$single"
ls -la site/images
