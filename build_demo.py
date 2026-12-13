#!/usr/bin/env python3
"""Generate the GitHub Pages demo site in demo/ from democonfig.toml.

Each entry may set `size` (px, default 80) for the shaped output.
Writes demo/index.html and copies the fonts, any images referenced by the
descriptions, and the harfrust-demo-js library (build it first with
harfrust-demo-js/build.sh) into demo/. demo/style.css and demo/demo.js are
hand-written and left alone.

Requires: pip install markdown
"""
import html
import re
import shutil
import sys
import unicodedata
from pathlib import Path

import markdown

try:
    import tomllib
except ImportError:  # Python < 3.11
    import tomli as tomllib

ROOT = Path(__file__).resolve().parent
SITE = ROOT / "demo"
LIBRARY = ROOT / "harfrust-demo-js"
LIBRARY_FILES = ["harfrust-demo.js", "harfrust-wasm-pkg"]
IMG_SRC = re.compile(r'(<img[^>]*\ssrc=")([^"]+)(")')


def is_rtl(text):
    for char in text:
        bidi = unicodedata.bidirectional(char)
        if bidi in ("R", "AL"):
            return True
        if bidi == "L":
            return False
    return False


def copy(src, dest):
    dest.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(src, dest)


def copy_library():
    target = SITE / "harfrust-demo-js"
    shutil.rmtree(target, ignore_errors=True)
    target.mkdir(parents=True)
    for name in LIBRARY_FILES:
        src = LIBRARY / name
        if not src.exists():
            sys.exit(f"{src} is missing; run harfrust-demo-js/build.sh first")
        if src.is_dir():
            shutil.copytree(src, target / name, ignore=shutil.ignore_patterns(".gitignore"))
        else:
            shutil.copy2(src, target / name)


def render_description(key, text):
    body = markdown.markdown(text, extensions=["sane_lists"])

    def fix_image(match):
        src = match.group(2)
        if re.match(r"^(?:[a-z]+:|/|#)", src):
            return match.group(0)
        source = ROOT / src
        if not source.exists():
            sys.exit(f"[{key}] image {src} not found")
        copy(source, SITE / "images" / key / source.name)
        return f"{match.group(1)}images/{key}/{html.escape(source.name)}{match.group(3)}"

    return IMG_SRC.sub(fix_image, body)


def main():
    config = tomllib.loads((ROOT / "democonfig.toml").read_text(encoding="utf-8"))
    for stale in ("fonts", "images"):
        shutil.rmtree(SITE / stale, ignore_errors=True)

    faces, nav, sections = [], [], []
    for key, entry in config.items():
        font = ROOT / entry["font"]
        if not font.exists():
            sys.exit(f"[{key}] font {font} not found")
        family = f"demo-{key}"
        copy(font, SITE / "fonts" / key / font.name)
        faces.append(
            f'@font-face {{ font-family: "{family}"; '
            f'src: url("fonts/{key}/{html.escape(font.name)}") format("truetype"); }}'
        )
        title = html.escape(entry["title"])
        sample = entry["sampletext"]
        direction = ' dir="rtl"' if is_rtl(sample) else ""
        nav.append(f'<li><a href="#{key}">{title}</a></li>')
        sections.append(f"""
      <section class="demo" id="{key}">
        <h2><a class="anchor" href="#{key}">{title}</a></h2>
        <div class="tester" id="tester-{key}"{direction}
             style="font-size: {entry.get("size", 80)}px"
             data-text="{html.escape(sample)}" data-family="{family}"></div>
        <div class="description">{render_description(key, entry["description"])}</div>
        <p class="font-link"><a href="fonts/{key}/{html.escape(font.name)}" download>Download font</a></p>
      </section>""")

    copy_library()
    page = f"""<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <title>HarfBuzz WASM Shaper Demonstrations</title>
    <link rel="stylesheet" href="style.css" />
    <style>
      {"\n      ".join(faces)}
    </style>
  </head>
  <body>
    <nav class="sidebar" aria-label="Demonstrations">
      <h1><a href="#top">WASM Shaper Demos</a></h1>
      <ol>
        {"\n        ".join(nav)}
      </ol>
      <p class="source"><a href="https://github.com/harfbuzz/harfbuzz-wasm-examples">Source on GitHub</a></p>
    </nav>
    <main id="top">
      <header class="intro">
        <h1>Harfbuzz WASM Shaper Demonstrations</h1>
        <p>
          Each font below carries its own shaping engine as WebAssembly, run
          here in the browser by <a href="https://github.com/harfbuzz/harfrust">HarfRust</a>.
          Type in any box to try the font; fonts with variable axes get sliders.
          To write your own, read the
          <a href="https://github.com/harfbuzz/harfbuzz/blob/main/docs/wasm-shaper.md">WASM shaper docs</a>.
          This is an experimental technology: don't expect to use it in production.
        </p>
      </header>
      {"".join(sections)}
    </main>
    <noscript>This site needs JavaScript to run the WebAssembly shapers.</noscript>
    <script type="module" src="demo.js"></script>
  </body>
</html>
"""
    (SITE / "index.html").write_text(page, encoding="utf-8")
    print(f"Wrote {SITE / 'index.html'} with {len(sections)} demos")


if __name__ == "__main__":
    main()
