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
- `images/`: the screenshots and the moving picture at the top (`tour-*.webp`; `tour.gif` is
  the README's), taken by `screenshots.sh`.
- `rankings.json`: the numbers of the two kernel charts, fetched by `rankings.py` from
  [brep-bench](https://brepbench.org) and
  [brep-conformance](https://springcraft-ai.github.io/brep-conformance/). The Pages workflow
  fetches them again on every deploy; the copy here is what a local build shows.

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
and writes `images/<name>-light.webp` and `-dark.webp`. To show something else, change the
scenario (`scenarios/site_screenshots.ron` is the site's own) or the list in the script.

## A new language

Add `locales/<code>.json` with a `name` (the language's own name) and the translated strings.
The page, its entry in the language menu and its `hreflang` links follow from the file.
