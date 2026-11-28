#!/usr/bin/env python3
"""Writes rankings.json, the numbers behind the site's two kernel charts, from what the two
benchmarks publish:

- brep-bench (https://brepbench.org): each kernel's `results/<kernel>.json` in
  bmander/brep-bench, its cases with their outcome and the seconds they took.
- brep-conformance (https://springcraft-ai.github.io/brep-conformance/): `reports.json` names
  the leaderboard's run for each kernel on the newest suite, and each report is on the suite's
  CDN. A case passes at the tightest tier (1e-7), as on the suite's own leaderboard.

The charts show speed, for the kernels that pass more than half of a benchmark's cases (a
kernel that does little is quick): the median time of the cases the kernel passes, which is
the speed on brep-conformance's own leaderboard.

Usage: rankings.py [out.json]   (default: rankings.json beside this script)

The Pages workflow runs it on every deploy; the copy in the repository is what a local build
shows, and what a deploy falls back to when a benchmark can't be reached.
"""

import json
import statistics
import sys
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
from pathlib import Path

BENCH_API = "https://api.github.com/repos/bmander/brep-bench/contents/results"
BENCH_RAW = "https://raw.githubusercontent.com/bmander/brep-bench/main/results/"
CONFORMANCE_RAW = "https://raw.githubusercontent.com/springcraft-ai/brep-conformance/main/"
CONFORMANCE_CDN = "https://cdn.springcraft.ai/brep-conformance/reports/"
TIGHTEST = "1e-7"


def fetch(url):
    request = urllib.request.Request(url, headers={"User-Agent": "cadrs-site"})
    with urllib.request.urlopen(request, timeout=60) as response:
        return json.load(response)


def version_key(version):
    return [int(part) if part.isdigit() else part for part in version.replace("-", ".").split(".")]


def speeds(kernels, cases):
    """Adds `ms`, the median time of the cases it passes, to the kernels that pass over half of
    the `cases`. A kernel's `times` are those times in milliseconds; they are taken off every
    kernel."""
    for k in kernels:
        times = k.pop("times")
        if k["pass"] * 2 > cases and times:
            k["ms"] = float(f"{statistics.median(times):.3g}")


def brep_bench():
    names = [f["name"] for f in fetch(BENCH_API) if f["name"].endswith(".json")]
    with ThreadPoolExecutor(8) as pool:
        results = list(pool.map(lambda name: fetch(BENCH_RAW + name), names))
    kernels = [
        {
            "name": r["kernel"],
            "version": r["version"],
            "run": r["run"][:10],
            "pass": r["tally"].get("pass", 0),
            "cases": len(r["cases"]),
            "times": [
                c["seconds"] * 1000
                for c in r["cases"]
                if c["outcome"] == "pass" and c.get("seconds") is not None
            ],
        }
        for r in results
    ]
    kernels.sort(key=lambda k: (-k["pass"], k["name"]))
    cases = max(k["cases"] for k in kernels)
    speeds(kernels, cases)
    return {"cases": cases, "kernels": kernels}


def brep_conformance():
    reports = fetch(CONFORMANCE_RAW + "reports.json")
    runs = {run["run"]: run for run in reports["runs"]}
    suite = max(reports["leaderboard"], key=version_key)
    board = reports["leaderboard"][suite]
    # The suite's run, then the kernels a later run took over.
    chosen = {kernel: board["run"] for kernel in runs[board["run"]]["reports"]}
    chosen.update(board["kernels"])

    def score(item):
        kernel, run = item
        report = fetch(f"{CONFORMANCE_CDN}{run}/{runs[run]['reports'][kernel]['file']}")
        cases = report["cases"]
        times = [
            case["time_ms"]
            for case in cases
            if case["result"] == TIGHTEST and case.get("time_ms") is not None
        ]
        return {
            "name": report["kernel"]["name"],
            "version": report["kernel"]["version"],
            "pass": sum(1 for case in cases if case["result"] == TIGHTEST),
            "cases": len(cases),
            "times": times,
        }

    with ThreadPoolExecutor(8) as pool:
        kernels = list(pool.map(score, chosen.items()))
    kernels.sort(key=lambda k: (-k["pass"] / max(k["cases"], 1), k["name"]))
    cases = max(k["cases"] for k in kernels)
    speeds(kernels, cases)
    return {"suite": suite, "cases": cases, "kernels": kernels}


def main():
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).with_name("rankings.json")
    rankings = {
        "updated": datetime.now(timezone.utc).strftime("%Y-%m-%d"),
        "brep_bench": brep_bench(),
        "brep_conformance": brep_conformance(),
    }
    out.write_text(json.dumps(rankings, indent=1, ensure_ascii=False) + "\n")
    for key in ("brep_bench", "brep_conformance"):
        board = rankings[key]
        print(f"{key}: {len(board['kernels'])} kernels, {board['cases']} cases")
        for k in board["kernels"]:
            speed = f"{k['ms']:g} ms" if "ms" in k else ""
            print(f"  {k['name']:<14} {k['pass']:>5} / {k['cases']:<5} {speed}")

if __name__ == "__main__":
    main()
