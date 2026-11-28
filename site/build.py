#!/usr/bin/env python3
"""Builds the project site (https://cadrs.net) into a folder of static files.

Usage: build.py <out dir>

One page, `index.html`, written once for each language in `locales/`: English at the root, the
others in a folder of their own (`/de/`, `/pt-BR/`, ...), each a complete page that works
without scripts. `site.js` sends a first-time visitor at the root to their browser's language,
and remembers the one they choose from the language menu instead.

In the template, `{{key}}` is a string of the page's language (English where a translation has
none), `{{shot:name:alt key}}` a screenshot in both themes (`images/<name>-light.webp` and
`-dark.webp`, or `<name>.webp` alone; a moving one has `<name>-still-*.webp` too), `{{icon:name}}` one of cadrs_icons' drawings, and
`{{charts}}` the kernel rankings in `rankings.json` (`rankings.py` fetches them).

The browser build of the app (`app/`) and the documentation (`docs/`) are put beside these
files by `.github/workflows/pages.yml`.
"""

import html
import json
import re
import shutil
import struct
import sys
from pathlib import Path

SITE = Path(__file__).resolve().parent
ROOT = SITE.parent
DEFAULT = "en"
REPOSITORY = "https://github.com/rvdende/cadrs"
BENCH = "https://brepbench.org"
CONFORMANCE = "https://springcraft-ai.github.io/brep-conformance/"


def locales():
    found = {p.stem: json.loads(p.read_text()) for p in sorted((SITE / "locales").glob("*.json"))}
    english = found[DEFAULT]
    for lang, strings in found.items():
        unknown = set(strings) - set(english)
        if unknown:
            sys.exit(f"locales/{lang}.json: keys en.json doesn't have: {sorted(unknown)}")
        for key, text in strings.items():
            if set(re.findall(r"\{\w+\}", text)) != set(re.findall(r"\{\w+\}", english[key])):
                sys.exit(f"locales/{lang}.json: {key} has other placeholders than en.json's")
    return found


