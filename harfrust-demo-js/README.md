# HarfRust browser demo library

The browser library shapes a CSS font with HarfRust (trying its embedded
WebAssembly shaper first, then OpenType) and draws the result as an inline SVG.
It supports multiple independent demos on one page.

## Use on another site

Build once as described below, then copy `harfrust-demo.js` and the complete
`harfrust-wasm-pkg/` directory next to each other on the site. Serve them, the
page, and the font over HTTP(S); the WASM file must remain beside the generated
JavaScript. No bundler or Rust toolchain is needed on the consuming site.

```html
<style>
  @font-face {
    font-family: "My demo font";
    src: url("./my-font.ttf") format("truetype");
  }
  #example { font-size: 40px; }
</style>

<div id="example" data-text="Hello world"></div>
<script type="module">
  import { addWasmDemo } from "./harfrust-demo.js";

  addWasmDemo("example", "My demo font").catch(console.error);
</script>
```

`addWasmDemo(id, cssFontName, sliders = true)` returns a promise resolving to
`{ input, svg, sliders }`, where `sliders` is an array of range inputs. It
replaces the container's contents with a text input, sliders, SVG and error
display. Set `data-text` for the initial text; otherwise it starts empty. The
container's computed font size controls the SVG size. Set `dir="rtl"` or
`dir="ltr"` on the container to force a direction; otherwise HarfRust guesses.
Style the generated `.harfrust-demo-input`, `.harfrust-demo-sliders`,
`.harfrust-demo-svg` and `.harfrust-demo-error` classes to suit the site.

Pass `false` for no sliders, `true` (or omit the argument) for all axes in font
order, or an array like `["wdth", "wght"]` for selected axes in that order.
Unknown or repeated tags reject the promise. Sliders are always left-to-right with integer steps, regardless of the
container's `dir`. Slider positions are user-space
coordinates and start at their font-defined defaults. Initial loading and
shaping errors reject the promise; later rendering errors are displayed and
logged.

The font is fetched and parsed once per demo and kept in Wasm memory; re-shapes
are coalesced to one per animation frame.

COLR/CPAL glyphs use the default palette and preserve glyph and layer order,
including foreground colors and opacity. Solid fills, clips, transforms, and
source-over compositing are supported. Gradients and other composite modes are
not yet supported and result in an error rather than an incorrect rendering.

For metadata without a demo, `await getFontAxes(bytes)` accepts a `Uint8Array`
containing font data and returns an array of
`{ tag, name, min, default, max }`. Names prefer English, then the first
available translation, then the tag.

The library finds a single matching `@font-face` in accessible, active
stylesheets and fetches its first `url()` source, resolving relative URLs
against the stylesheet. Give the font family a unique name: multiple matching
faces (including separate weights or Unicode subsets) are rejected rather than
silently choosing the wrong font. CSSOM access to cross-origin stylesheets and
fetching cross-origin fonts require appropriate CORS headers. The source must
be an uncompressed OpenType/TrueType font (or a font collection whose first
face is intended); WOFF/WOFF2 and `local()`-only sources are not supported.
Dynamically constructed `FontFace` objects are not discoverable from CSS.

## Build and run the example

Install `wasm-pack` and the `wasm32-unknown-unknown` Rust target, then run:

```sh
./demo/build.sh
python3 -m http.server
```

Open `http://localhost:8000/demo/`. The example compares native OpenType
shaping with the library rendering the embedded WASM shaper, and its toggle
shows the unshaped font. `crate/` is outside the HarfRust workspace and uses
the `libm,wasm` configuration. `wasm-pack` creates
`demo/harfrust-wasm-pkg/`; rebuild and hard-reload after Rust changes.

For the focused tests, run `cargo test --manifest-path demo/crate/Cargo.toml`,
then build and open `http://localhost:8000/demo/tests/browser.html` while
serving the repository root. The browser test reports `PASS` or an error.
