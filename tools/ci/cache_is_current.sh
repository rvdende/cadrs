#!/usr/bin/env bash
# CI, after the caches have been restored into `target/`: sets the files' times so that cargo
# rebuilds what has changed since the cached builds were made, and nothing else.
#
#   tools/ci/cache_is_current.sh [target]          after restoring, before the first build
#   tools/ci/cache_is_current.sh --save [target]   after the last build, before our own crates'
#                                                  builds are saved
#
# Two caches fill the folder. Swatinem/rust-cache holds the dependencies' builds. The second
# (the "Our own crates' builds" steps of ci.yml) holds the builds of the workspace's own
# packages from main's last finished run, with `target/own-sources`: the list of every tracked
# file and its git blob at that commit, which `--save` writes.
#
# 1. Everything restored gets one time, now, so it is newer than anything on the runner.
#
#    A build script can ask cargo to watch a path (`cargo:rerun-if-changed=`), and cargo runs
#    it again when anything there is newer than its last run. yeslogic-fontconfig-sys watches
#    the folder fontconfig is linked from, /usr/lib/x86_64-linux-gnu, which is new on every
#    runner: its packages are installed minutes before the build. So each run ran that script
#    again and then compiled fontique, parley, bevy_text, bevy_ui and bevy again, with all of
#    cadrs that uses Bevy waiting for them, whatever the cache held. The script's answer is
#    `-lfontconfig` and that folder: it can't differ from the cached one. Our own build scripts
#    watch files of the checkout (cadrs_core's the source of four crates), which is as new.
#
#    Touching only a script's files doesn't do: cargo then finds them newer than the crate
#    built from them, and compiles the same chain. The whole folder at one time is fresh.
#
#    What this takes away is the rerun of a cached build script when a system path it watches
#    has changed. That is safe for the one above and not in general (a script that reads
#    headers), so every build script in the cache is looked at first, and if one that isn't
#    listed here watches a path outside the checkout and cargo's home, nothing is touched and
#    the run says so.
#
# 2. Then every tracked file that differs from the list is touched, so it is newer than the
#    builds again, and so is the folder a file was added to or removed from. For source files
#    cargo doesn't need it: the job builds with `build.fingerprint = "content"`, which compares
#    a file's contents, not its time. Build scripts' watched paths are still compared by time,
#    and this is what tells them. Without the list (no builds of our own were restored, or a
#    run ended before writing it) our own packages are removed from the folder instead: after
#    step 1 nothing could tell cargo that their sources had changed.
set -euo pipefail

save=
if [ "${1:-}" = --save ]; then
  save=1
  shift
fi
target=${1:-target}
list=$target/own-sources
# Build scripts that may watch system paths: their answer doesn't depend on what is there.
allowed=(yeslogic-fontconfig-sys)

if [ -n "$save" ]; then
  mkdir -p "$target"
  git ls-files -s -z >"$list"
  echo "$(tr -cd '\0' <"$list" | wc -c) tracked files listed in $list, at $(git rev-parse HEAD)"
  exit 0
fi

if [ ! -d "$target" ]; then
  echo "no $target: no cache was restored"
  exit 0
fi

here=$(pwd -P)
cargo_home=${CARGO_HOME:-$HOME/.cargo}
target_abs=$(cd "$target" && pwd -P)

# The workspace's own packages, removed from the folder (see step 2).
remove_own() {
  local removed=0 member dir
  while IFS= read -r member; do
    for dir in "$target"/*/build/"$member" "$target"/*/*/build/"$member"; do
      [ -d "$dir" ] || continue
      rm -rf "$dir"
      removed=$((removed + 1))
      echo "removed $dir"
    done
  done < <(cargo metadata --no-deps --format-version 1 | python3 -c 'import json, sys
for p in json.load(sys.stdin)["packages"]:
    print(p["name"])')
  rm -f "$list"
  echo "$removed builds of our own packages removed: $1"
}

# Cargo's layout, as the pinned toolchain writes it: all of a package's builds are in
# <profile>/build/<package>/<hash>/, and what its build script printed in run/stdout there.
# In any other layout (the older one has <profile>/.fingerprint) nothing is touched.
if [ -n "$(find "$target" -maxdepth 3 -name .fingerprint -print -quit)" ]; then
  echo "::warning::tools/ci/cache_is_current.sh: $target isn't laid out as it expects (it has a .fingerprint folder); left as it is, without our own packages"
  remove_own "the folder's layout isn't known"
  exit 0
fi

if [ ! -f "$list" ]; then
  remove_own "no list of the sources they were built from"
fi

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
  # The times are then the restored ones, older than the checkout: cargo runs our own build
  # scripts again by itself, and compares our sources by their contents.
  rm -f "$list"
  exit 0
fi

# 1. One time for all of it, later than every file the runner has so far: a whole second past
# the last moment anything was written.
sleep 1.1
now=$(date +%s)
find "$target" -exec touch -h -c -d "@$now" {} +
echo "$(find "$target" | wc -l) files under $target set to $(date -d "@$now" -u +%FT%TZ); ${#outputs[@]} build scripts looked at"

# 2. What has changed since our own crates' builds were made is newer than they are.
if [ -f "$list" ]; then
  sleep 1.1
  then_sorted=$(mktemp)
  now_sorted=$(mktemp)
  LC_ALL=C sort -z "$list" >"$then_sorted"
  git ls-files -s -z | LC_ALL=C sort -z >"$now_sorted"
  declare -A seen=()
  changed=0
  # An entry is "<mode> <blob> <stage><TAB><path>": one that is in only one of the two lists
  # is a file that was added, removed or changed (a changed file is in both, once each).
  while IFS= read -r -d '' entry; do
    path=${entry#*$'\t'}
    [ -z "${seen[$path]:-}" ] || continue
    seen[$path]=1
    if [ -e "$path" ] || [ -L "$path" ]; then
      touch -h -c "$path"
    fi
    # The folder it is in, or was in: the nearest one that is still there.
    dir=$(dirname "$path")
    while [ ! -d "$dir" ]; do
      dir=$(dirname "$dir")
    done
    touch -c "$dir"
    changed=$((changed + 1))
    if [ "$changed" -le 40 ]; then
      echo "changed: $path"
    fi
  done < <(
    LC_ALL=C comm -z -23 "$then_sorted" "$now_sorted"
    LC_ALL=C comm -z -13 "$then_sorted" "$now_sorted"
  )
  rm -f "$then_sorted" "$now_sorted"
  echo "$changed tracked files differ from the ones our own crates' cached builds were made from"
  # The list has done its work, and describes builds this run is about to replace.
  rm -f "$list"
fi
