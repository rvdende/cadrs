# The cadrs site

<https://cadrs.net>: what cadrs is, the downloads, and the ways into the app in the browser
(`/app/`), the documentation (`/docs/`) and GitHub. Static files, made by one Python script with
no dependencies.

- `index.html`: the page's template. `build.py` writes it once for each language in `locales/`:
  English at the root, the others in a folder of their own (`/de/`, `/pt-BR/`, ...), each a
  whole page that works without scripts.
- `locales/<language>.json`: the page's strings, in the app's twelve languages
  (`crates/cadrs_ui/locales`). `en.json` has every key; a key another language lacks shows in
  English. The app's own words for its tools are the ones to use.
- `head.js`, `site.js`: a first-time visitor at the root goes to their browser's language; a
  language picked from the menu is remembered instead. The first download button becomes the
  visitor's own system's.
- `site.css`: the app's colours, corners and font (Inter, in `fonts/`, made from
  `assets/fonts` with `pyftsubset`), light or dark by the visitor's system.
- `images/`: the screenshots and the three moving pictures (`tour`, at the top; `cam`; `arm`),
  each an animated WebP for the light and the dark theme with its first frame as a still for a
  visitor who asked for less motion; `tour.gif` is the README's. `screenshots.sh` takes them.
- `social/`: the repository's social preview on GitHub (the picture Explore and link previews
  show): `banner.html`, made from the dark screenshots in `images/`, and `render.sh`, which
  draws it to `preview.png` (1280×640). GitHub has no API for it: upload `preview.png` in the
  repository's Settings › General › Social preview. Not part of the built site.
- `rankings.json`: the numbers of the two kernel charts, fetched by `rankings.py` from
  [brep-bench](https://brepbench.org) and
  [brep-conformance](https://springcraft-ai.github.io/brep-conformance/): the median time of a
  case the kernel passes, for the kernels that pass more than half the cases. The Pages
  workflow fetches them again on every deploy; the copy here is what a local build shows.

## Build it

```sh
python3 site/build.py target/site
python3 -m http.server -d target/site      # http://localhost:8000
```

`.github/workflows/pages.yml` does the same on every push to main that passes CI, and puts the
browser build of the app at `app/` and the documentation at `docs/`. CI's "Docs" job builds the
page for every pull request.

## New screenshots

```sh
cargo build -r
site/screenshots.sh
```

runs the scenarios named in `screenshots.sh` in the light and the dark theme (they need a GPU)
and writes the images. `site/screenshots.sh tour cam` takes only those. The scenarios are
`scenarios/site_screenshots.ron` (the benchcad case 1 part: `tour` and the sketch),
`scenarios/site_cam.ron` (the 5-axis mill cutting: `cam`), `site/assembly.ron` (the AR4 robot
arm moved by its joints: `arm`) and, for the rest, scenarios the tests already have.

The robot's document isn't in the repository. `arm` is taken only where
`fixtures/ar4_mk2.cadrs` is: a copy of the document's `document.ron` from the data folder
(`~/.local/share/cadrs/documents/<id>/`). Without it the committed images stay as they are.

## A new language

Add `locales/<code>.json` with a `name` (the language's own name) and the translated strings.
The page, its entry in the language menu and its `hreflang` links follow from the file.
