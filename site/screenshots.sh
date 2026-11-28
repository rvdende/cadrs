#!/usr/bin/env bash
# Retakes the site's screenshots (site/images/): runs the scenarios below in the light and the
# dark theme, headless (they need a GPU), signed in as rvdende, and writes each named screenshot as
# site/images/<image>-light.webp and -dark.webp. Build the app first: cargo build -r.
#
#   site/screenshots.sh [image ...]     # all of them, or only the named ones (`tour`: the
#                                       # moving picture)
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
# <image> <scenario> <the scenario's screenshot>
shots="
part-studio site_screenshots         01-orbit-00
sketch      site_screenshots         38-sketch-2
assembly    readme_screenshots       02-assembly
drawing     course_drw_ex1_ujoint    17-finished-drawing
pcb         eda_course_views         01-schematic
documents   ui_new_look              01-documents
render      course_pcad_render       08-render-result
"
# The moving pictures: a scenario's frames in order, each shown for so many milliseconds.
# `tour`, at the top of the page and of the README: the part turned round, cut by a section
# view, two sketches open.
tour_frames="$(for i in $(seq 0 35); do printf '%02d-orbit-%02d %s\n' $((i + 1)) "$i" "$([[ $i == 0 ]] && echo 1400 || echo 90)"; done)
37-section 2200
38-sketch-2 2200
39-sketch-8 2200"
# `cam`: the 5-axis mill cutting in the simulation.
cam_frames="01-start 1200
$(for i in $(seq 0 29); do printf '%02d-cut-%02d %s\n' $((i + 2)) "$i" "$([[ $i == 29 ]] && echo 2000 || echo 240)"; done)"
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
    CADRS_COLOR_SCHEME="$1" CADRS_SCENARIO_USER=rvdende "$app" --headless --no-cursor --scenario "$2" --out "target/site-screenshots/$1/$2" \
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
# movie <image> <scenario> <frames> [gif]: an animated WebP for each theme (the page), and with
# `gif` a smaller GIF of the light one (the README, where GitHub shows it).
movie() {
    wants "$1" || return 0
    local scheme
    for scheme in light dark; do
        run "$scheme" "$2"
        python3 - "target/site-screenshots/$scheme/$2" "site/images/$1" "$scheme" "${4:-}" "$3" <<'PY'
import sys
from PIL import Image
folder, out, scheme, gif, listed = sys.argv[1:]
frames, times = [], []
for line in listed.split("\n"):
    if line.strip():
        name, ms = line.split()
        frames.append(Image.open(f"{folder}/{name}.png").convert("RGB"))
        times.append(int(ms))
page = [f.resize((1200, 750), Image.LANCZOS) for f in frames]
page[0].save(f"{out}-{scheme}.webp", "WEBP", save_all=True, append_images=page[1:],
             duration=times, loop=0, quality=78, method=6)
if gif and scheme == "light":
    # Half the frames of the quick runs: a GIF of them all is several megabytes.
    kept, kept_times = [], []
    for n, (f, ms) in enumerate(zip(frames, times)):
        if ms < 200 and n % 2 == 0 and kept:
            kept_times[-1] += ms
        else:
            kept.append(f)
            kept_times.append(ms)
    frames, times = kept, kept_times
    small = [f.resize((800, 500), Image.LANCZOS) for f in frames]
    palette = small[0].quantize(colors=96, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.NONE)
    small = [f.quantize(palette=palette, dither=Image.Dither.NONE) for f in small]
    small[0].save(f"{out}.gif", save_all=True, append_images=small[1:], duration=times,
                  loop=0, optimize=True)
PY
    done
}
movie tour site_screenshots "$tour_frames" gif
movie cam site_cam "$cam_frames"
ls -la site/images
