#!/usr/bin/env bash
# CI, after Swatinem/rust-cache has restored `target/`: gives every file in it one time, now, so
# the restored builds are newer than anything on the runner.
#
# Why: a build script can ask cargo to watch a path (`cargo:rerun-if-changed=`), and cargo runs
# it again when anything there is newer than its last run. yeslogic-fontconfig-sys watches the
# folder fontconfig is linked from, /usr/lib/x86_64-linux-gnu, which is new on every runner: its
# packages are installed minutes before the build. So each run ran that script again and then
# compiled fontique, parley, bevy_text, bevy_ui and bevy again, with all of cadrs that uses
# Bevy waiting for them, whatever the cache held. The script's answer is `-lfontconfig` and
# that folder: it can't differ from the cached one.
#
# Touching only that script's files doesn't do: cargo then finds them newer than the crate
# built from them, and compiles the same chain. The whole folder at one time is what is fresh.
#
# What this takes away is the rerun of a cached build script when a system path it watches has
# changed. That is safe for the one above and not in general (a script that reads headers), so
# every build script in the cache is looked at first, and if one that isn't listed here
# watches a path outside the checkout and cargo's home, nothing is touched and the run says so.
#
# Our own crates must not be in the folder when this is done: cargo tells a changed source
# file by its time, and after this every restored build is newer than the checkout.
# rust-cache keeps dependencies only, and so that this doesn't rest on that, the workspace's
# own packages are removed from the folder first (none is expected).
set -euo pipefail

target=${1:-target}
# Build scripts that may watch system paths: their answer doesn't depend on what is there.
allowed=(yeslogic-fontconfig-sys)

if [ ! -d "$target" ]; then
  echo "no $target: no cache was restored"
  exit 0
fi

here=$(pwd -P)
cargo_home=${CARGO_HOME:-$HOME/.cargo}
target_abs=$(cd "$target" && pwd -P)

# Cargo's layout, as the pinned toolchain writes it: all of a package's builds are in
# <profile>/build/<package>/<hash>/, and what its build script printed in run/stdout there.
# In any other layout (the older one has <profile>/.fingerprint) nothing is touched.
if [ -n "$(find "$target" -maxdepth 3 -name .fingerprint -print -quit)" ]; then
  echo "::warning::tools/ci/cache_is_current.sh: $target isn't laid out as it expects (it has a .fingerprint folder); left as it is"
  exit 0
fi

removed=0
while IFS= read -r member; do
  for dir in "$target"/*/build/"$member" "$target"/*/*/build/"$member"; do
    [ -d "$dir" ] || continue
    rm -rf "$dir"
    removed=$((removed + 1))
    echo "removed $dir: one of our own packages, which the cache shouldn't hold"
  done
done < <(cargo metadata --no-deps --format-version 1 | python3 -c 'import json, sys
for p in json.load(sys.stdin)["packages"]:
    print(p["name"])')

mapfile -t outputs < <(find "$target" -path '*/build/*/run/stdout' -type f)
if [ ${#outputs[@]} -eq 0 ]; then
  echo "no build script output under $target: left as it is"
  exit 0
fi

unknown=()
for out in "${outputs[@]}"; do
  pkg=$(basename "$(dirname "$(dirname "$(dirname "$out")")")")
  while IFS= read -r path; do
    case $path in
      "$here"/* | "$cargo_home"/* | "$target_abs"/*) continue ;;
    esac
    ok=
    for a in "${allowed[@]}"; do
      [ "$pkg" = "$a" ] && ok=1
    done
    [ -n "$ok" ] || unknown+=("$pkg watches $path")
  done < <(sed -n -E 's/^cargo::?rerun-if-changed=(\/.*)$/\1/p' "$out")
done

if [ ${#unknown[@]} -gt 0 ]; then
  printf '%s\n' "${unknown[@]}" | sort -u
  echo "::warning::tools/ci/cache_is_current.sh: a build script it doesn't know watches a system path (above); the cache's times are left alone, so those scripts and what depends on them build again. Add it to 'allowed' if its answer can't depend on what is there."
  exit 0
fi

# One time for all of it, later than every file the runner has so far: a whole second past the
# last moment anything was written.
sleep 1.1
now=$(date +%s)
find "$target" -exec touch -h -c -d "@$now" {} +
echo "$(find "$target" | wc -l) files under $target set to $(date -d "@$now" -u +%FT%TZ); ${#outputs[@]} build scripts looked at, $removed of our own packages removed"
