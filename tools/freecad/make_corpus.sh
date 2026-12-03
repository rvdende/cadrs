#!/usr/bin/env bash
# Makes cadrs_freecad's FreeCAD corpus: every model of models/ built and saved by a real
# FreeCAD (headless, freecadcmd), as <out>/<id>.FCStd with its dump <id>.json.
#
# The model scripts, the prelude, run_model.py and dump.py come from MitCad's
# tools/freecad-export (MIT, see crates/cadrs_freecad/NOTICE); run_all.sh is their driver for
# several FreeCAD versions on a hidden X display. This one needs no X server: without a user
# interface the documents have no GuiDocument.xml (colours, visibility), which the import
# doesn't need.
#
# Usage: tools/freecad/make_corpus.sh [model-id...]
#   FREECAD  the freecadcmd to run (default ~/tools/freecad/squashfs-root/usr/bin/freecadcmd,
#            the FreeCAD 1.1.4 AppImage extracted)
#   OUT      the output folder (default crates/cadrs_freecad/tests/corpus/<FreeCAD version>)
set -uo pipefail

TOOLS=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$TOOLS/../.." && pwd)
FREECAD=${FREECAD:-$HOME/tools/freecad/squashfs-root/usr/bin/freecadcmd}
[ -x "$FREECAD" ] || { echo "no freecadcmd at $FREECAD (set FREECAD)" >&2; exit 1; }
VERSION=$("$FREECAD" --version 2> /dev/null | grep -o '[0-9]\+\.[0-9]\+\.[0-9]\+' | head -1)
OUT=${OUT:-$ROOT/crates/cadrs_freecad/tests/corpus/${VERSION:-unknown}}
mkdir -p "$OUT"
HOME_DIR=$(mktemp -d)
trap 'rm -rf "$HOME_DIR"' EXIT

models=("$@")
if [ ${#models[@]} -eq 0 ]; then
  for m in "$TOOLS"/models/*.py; do models+=("$(basename "$m" .py)"); done
fi

failed=0
for id in "${models[@]}"; do
  model="$TOOLS/models/$id.py"
  [ -f "$model" ] || { echo "no model $id" >&2; failed=1; continue; }
  rm -f "$OUT/$id".* "$OUT/${id}"_*.*
  MODEL="$model" OUT="$OUT" TOOLS="$TOOLS" FREECAD_USER_HOME="$HOME_DIR" \
    timeout 600 "$FREECAD" "$TOOLS/run_model.py" < /dev/null > "$HOME_DIR/last.log" 2>&1
  result=$(cat "$OUT/$id.status" 2> /dev/null || echo "failed: no status")
  printf '  %-28s %s\n' "$id" "$result"
  case $result in
    ok | skipped*) rm -f "$OUT/$id.log" "$OUT/$id.status" ;;
    *) failed=1; cp "$HOME_DIR/last.log" "$OUT/$id.freecad.log" ;;
  esac
done
exit $failed
