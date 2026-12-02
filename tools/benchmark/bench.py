#!/usr/bin/env python3
"""Finds where cadrs stops being usable as a document grows (issue 400).

Runs the real app, headless, on assemblies (or Part Studios) of growing size, does in each
what a person does (opens it, lets it sit, turns the view, moves the pointer over it, picks a
part, drags one, undoes), and reports how long the frames of each took, how much memory the
run needed, and the largest size at which each stays inside its limit.

    tools/benchmark/bench.py                          assemblies of 100 … 1,000,000 instances
    tools/benchmark/bench.py --sizes 1000,50000       those sizes
    tools/benchmark/bench.py --nest 1000              the same parts through nested modules
    tools/benchmark/bench.py --part-holes 8           parts of a few thousand triangles each
    tools/benchmark/bench.py --mates chain:10         instances mated in chains (or: loops)
    tools/benchmark/bench.py --perspective            the same in a perspective view
    tools/benchmark/bench.py --profile                and what each stretch's slowest frame was spent on
    tools/benchmark/bench.py --gpu-cost               and the same frames with nothing drawn
    tools/benchmark/bench.py --studio --sizes 10,50   Part Studios of that many parts
    tools/benchmark/bench.py --export docs --sizes 100000
                                                      writes docs/assembly-100000.cadrs instead: a
                                                      document to open and try by hand

It needs a release build (`cargo build -r`); `--build` makes one first. Results go to
`target/benchmark/<time>/` as `results.json` and `results.md`, and the table is printed.
See README.md beside this file for what each column means and how the limits are chosen.
"""

import argparse
import json
import math
import os
import re
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

# What a person will put up with (ms): a frame while nothing happens, while the view turns,
# while the pointer moves and while a part is dragged; the frame a click or an undo is done in;
# and a document's opening, from start to settled.
LIMITS = {
    "idle": 16.7,
    "orbit": 33.4,
    # (The view turned again, zoomed in until the parts are large enough to show their edges.)
    "near": 33.4,
    "hover": 50.0,
    "select": 250.0,
    "drag": 50.0,
    "undo": 1000.0,
    "open": 10000.0,
    # (A Part Studio's: the frame a dimension's edit is rebuilt in.)
    "edit": 1000.0,
}

# What is judged of a stretch's frames. Where every frame should be quick: a typical bad one
# (p95, so one slow frame in a turn doesn't hide). Where one press is one piece of work: the
# frame that did it (the slowest). An opening is several frames of work: all of them.
JUDGED = {"select": "max", "undo": "max", "edit": "max", "open": "total"}

PERF = re.compile(
    r"^perf (\S+): frames (\d+), mean ([\d.]+) ms, median ([\d.]+) ms, "
    r"p95 ([\d.]+) ms, max ([\d.]+) ms"
)
BENCH = re.compile(r"^bench ([a-z ]+): ([\d.]+) (ms|MB|parts|features|triangles|mates)")
# A frame the app says was slow (`CADRS_SLOW_FRAMES`), and a line of what it was spent on.
SLOW = re.compile(r"slow frame: (\d+) ms")
SPENT = re.compile(r"^\s+([\d.]+) ms\s+x\d+\s+(?:system|commands of) (\S+)")


def moves(count, x0, y0, x1, y1):
    """Pointer positions from one place of the view to another."""
    return [
        (x0 + (x1 - x0) * i / (count - 1), y0 + (y1 - y0) * i / (count - 1))
        for i in range(count)
    ]


# The sample's layout (`cadrs_core::samples::bench`): cells 60 mm apart, along X, then Y, then
# up; the parts' heights; and a place on each one's top face that is solid whatever holes it
# has (the block's and the bar's: the two a run can aim at).
PITCH = 60.0
HEIGHTS = [20.0, 36.0, 30.0, 8.0, 30.0, 36.0]
SOLID = {0: (3.5, 4.5), 1: (6.75, 0.0)}


