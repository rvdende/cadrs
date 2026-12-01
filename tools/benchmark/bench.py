#!/usr/bin/env python3
"""Finds where cadrs stops being usable as a document grows (issue 400).

Runs the real app, headless, on assemblies (or Part Studios) of growing size, does in each
what a person does (opens it, lets it sit, turns the view, moves the pointer over it, picks a
part, drags one, undoes), and reports how long every frame of each took, how much memory the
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
import resource
import shutil
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

# What a person will put up with (ms): a frame while nothing happens, while the view turns
# and while the pointer moves; and one action from the press to the picture that shows it.
LIMITS = {
    "idle": 16.7,
    "orbit": 33.4,
    "hover": 50.0,
    "select": 250.0,
    "drag": 50.0,
    "undo": 1000.0,
    "open": 10000.0,
}

# The frames that count for each: a typical one where every frame should be quick (p95, so
# one slow frame in a turn doesn't hide), the whole of it where one press is one piece of work.
WHOLE = {"select", "undo", "open"}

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


def scenario(command, timeout, studio):
    """The scenario: open the document, then one measured stretch per thing a person does."""
    view = lambda x, y: f'ui_at("viewport-area", {x:.3f}, {y:.3f})'
    steps = [
        'WaitFor("document-shell")',
        f"SetTimeout({timeout})",
        'MeasureStart("open")',
        f'Custom("{command}")',
        "Wait(3)",
        "MeasureEnd",
        # All of it in view.
        'Key("F")',
        "Wait(10)",
        'MeasureStart("idle")',
        "Wait(60)",
        "MeasureEnd",
        'MeasureStart("orbit")',
        f'PressWith("right", {view(0.35, 0.5)})',
    ]
    steps += [f"Hover({view(x, y)})" for x, y in moves(40, 0.35, 0.5, 0.65, 0.42)]
    steps += [
        'ReleaseWith("right")',
        "MeasureEnd",
        "Wait(20)",
        'MeasureStart("hover")',
    ]
    steps += [f"Hover({view(x, y)})" for x, y in moves(40, 0.3, 0.35, 0.7, 0.65)]
    steps += ["MeasureEnd"]
    if not studio:
        steps += [
            'MeasureStart("select")',
            f"Click({view(0.5, 0.5)})",
            "Wait(2)",
            "MeasureEnd",
            'MeasureStart("drag")',
            f"Press({view(0.5, 0.5)})",
        ]
        steps += [f"Hover({view(x, y)})" for x, y in moves(30, 0.5, 0.5, 0.58, 0.44)]
        steps += [
            "Release",
            "MeasureEnd",
            "Wait(5)",
            'MeasureStart("undo")',
            'Key("Ctrl+Z")',
            "Wait(2)",
            "MeasureEnd",
        ]
    body = "".join(f"        {s},\n" for s in steps)
    return f'Scenario(\n    start: Some("document"),\n    timeout: {timeout},\n    steps: [\n{body}    ],\n)\n'


def run(binary, work, label, command, args, studio):
    """Runs one size. Returns its numbers, with "stopped" naming where it gave up."""
    case = work / label
    (case / "scenarios").mkdir(parents=True)
    (case / "scenarios" / "bench.ron").write_text(scenario(command, args.step_timeout, studio))
    cmd = [str(binary), "--headless", "--scenario", "bench", "--out", str(case / "out")]
    cmd += ["--data-dir", str(case / "data"), "--window-size", args.window]
    if args.no_gpu:
        cmd.append("--no-gpu")
    env = dict(os.environ, CADRS_NO_VSYNC="1")
    before = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss
    started = time.time()
    result = {"label": label, "perf": {}, "bench": {}}
    last = "start"
    with open(case / "log.txt", "w") as log:
        proc = subprocess.Popen(
            cmd, cwd=case, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True
        )
        try:
            # (Read as it runs, so a run that is killed still says how far it got.)
            import selectors

            sel = selectors.DefaultSelector()
            sel.register(proc.stdout, selectors.EVENT_READ)
            while True:
                left = args.budget - (time.time() - started)
                if left <= 0:
                    raise subprocess.TimeoutExpired(cmd, args.budget)
                if not sel.select(timeout=min(left, 1.0)):
                    if proc.poll() is not None:
                        break
                    continue
                line = proc.stdout.readline()
                if not line:
                    break
                log.write(line)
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
            proc.wait(timeout=30)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
            result["stopped"] = f"over the {args.budget:.0f} s budget after {last!r}"
    result["seconds"] = time.time() - started
    # The largest any child has needed so far (KiB on Linux): this run's, if it is the largest.
    peak = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss
    result["peak_rss_mb"] = peak / 1024 if peak > before else None
    if proc.returncode not in (0, None) and "stopped" not in result:
        result["stopped"] = f"exit code {proc.returncode} after {last!r}"
    return result


def value(result, name):
    """The number judged against the limit for one stretch (ms), or None if it wasn't reached."""
    p = result["perf"].get(name)
    if p is None:
        return None
    return p["total"] if name in WHOLE else p["p95"]


def table(results, names):
    head = ["size", "shown"] + names + ["peak RSS", "save", "wall"]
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
    ap.add_argument("--build", action="store_true", help="cargo build -r first")
    ap.add_argument("--bin", default=str(ROOT / "target/release/cadrs"))
    ap.add_argument("--out", default=None, help="where the results go (default target/benchmark/<time>)")
    args = ap.parse_args()

    if args.build:
        subprocess.run(["cargo", "build", "-r"], cwd=ROOT, check=True)
    binary = Path(args.bin)
    if not binary.exists():
        sys.exit(f"{binary} isn't built: cargo build -r (or --build)")
    sizes = [int(s.replace("_", "")) for s in args.sizes.split(",") if s]
    work = Path(args.out).resolve() if args.out else ROOT / "target/benchmark" / time.strftime("%Y%m%d-%H%M%S")
    if work.exists():
        shutil.rmtree(work)
    work.mkdir(parents=True)

    names = ["open", "idle", "orbit", "hover"] + ([] if args.studio else ["select", "drag", "undo"])
    results = []
    for n in sizes:
        if args.studio:
            command = f"bench-studio {n} holes={args.holes}"
        else:
            command = f"bench-assembly {n} kinds={args.kinds}" + (f" nest={args.nest}" if args.nest else "")
        print(f"{n:>10,} … ", end="", flush=True)
        r = run(binary, work, f"{n:,}", command, args, args.studio)
        results.append(r)
        print(r.get("stopped") or f'{r["seconds"]:.0f} s')
        for e in r.get("errors", []):
            print("           ", e)
        if "stopped" in r and not args.keep_going:
            break

    text = table(results, names)
    found = limits(results, names, sizes)
    lines = [
        "",
        text,
        "",
        "Bold is over the limit. Frames: p95 of the stretch; open, select and undo: the whole of it.",
        "",
        "Largest size inside each limit:",
    ]
    for n in names:
        limit = f"{LIMITS[n] / 1000:.0f} s" if LIMITS[n] >= 1000 else f"{LIMITS[n]:.1f} ms"
        lines.append(f"- {n} (≤ {limit}): " + (f"{found[n]:,}" if found[n] else "none"))
    report = "\n".join(lines)
    print(report)
    (work / "results.md").write_text(report + "\n")
    (work / "results.json").write_text(
        json.dumps({"args": vars(args), "limits": LIMITS, "results": results, "largest": found}, indent=2)
    )
    print(f"\n{work}/results.md")


if __name__ == "__main__":
    main()