def webp_size(path):
    """A WebP image's width and height, read from its header."""
    data = path.read_bytes()[:40]
    kind = data[12:16]
    if kind == b"VP8 ":
        w, h = struct.unpack("<HH", data[26:30])
        return w & 0x3FFF, h & 0x3FFF
    if kind == b"VP8L":
        bits = struct.unpack("<I", data[21:25])[0]
        return (bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1
    if kind == b"VP8X":
        return (
            int.from_bytes(data[24:27], "little") + 1,
            int.from_bytes(data[27:30], "little") + 1,
        )
    sys.exit(f"{path}: not a WebP image")


def shot(name, alt, base, eager):
    images = SITE / "images"
    light, dark = images / f"{name}-light.webp", images / f"{name}-dark.webp"
    if not light.exists():
        light = dark = images / f"{name}.webp"
    if not light.exists():
        sys.exit(f"images/{name}-light.webp (or {name}.webp) is missing")
    width, height = webp_size(light)
    source = ""
    # A moving picture's first frame, for a visitor who asked for less motion.
    if (images / f"{name}-still-light.webp").exists():
        still = "(prefers-reduced-motion: reduce)"
        source += (
            f'<source srcset="{base}images/{name}-still-dark.webp" '
            f'media="{still} and (prefers-color-scheme: dark)">'
            f'<source srcset="{base}images/{name}-still-light.webp" media="{still}">'
        )
    if dark != light:
        source += (
            f'<source srcset="{base}images/{dark.name}" media="(prefers-color-scheme: dark)">'
        )
    loading = "eager" if eager else "lazy"
    return (
        f'<a class="shot" href="{base}images/{light.name}"><picture>{source}'
        f'<img src="{base}images/{light.name}" width="{width}" height="{height}" '
        f'alt="{html.escape(alt)}" loading="{loading}" decoding="async"></picture></a>'
    )


def icon(name):
    svg = (ROOT / "crates/cadrs_icons/icons" / f"{name}.svg").read_text()
    svg = svg.replace("#262626", "currentColor").replace(' width="24" height="24"', "")
    return svg.replace("<svg ", '<svg aria-hidden="true" ', 1).strip()


def duration(ms):
    """5.57 ms, 127 ms, 1.10 s: three figures."""
    value, unit = (ms / 1000, "s") if ms >= 1000 else (ms, "ms")
    digits = 2 if value < 10 else 1 if value < 100 else 0
    return f"{value:.{digits}f}\u202f{unit}"


def chart(title, caption, link_text, url, board, t):
    """A benchmark's kernels that have a speed (`rankings.py`: those passing over half its
    cases), fastest first: the bar is the kernel's speed beside the fastest's, then its median
    time and the share of the cases it passes."""
    total = board["cases"]
    kernels = sorted((k for k in board["kernels"] if "ms" in k), key=lambda k: k["ms"])
    fastest = kernels[0]["ms"]
    rows = []
    for rank, kernel in enumerate(kernels, 1):
        name = html.escape(kernel["name"])
        mine = ' class="mine"' if kernel["name"] == "cadrs" else ""
        rows.append(
            f'<li{mine}><span class="rank">{rank}</span><span class="kernel">{name}</span>'
            f'<span class="bar" style="--speed:{fastest / kernel["ms"]:.4f}"></span>'
            f'<span class="value">{duration(kernel["ms"])}</span>'
            f'<span class="share">{100 * kernel["pass"] / total:.1f}%</span></li>'
        )
    caption = html.escape(
        caption.format(cases=f"{total:,}".replace(",", "\u202f"), suite=board.get("suite", ""))
    )
    return (
        f'<figure class="chart"><figcaption><h3><a href="{url}">{html.escape(title)}</a></h3>'
        f"<p>{caption}</p></figcaption><ol>{''.join(rows)}</ol>"
        f'<p class="links"><a href="{url}">{html.escape(link_text)}</a></p></figure>'
    )


def release():
    cargo = (ROOT / "Cargo.toml").read_text()
    return "v" + re.search(r'^version = "(.+)"$', cargo, re.M).group(1)


def render(template, lang, strings, names, rankings):
    t = {key: strings[lang].get(key, text) for key, text in strings[DEFAULT].items()}
    base = "" if lang == DEFAULT else "../"
    path = "" if lang == DEFAULT else f"{lang}/"

    def href(code):
        return base + ("" if code == DEFAULT else f"{code}/") or "./"

    alternates = "\n".join(
        f'<link rel="alternate" hreflang="{code}" href="https://cadrs.net/{"" if code == DEFAULT else code + "/"}">'
        for code in names
    ) + '\n<link rel="alternate" hreflang="x-default" href="https://cadrs.net/">'
    def current(code):
        return ' aria-current="true"' if code == lang else ""

    languages = "\n".join(
        f'      <li><a href="{href(code)}" lang="{code}" hreflang="{code}" data-lang="{code}"'
        f'{current(code)}>{html.escape(name)}</a></li>'
        for code, name in names.items()
    )
    charts = "\n".join(
        [
            chart(t["bench_title"], t["bench_caption"], t["bench_link"], BENCH, rankings["brep_bench"], t),
            chart(t["conf_title"], t["conf_caption"], t["conf_link"], CONFORMANCE, rankings["brep_conformance"], t),
        ]
    )
    head_script = (SITE / "head.js").read_text().strip()
    head_script = head_script.replace("LANGUAGES", json.dumps(list(names))).replace(
        "PAGE", json.dumps(lang)
    )
    special = {
        "lang": lang,
        "base": base,
        "path": path,
        "home": href(lang),
        "alternates": alternates,
        "languages": languages,
        "charts": charts,
        "head_script": head_script,
        "release": release(),
        "rankings_updated": html.escape(t["rankings_updated"].format(date=rankings["updated"])),
    }

    def fill(match):
        key = match.group(1)
        if key.startswith("shot:"):
            _, name, alt, *rest = key.split(":")
            return shot(name, t[alt], base, bool(rest))
        if key.startswith("icon:"):
            return icon(key[5:])
        if key in special:
            return special[key]
        if key not in t:
            sys.exit(f"index.html: no string {key}")
        return html.escape(t[key])

    return re.sub(r"\{\{([^}]+)\}\}", fill, template)


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    out = Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    strings = locales()
    names = {lang: s["name"] for lang, s in strings.items()}
    rankings = json.loads((SITE / "rankings.json").read_text())
    template = (SITE / "index.html").read_text()
    for lang in strings:
        folder = out if lang == DEFAULT else out / lang
        folder.mkdir(exist_ok=True)
        (folder / "index.html").write_text(render(template, lang, strings, names, rankings))
    for name in ("site.css", "site.js"):
        shutil.copy(SITE / name, out / name)
    for folder in ("images", "fonts"):
        shutil.copytree(SITE / folder, out / folder, dirs_exist_ok=True)
    shutil.copy(ROOT / "assets/icons/cadrs.png", out / "cadrs.png")
    print(f"{out}: {len(strings)} languages ({', '.join(strings)})")


if __name__ == "__main__":
    main()