def cell(i, count):
    side = max(1, math.ceil(math.cbrt(count)))
    return (i % side * PITCH, i // side % side * PITCH, i // (side * side) * PITCH), side


def on_top(count, kinds):
    """The instance of `count` to aim at, and where on it: the last bar (the tallest part,
    which no neighbour hides; the block when it is the only part) with nothing above it."""
    kind = 1 if kinds >= 2 else 0
    side = max(1, math.ceil(math.cbrt(count)))
    for i in range(count - 1, -1, -1):
        if i % kinds == kind and i + side * side >= count:
            (x, y, z), _ = cell(i, count)
            dx, dy = SOLID[kind]
            return (x + dx, y + dy, z + HEIGHTS[kind])
    return (0.0, 0.0, HEIGHTS[0])


def across(count, nest):
    """How far the assembly reaches along an axis (mm): what a drag is a fraction of, so it is
    as long on screen at any size."""
    if not nest:
        return max(1, math.ceil(math.cbrt(count))) * PITCH
    per = min(nest, max(1, count))
    modules = -(-count // per)
    pitch = max(1, math.ceil(math.cbrt(per))) * PITCH + PITCH
    return max(1, math.ceil(math.cbrt(modules))) * pitch


def aim(count, kinds, nest):
    """A point of the assembly (mm) that is on a part's top face, in the open, whatever the
    size: what the run clicks and drags. (The middle of the view can be a gap or a hole.)"""
    if not nest:
        return on_top(count, kinds)
    per = min(nest, max(1, count))
    modules = -(-count // per)
    _, side = cell(0, per)
    pitch = side * PITCH + PITCH
    m_side = max(1, math.ceil(math.cbrt(modules)))
    module = max(m for m in range(modules) if m + m_side * m_side >= modules)
    (mx, my, mz), _ = cell(module, modules)
    x, y, z = on_top(per, kinds)
    return (mx / PITCH * pitch + x, my / PITCH * pitch + y, mz / PITCH * pitch + z)


def scenario(commands, timeout, studio, mated=False, at=None, reach=600.0, perspective=False, parts=0):
    """The scenario: open the document, then one measured stretch per thing a person does.
    Each press is checked: a run in which the click selected nothing, the drag changed
    nothing or the undo undid nothing fails instead of reporting how quick nothing was."""
    view = lambda x, y: f'ui_at("viewport-area", {x:.3f}, {y:.3f})'
    times, opening = commands
    steps = ['WaitFor("document-shell")', f"SetTimeout({timeout})"]
    if opening is None:
        # The document's own operations alone (a run of their own, so what they hold for a
        # moment isn't counted as what the app needs with the document open).
        steps += [f'Custom("{times}")', "Wait(2)"]
        return wrap(steps, timeout)
    steps += [
        'MeasureStart("open")',
        f'Custom("{opening}")',
        "Wait(3)",
        "MeasureEnd",
        *(['Custom("bench-perspective on")', "Wait(3)"] if perspective else []),
        # All of it in view, and at rest before the frames are counted.
        'Key("F")',
        "Wait(40)",
        'MeasureStart("idle")',
        "Wait(60)",
        "MeasureEnd",
        'Custom("bench-made after open")',
        'MeasureStart("orbit")',
        f'PressWith("right", {view(0.35, 0.5)})',
    ]
    steps += [f"Hover({view(x, y)})" for x, y in moves(40, 0.35, 0.5, 0.65, 0.42)]
    steps += [
        'ReleaseWith("right")',
        "MeasureEnd",
        # Back to where a part is under the middle of the view.
        'Key("Shift+7")',
        "Wait(40)",
        'MeasureStart("hover")',
    ]
    steps += [f"Hover({view(x, y)})" for x, y in moves(40, 0.3, 0.35, 0.7, 0.65)]
    steps += ["MeasureEnd", 'Custom("bench-made after hover")']
    if studio:
        # A dimension changed (the first plate's thickness) and the rebuild that follows.
        steps += [
            'MeasureStart("edit")',
            'Custom("bench-edit")',
            "Wait(3)",
            "MeasureEnd",
            'ExpectValue("undo-steps", 1.0)',
        ]
    # (With mates: they hold after the drag and after its undo, or the run fails.)
    held = ['ExpectValue("mates-unsatisfied", 0.0)'] if mated else []
    if not studio:
        # A part's top face, by where it is in space (`aim`), and from there across the view.
        x0, y0, z0 = at or (0.0, 0.0, 0.0)
        # (A twelfth of the assembly's reach: the same stretch of the view at any size.)
        spot = lambda t: f"xyz({x0 + 0.08 * reach * t:.2f}, {y0 + 0.05 * reach * t:.2f}, {z0:.2f})"
        steps += [
            'MeasureStart("select")',
            f"Click({spot(0)})",
            "Wait(2)",
            "MeasureEnd",
            'ExpectValue("selected", 1.0)',
            # (Nothing selected: a press on a selected part's triad is another kind of drag.)
            'Key("Escape")',
            "Wait(3)",
            'MeasureStart("drag")',
            f"Press({spot(0)})",
        ]
        steps += [f"Hover({spot(i / 29)})" for i in range(30)]
        steps += [
            "Release",
            "MeasureEnd",
            "Wait(5)",
            'ExpectValue("undo-steps", 1.0)',
            *held,
            'MeasureStart("undo")',
            'Key("Ctrl+Z")',
            "Wait(2)",
            "MeasureEnd",
            'ExpectValue("undo-steps", 0.0)',
            *held,
            'Custom("bench-made at the end")',
        ]
        # Zoomed in from the whole of it until a part is some tens of pixels across (the
        # more parts, the further), then turned: the view with every part's edges in it.
        closer = max(1, round(math.log(max(parts, 1) ** (1 / 3) / 8 + 1) / math.log(1.3)))
        steps += ['Key("F")', "Wait(20)"]
        steps += [f"Scroll({view(0.5, 0.5)}, 3)" for _ in range(closer)]
        steps += ["Wait(40)", 'MeasureStart("near")', f'PressWith("right", {view(0.35, 0.5)})']
        steps += [f"Hover({view(x, y)})" for x, y in moves(40, 0.35, 0.5, 0.65, 0.42)]
        steps += ['ReleaseWith("right")', "MeasureEnd"]
    return wrap(steps, timeout)


def wrap(steps, timeout):
    body = "".join(f"        {s},\n" for s in steps)
    return f'Scenario(\n    start: Some("document"),\n    timeout: {timeout},\n    steps: [\n{body}    ],\n)\n'


def run(binary, work, label, commands, args, studio):
    """Runs one size. Returns its numbers, with "stopped" naming where it gave up."""
    result = run_once(binary, work, label, commands, args, studio)
    if commands[0] and "stopped" not in result:
        times = run_once(binary, work, label + " times", (commands[0], None), args, studio)
        result["bench"].update(times["bench"])
        result["seconds"] += times["seconds"]
    # The same again with the app saying what its slow frames were spent on (runs of their
    # own: timing every system costs a fifth of each frame).
    if args.profile and "stopped" not in result:
        again = run_once(binary, work, label + " profile", commands, args, studio, profile=True)
        result["spent"] = again.get("spent", {})
        result["seconds"] += again["seconds"]
    # And with nothing drawn: what is left is what the app computes, the rest is the GPU's.
    if args.gpu_cost and not args.no_gpu and "stopped" not in result:
        bare = run_once(binary, work, label + " not drawn", commands, args, studio, no_gpu=True)
        result["not_drawn"] = bare["perf"]
        result["seconds"] += bare["seconds"]
    return result


def run_once(binary, work, label, commands, args, studio, profile=False, no_gpu=False):
    case = work / label
    (case / "scenarios").mkdir(parents=True)
    mated = bool(args.mates) and not studio
    at = None if studio else aim(args.size, args.kinds, args.nest)
    reach = 600.0 if studio else across(args.size, args.nest)
    (case / "scenarios" / "bench.ron").write_text(
        scenario(commands, args.step_timeout, studio, mated, at, reach, args.perspective, args.size)
    )
    cmd = [str(binary), "--headless", "--scenario", "bench", "--out", str(case / "out")]
    cmd += ["--data-dir", str(case / "data"), "--window-size", args.window]
    if args.no_gpu or no_gpu:
        cmd.append("--no-gpu")
    env = dict(os.environ, CADRS_NO_VSYNC="1")
    if profile:
        env.update(CADRS_SLOW_FRAMES=str(args.profile_over), CADRS_FRAME_PROFILE="1")
    started = time.time()
    result = {"label": label, "perf": {}, "bench": {}}
    last = "start"
    # The slow frames since the last stretch ended: [ms, {system: ms}].
    slow = []

    def take(line, log):
        nonlocal last, slow
        log.write(line + "\n")
        line = re.sub(r"\x1b\[[0-9;]*m", "", line)
        if profile:
            if m := SLOW.search(line):
                slow.append([int(m.group(1)), {}])
                return
            if slow and (m := SPENT.match(line)):
                name = m.group(2).split("::")[-1]
                slow[-1][1][name] = slow[-1][1].get(name, 0.0) + float(m.group(1))
                return
        if (m := re.search(r"perf (\S+): frames", line)) and profile:
            # The stretch's slowest frame, and what it was spent on.
            if slow:
                ms, systems = max(slow, key=lambda f: f[0])
                top = sorted(systems.items(), key=lambda kv: -kv[1])[:6]
                result.setdefault("spent", {})[m.group(1)] = {"ms": ms, "frames": len(slow), "systems": top}
            slow = []
        if m := PERF.match(line):
            name, frames = m.group(1), int(m.group(2))
            mean, median, p95, worst = (float(m.group(i)) for i in range(3, 7))
            result["perf"][name] = {
                "frames": frames,
                "mean": mean,
                "median": median,
                "p95": p95,
                "max": worst,
                "total": mean * frames,
            }
            last = name
        elif m := BENCH.match(line):
            result["bench"][m.group(1).strip()] = float(m.group(2))
            last = "bench " + m.group(1).strip()
        elif "scenario failed" in line or "panicked" in line:
            result.setdefault("errors", []).append(line.strip()[:300])

    with open(case / "log.txt", "w") as log:
        proc = subprocess.Popen(
            cmd, cwd=case, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, start_new_session=True
        )
        fd = proc.stdout.fileno()
        os.set_blocking(fd, False)
        pending = b""
        over = False
        reaped = None
        # Read what the app prints as it prints it (the bytes themselves: a line reader keeps
        # what it read ahead to itself), so a run that is stopped still says how far it got.
        while True:
            try:
                chunk = os.read(fd, 65536)
            except BlockingIOError:
                chunk = None
            if chunk:
                pending += chunk
                *lines, pending = pending.split(b"\n")
                for line in lines:
                    take(line.decode("utf-8", "replace"), log)
                continue
            if chunk == b"":
                break
            # (Asked of the system directly, with what the process used: `poll` would reap it
            # and lose that.)
            pid, status, usage = os.wait4(proc.pid, os.WNOHANG)
            if pid:
                reaped = (status, usage)
                break
            if time.time() - started > args.budget:
                over = True
                break
            time.sleep(0.05)
        if over:
            # The app and the kernel process it started.
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            result["stopped"] = f"over the {args.budget:.0f} s budget after {last!r}"
        if pending:
            take(pending.decode("utf-8", "replace"), log)
        # This run's own peak (KiB on Linux), as the system counted it for the process.
        status, usage = reaped or os.wait4(proc.pid, 0)[1:]
        proc.returncode = os.waitstatus_to_exitcode(status)
    result["seconds"] = time.time() - started
    result["peak_rss_mb"] = usage.ru_maxrss / 1024
    if proc.returncode != 0 and "stopped" not in result:
        result["stopped"] = f"exit code {proc.returncode} after {last!r}"
    return result


def value(result, name):
    """The number judged against the limit for one stretch (ms), or None if it wasn't reached."""
    p = result["perf"].get(name)
    return None if p is None else p[JUDGED.get(name, "p95")]


def available_mb():
    try:
        for line in Path("/proc/meminfo").read_text().splitlines():
            if line.startswith("MemAvailable:"):
                return int(line.split()[1]) / 1024
    except OSError:
        pass
    return None


def needed_mb(done):
    """What the next size is likely to need, from the two before it: what a run needs with
    nothing in it, plus as much again per instance as the last ones did. None if unknown."""
    sized = [(n, r["peak_rss_mb"]) for n, r in done if "stopped" not in r]
    if len(sized) < 2:
        return None
    (n0, m0), (n1, m1) = sized[-2], sized[-1]
    each = max(0.0, (m1 - m0) / max(1, n1 - n0))
    return lambda n: m1 + each * (n - n1)


def count(n):
    """A count as a person reads it: 12, 3.4 k, 5.6 M."""
    if n is None:
        return ""
    for unit, size in (("M", 1e6), ("k", 1e3)):
        if n >= size:
            return f"{n / size:.1f} {unit}"
    return f"{n:.0f}"


def table(results, names):
    drawn = any("drawn after open" in r["bench"] for r in results)
    head = ["size", "shown"] + names + ["peak RSS", "stored", "wall"]
    if drawn:
        head[-1:-1] = ["drawn", "GPU buffers"]
    rows = [head, ["---"] * len(head)]
    for r in results:
        cells = [r["label"], f'{int(r["bench"].get("shown", 0)):,}' if "shown" in r["bench"] else ""]
        for n in names:
            v = value(r, n)
            if v is None:
                cells.append("—")
                continue
            text = f"{v / 1000:.1f} s" if v >= 1000 else f"{v:.1f} ms"
            cells.append(text if v <= LIMITS[n] else f"**{text}**")
        rss = r.get("peak_rss_mb")
        cells.append(f"{rss / 1024:.1f} GB" if rss and rss >= 1024 else (f"{rss:.0f} MB" if rss else ""))
        size = r["bench"].get("save size")
        cells.append(f"{size:.1f} MB" if size is not None else "")
        if drawn:
            triangles = r["bench"].get("drawn after open")
            cells.append(count(triangles) + " tri" if triangles is not None else "")
            buffers = r["bench"].get("buffers after open")
            cells.append(f"{buffers:.1f} MB" if buffers is not None else "")
        cells.append(f'{r["seconds"]:.0f} s' + (" ✗" if "stopped" in r else ""))
        rows.append(cells)
    return "\n".join("| " + " | ".join(c) + " |" for c in rows)


def spent(results):
    """Each stretch's slowest frame and what it was spent on (--profile)."""
    lines = []
    for r in results:
        if not r.get("spent"):
            continue
        lines += ["", f"{r['label']}: the slowest frame of each stretch (with every system timed), and its systems:", ""]
        for stretch, s in r["spent"].items():
            systems = ", ".join(f"{name} {ms:.0f} ms" for name, ms in s["systems"])
            lines.append(f"- {stretch}: {s['ms']} ms ({s['frames']} slow frames): {systems}")
    return lines


def not_drawn(results, names):
    """The frames with nothing drawn beside the frames as drawn (--gpu-cost)."""
    rows = []
    for r in results:
        bare = r.get("not_drawn")
        if not bare:
            continue
        cells = [r["label"]]
        for n in names:
            if n not in bare or value(r, n) is None:
                cells.append("—")
                continue
            a, b = value(r, n), bare[n][JUDGED.get(n, "p95")]
            cells.append(f"{a:.1f} → {b:.1f} ms")
        rows.append(cells)
    if not rows:
        return []
    head = ["size"] + names
    out = [head, ["---"] * len(head)] + rows
    return ["", "Drawn → not drawn (what is left is the app's own work; the difference is the drawing's):", ""] + [
        "| " + " | ".join(c) + " |" for c in out
    ]


def limits(results, names, sizes):
    """For each stretch, the largest size (of those run, in order) that stayed inside its limit."""
    out = {}
    for n in names:
        best = None
        for size, r in zip(sizes, results):
            v = value(r, n)
            if v is None or v > LIMITS[n]:
                break
            best = size
        out[n] = best
    return out


def export(binary, folder, sizes, args):
    """Writes each size's document as a .cadrs file: the assembly the benchmark measures, to
    open by hand (`cadrs <file>`)."""
    folder.mkdir(parents=True, exist_ok=True)
    for n in sizes:
        spec = f"{n} kinds={args.kinds}" + (f" nest={args.nest}" if args.nest else "")
        spec += f" holes={args.part_holes}" if args.part_holes else ""
        spec += f" mates={args.mates}" if args.mates else ""
        name = f"assembly-{n}" + (f"-nest{args.nest}" if args.nest else "")
        name += (f"-holes{args.part_holes}" if args.part_holes else "") + (f"-{args.mates.replace(':', '')}" if args.mates else "")
        target = folder / f"{name}.cadrs"
        work = folder / f".{name}"
        shutil.rmtree(work, ignore_errors=True)
        (work / "scenarios").mkdir(parents=True)
        steps = ['WaitFor("document-shell")', f"SetTimeout({args.step_timeout})", f'Custom("bench-export {target} {spec}")', "Wait(3)"]
        (work / "scenarios" / "export.ron").write_text(wrap(steps, args.step_timeout))
        cmd = [str(binary), "--headless", "--no-gpu", "--scenario", "export", "--out", str(work / "out"), "--data-dir", str(work / "data")]
        done = subprocess.run(cmd, cwd=work, capture_output=True, text=True)
        shutil.rmtree(work, ignore_errors=True)
        if target.exists():
            print(f"{target}  ({target.stat().st_size / 1e6:.1f} MB)   open it: {binary} {target}")
        else:
            print(f"{n:,}: not written (is {binary} built from this branch? cargo build -r)\n{done.stdout[-600:]}")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument(
        "--sizes",
        default="100,300,1000,3000,10000,30000,100000,300000,1000000",
        help="instance counts (parts, with --studio)",
    )
    ap.add_argument("--part-holes", type=int, default=0, help="small holes through every part (0-15): parts of thousands of triangles")
    ap.add_argument("--mates", default="", help="mates between a flat assembly's instances: chain:<length> or loops")
    ap.add_argument("--profile", action="store_true", help="run each size again, timing every system: what the slowest frames were spent on")
    ap.add_argument("--profile-over", type=int, default=20, help="with --profile: frames slower than this (ms) are listed")
    ap.add_argument("--perspective", action="store_true", help="the view in perspective (parts near the eye are large, far ones small)")
    ap.add_argument("--gpu-cost", action="store_true", help="run each size again with nothing drawn, to set the drawing's cost apart")
    ap.add_argument("--kinds", type=int, default=6, help="how many different parts (1-6)")
    ap.add_argument("--nest", type=int, default=0, help="instances per module (0: a flat assembly)")
    ap.add_argument("--studio", action="store_true", help="Part Studios of that many parts instead")
    ap.add_argument("--holes", type=int, default=4, help="with --studio: holes per part (2 features each)")
    ap.add_argument("--budget", type=float, default=300.0, help="seconds one size may take in all")
    ap.add_argument("--step-timeout", type=float, default=120.0, help="seconds one step may take")
    ap.add_argument("--window", default="1600x1000")
    ap.add_argument("--no-gpu", action="store_true", help="draw nothing (what the app computes, without the GPU)")
    ap.add_argument("--keep-going", action="store_true", help="run the larger sizes after one has stopped")
    ap.add_argument("--any-memory", action="store_true", help="run a size even if it looks too big for this computer's memory")
    ap.add_argument("--build", action="store_true", help="cargo build -r first")
    ap.add_argument("--bin", default=str(ROOT / "target/release/cadrs"))
    ap.add_argument("--out", default=None, help="where the results go: a new or empty folder (default target/benchmark/<time>)")
    ap.add_argument("--export", default=None, metavar="DIR", help="write each size's document into DIR as a .cadrs file, and measure nothing")
    args = ap.parse_args()

    if args.build:
        subprocess.run(["cargo", "build", "-r"], cwd=ROOT, check=True)
    binary = Path(args.bin)
    if not binary.exists():
        sys.exit(f"{binary} isn't built: cargo build -r (or --build)")
    sizes = [int(s.replace("_", "")) for s in args.sizes.split(",") if s]
    if args.export:
        return export(binary, Path(args.export).resolve(), sizes, args)
    work = Path(args.out).resolve() if args.out else ROOT / "target/benchmark" / time.strftime("%Y%m%d-%H%M%S")
    # Only ever a folder of this tool's own is emptied.
    if work.exists() and any(work.iterdir()):
        if not (work / "results.json").exists():
            sys.exit(f"{work} has other things in it: give a new or empty folder")
        shutil.rmtree(work)
    work.mkdir(parents=True, exist_ok=True)

    names = ["open", "idle", "orbit", "hover"] + (["edit"] if args.studio else ["select", "drag", "undo", "near"])
    results, done = [], []
    for n in sizes:
        if args.studio:
            commands = (None, f"bench-studio {n} holes={args.holes}")
        else:
            spec = f"{n} kinds={args.kinds}" + (f" nest={args.nest}" if args.nest else "")
            spec += f" holes={args.part_holes}" if args.part_holes else ""
            spec += f" mates={args.mates}" if args.mates else ""
            commands = (f"bench-times {spec}", f"bench-assembly {spec}")
        print(f"{n:>10,} … ", end="", flush=True)
        # A size that won't fit this computer isn't started: it would take the desktop down
        # with it long before it failed.
        need, free = needed_mb(done), available_mb()
        if need and free and need(n) > free * 0.9 and not args.any_memory:
            print(f"not run: about {need(n) / 1024:.0f} GB needed, {free / 1024:.0f} GB free (--any-memory runs it)")
            results.append(
                {
                    "label": f"{n:,}",
                    "perf": {},
                    "bench": {},
                    "seconds": 0.0,
                    "peak_rss_mb": None,
                    "stopped": f"not run: about {need(n) / 1024:.0f} GB needed",
                }
            )
            break
        args.size = n
        r = run(binary, work, f"{n:,}", commands, args, args.studio)
        results.append(r)
        done.append((n, r))
        print(r.get("stopped") or f'{r["seconds"]:.0f} s')
        for e in r.get("errors", []):
            print("           ", e)
        if "stopped" in r and not args.keep_going:
            break

    found = limits(results, names, sizes)
    lines = [
        "",
        table(results, names),
        "",
        "Bold is over the limit. Frames: p95 of the stretch; select, undo and edit: the frame that did it; open: all of it.",
        "",
        "Largest size inside each limit (of the sizes run):",
    ]
    for n in names:
        limit = f"{LIMITS[n] / 1000:.0f} s" if LIMITS[n] >= 1000 else f"{LIMITS[n]:.1f} ms"
        lines.append(f"- {n} (≤ {limit}): " + (f"{found[n]:,}" if found[n] else "none"))
    for r in results:
        if "stopped" in r:
            lines.append(f"\n{r['label']}: {r['stopped']}")
    lines += not_drawn(results, names)
    lines += spent(results)
    report = "\n".join(lines)
    print(report)
    (work / "results.md").write_text(report + "\n")
    (work / "results.json").write_text(
        json.dumps({"args": vars(args), "limits": LIMITS, "results": results, "largest": found}, indent=2)
    )
    print(f"\n{work}/results.md")


if __name__ == "__main__":
    main()
