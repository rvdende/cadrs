#!/usr/bin/env python3
"""Finds where cadrs stops being usable as a document grows (issue 400).

Runs the real app, headless, on assemblies (or Part Studios) of growing size, does in each
what a person does (opens it, lets it sit, turns the view, moves the pointer over it, picks a
part, drags one, undoes), and reports how long the frames of each took, how much memory the
run needed, and the largest size at which each stays inside its limit.

    tools/benchmark/bench.py                          assemblies of 100 … 1,000,000 instances
    tools/benchmark/bench.py --sizes 1000,50000       those sizes
    tools/benchmark/bench.py --nest 1000              the same parts through nested modules
    tools/benchmark/bench.py --studio --sizes 10,50   Part Studios of that many parts

It needs a release build (`cargo build -r`); `--build` makes one first. Results go to
`target/benchmark/<time>/` as `results.json` and `results.md`, and the table is printed.
See README.md beside this file for what each column means and how the limits are chosen.
"""

import argparse
import json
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
    "hover": 50.0,
    "select": 250.0,
    "drag": 50.0,
    "undo": 1000.0,
    "open": 10000.0,
}

# What is judged of a stretch's frames. Where every frame should be quick: a typical bad one
# (p95, so one slow frame in a turn doesn't hide). Where one press is one piece of work: the
# frame that did it (the slowest). An opening is several frames of work: all of them.
JUDGED = {"select": "max", "undo": "max", "open": "total"}

PERF = re.compile(
    r"^perf (\S+): frames (\d+), mean ([\d.]+) ms, median ([\d.]+) ms, "
    r"p95 ([\d.]+) ms, max ([\d.]+) ms"
)
BENCH = re.compile(r"^bench ([a-z ]+): ([\d.]+) (ms|MB|parts|features)")


def moves(count, x0, y0, x1, y1):
    """Pointer positions from one place of the view to another."""
    return [
        (x0 + (x1 - x0) * i / (count - 1), y0 + (y1 - y0) * i / (count - 1))
        for i in range(count)
    ]


def scenario(commands, timeout, studio):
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
    if not studio:
        steps += [
            'MeasureStart("select")',
            f"Click({view(0.5, 0.5)})",
            "Wait(2)",
            "MeasureEnd",
            'ExpectValue("selected", 1.0)',
            # (Nothing selected: a press on a selected part's triad is another kind of drag.)
            'Key("Escape")',
            "Wait(3)",
            'MeasureStart("drag")',
            f"Press({view(0.5, 0.5)})",
        ]
        steps += [f"Hover({view(x, y)})" for x, y in moves(30, 0.5, 0.5, 0.58, 0.44)]
        steps += [
            "Release",
            "MeasureEnd",
            "Wait(5)",
            'ExpectValue("undo-steps", 1.0)',
            'MeasureStart("undo")',
            'Key("Ctrl+Z")',
            "Wait(2)",
            "MeasureEnd",
            'ExpectValue("undo-steps", 0.0)',
            'Custom("bench-made at the end")',
        ]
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
    return result


def run_once(binary, work, label, commands, args, studio):
    case = work / label
    (case / "scenarios").mkdir(parents=True)
    (case / "scenarios" / "bench.ron").write_text(scenario(commands, args.step_timeout, studio))
    cmd = [str(binary), "--headless", "--scenario", "bench", "--out", str(case / "out")]
    cmd += ["--data-dir", str(case / "data"), "--window-size", args.window]
    if args.no_gpu:
        cmd.append("--no-gpu")
    env = dict(os.environ, CADRS_NO_VSYNC="1")
    started = time.time()
    result = {"label": label, "perf": {}, "bench": {}}
    last = "start"

    def take(line, log):
        nonlocal last
        log.write(line + "\n")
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


def table(results, names):
    head = ["size", "shown"] + names + ["peak RSS", "stored", "wall"]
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
        cells.append(f'{r["seconds"]:.0f} s' + (" ✗" if "stopped" in r else ""))
        rows.append(cells)
    return "\n".join("| " + " | ".join(c) + " |" for c in rows)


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


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--sizes", default="100,1000,10000,100000,1000000", help="instance counts (parts, with --studio)")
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
    args = ap.parse_args()

    if args.build:
        subprocess.run(["cargo", "build", "-r"], cwd=ROOT, check=True)
    binary = Path(args.bin)
    if not binary.exists():
        sys.exit(f"{binary} isn't built: cargo build -r (or --build)")
    sizes = [int(s.replace("_", "")) for s in args.sizes.split(",") if s]
    work = Path(args.out).resolve() if args.out else ROOT / "target/benchmark" / time.strftime("%Y%m%d-%H%M%S")
    # Only ever a folder of this tool's own is emptied.
    if work.exists() and any(work.iterdir()):
        if not (work / "results.json").exists():
            sys.exit(f"{work} has other things in it: give a new or empty folder")
        shutil.rmtree(work)
    work.mkdir(parents=True, exist_ok=True)

    names = ["open", "idle", "orbit", "hover"] + ([] if args.studio else ["select", "drag", "undo"])
    results, done = [], []
    for n in sizes:
        if args.studio:
            commands = (None, f"bench-studio {n} holes={args.holes}")
        else:
            spec = f"{n} kinds={args.kinds}" + (f" nest={args.nest}" if args.nest else "")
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
        "Bold is over the limit. Frames: p95 of the stretch; select and undo: the frame that did it; open: all of it.",
        "",
        "Largest size inside each limit (of the sizes run):",
    ]
    for n in names:
        limit = f"{LIMITS[n] / 1000:.0f} s" if LIMITS[n] >= 1000 else f"{LIMITS[n]:.1f} ms"
        lines.append(f"- {n} (≤ {limit}): " + (f"{found[n]:,}" if found[n] else "none"))
    for r in results:
        if "stopped" in r:
            lines.append(f"\n{r['label']}: {r['stopped']}")
    report = "\n".join(lines)
    print(report)
    (work / "results.md").write_text(report + "\n")
    (work / "results.json").write_text(
        json.dumps({"args": vars(args), "limits": LIMITS, "results": results, "largest": found}, indent=2)
    )
    print(f"\n{work}/results.md")


if __name__ == "__main__":
    main()
