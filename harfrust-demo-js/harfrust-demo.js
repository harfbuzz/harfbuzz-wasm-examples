import initWasm, { get_font_axes, WasmFont } from "./harfrust-wasm-pkg/harfrust_wasm_demo.js";

const SVG_NS = "http://www.w3.org/2000/svg";
let wasmReady;
let nextClipId = 0;

function svgElement(name, attributes = {}) {
  const element = document.createElementNS(SVG_NS, name);
  for (const [key, value] of Object.entries(attributes)) element.setAttribute(key, value);
  return element;
}

function renderLayers(layers) {
  const fragment = document.createDocumentFragment();
  const defs = svgElement("defs");
  fragment.append(defs);
  for (const layer of layers) {
    if (layer.type === "path") {
      fragment.append(svgElement("path", { d: layer.d, fill: "currentColor" }));
      continue;
    }
    const root = svgElement("g", { transform: `translate(${layer.x} ${layer.y}) scale(${layer.scale})` });
    fragment.append(root);
    let parent = root;
    let matrix = new DOMMatrix();
    const stack = [];
    for (const op of layer.operations) {
      if (op.type === "pop") {
        ({ parent, matrix } = stack.pop());
      } else if (op.type === "transform" || op.type === "clip_path" || op.type === "clip_box") {
        stack.push({ parent, matrix });
        const group = svgElement("g");
        if (op.type === "transform") {
          group.setAttribute("transform", `matrix(${op.matrix.join(" ")})`);
          matrix = matrix.multiply(new DOMMatrix(op.matrix));
        } else {
          const id = `harfrust-clip-${nextClipId++}`;
          const clip = svgElement("clipPath", { id, clipPathUnits: "userSpaceOnUse" });
          clip.append(op.type === "clip_path"
            ? svgElement("path", { d: op.d })
            : svgElement("rect", { x: op.x, y: op.y, width: op.width, height: op.height }));
          defs.append(clip);
          group.setAttribute("clip-path", `url(#${id})`);
        }
        parent.append(group);
        parent = group;
      } else if (op.type === "fill_path") {
        parent.append(svgElement("path", {
          d: op.d, fill: op.color, "fill-opacity": op.opacity,
        }));
      } else if (op.type === "fill") {
        // Cover the glyph's measured bounds in the current paint coordinate system.
        const inverse = matrix.inverse();
        if (!Number.isFinite(inverse.a)) continue;
        const [x, y, w, h] = layer.bounds;
        const corners = [[x, y], [x + w, y], [x, y + h], [x + w, y + h]]
          .map(([px, py]) => new DOMPoint(px, py).matrixTransform(inverse));
        const left = Math.min(...corners.map((p) => p.x));
        const top = Math.min(...corners.map((p) => p.y));
        const right = Math.max(...corners.map((p) => p.x));
        const bottom = Math.max(...corners.map((p) => p.y));
        parent.append(svgElement("rect", {
          x: left, y: top, width: right - left, height: bottom - top,
          fill: op.color, "fill-opacity": op.opacity,
        }));
      }
    }
  }
  if (!layers.length) fragment.append(svgElement("path", { d: "", fill: "currentColor" }));
  return fragment;
}

function ensureWasm() {
  if (!wasmReady) {
    wasmReady = initWasm().catch((error) => {
      wasmReady = undefined;
      throw error;
    });
  }
  return wasmReady;
}

function cssUnescape(value) {
  return value.replace(/\\([0-9a-f]{1,6}\s?|[^\r\n\f])/gi, (_, escaped) => {
    const hex = escaped.match(/^[0-9a-f]{1,6}/i);
    return hex ? String.fromCodePoint(parseInt(hex[0], 16) || 0xfffd) : escaped;
  });
}

function fontUrl(family) {
  const matches = [];
  let inaccessible = false;

  function visit(rules, baseUrl) {
    for (const rule of rules) {
      if (rule.type === 5) { // CSSFontFaceRule
        const name = rule.style.getPropertyValue("font-family").trim();
        const unquoted = name.replace(/^(['"])(.*)\1$/, "$2");
        if (cssUnescape(unquoted).toLowerCase() !== family.toLowerCase()) continue;
        const source = rule.style.getPropertyValue("src");
        const urls = [...source.matchAll(/url\(\s*(?:"((?:\\.|[^"])*)"|'((?:\\.|[^'])*)'|((?:\\.|[^)\s])*))\s*\)/gi)];
        if (!urls.length) throw new Error(`@font-face "${family}" has no URL source`);
        matches.push(new URL(cssUnescape(urls[0][1] ?? urls[0][2] ?? urls[0][3]), baseUrl).href);
      } else if (rule.type === 3 && rule.styleSheet) { // @import
        visitSheet(rule.styleSheet);
      } else if (rule.cssRules) {
        if (rule.type === 4 && !matchMedia(rule.conditionText).matches) continue;
        if (rule.type === 12 && !CSS.supports(rule.conditionText)) continue;
        visit(rule.cssRules, baseUrl);
      }
    }
  }

  function visitSheet(sheet) {
    try {
      visit(sheet.cssRules, sheet.href || document.baseURI);
    } catch (error) {
      if (error.name !== "SecurityError") throw error;
      inaccessible = true;
    }
  }

  for (const sheet of document.styleSheets) {
    if (!sheet.disabled && (!sheet.media.mediaText || matchMedia(sheet.media.mediaText).matches)) {
      visitSheet(sheet);
    }
  }
  if (!matches.length) {
    throw new Error(`No accessible @font-face found for "${family}"${inaccessible ? " (some stylesheets are cross-origin)" : ""}`);
  }
  if (matches.length > 1) {
    throw new Error(`Multiple @font-face rules found for "${family}"; use a unique font-family`);
  }
  return matches[0];
}

async function loadFont(family) {
  const url = fontUrl(family);
  const response = await fetch(url);
  if (!response.ok) throw new Error(`Could not fetch font ${url} (${response.status})`);
  return new Uint8Array(await response.arrayBuffer());
}

/** Return [{tag, name, min, default, max}] for a Uint8Array of font bytes. */
export async function getFontAxes(fontBytes) {
  await ensureWasm();
  return JSON.parse(get_font_axes(fontBytes));
}

/**
 * Add an input, axis sliders and shaped SVG to the element with the given ID.
 * The returned promise resolves to {input, svg, sliders}.
 */
export async function addWasmDemo(id, cssFontName, sliders = true) {
  const container = document.getElementById(id);
  if (!container) throw new Error(`No element with id "${id}"`);
  if (typeof cssFontName !== "string" || !cssFontName.trim()) {
    throw new TypeError("cssFontName must be a non-empty font-family name");
  }
  if (sliders !== true && sliders !== false &&
      !(Array.isArray(sliders) && sliders.every((tag) => typeof tag === "string" && /^[\x20-\x7e]{4}$/.test(tag)))) {
    throw new TypeError("sliders must be true, false, or an array of four-character axis tags");
  }

  const [font] = await Promise.all([loadFont(cssFontName), ensureWasm()]);
  const wasmFont = new WasmFont(font);
  const axes = sliders === false ? [] : JSON.parse(wasmFont.axes());
  const selected = Array.isArray(sliders) ? sliders.map((tag) => {
    const axis = axes.find((item) => item.tag === tag);
    if (!axis) throw new Error(`Font "${cssFontName}" has no "${tag}" axis`);
    return axis;
  }) : axes;
  if (new Set(selected.map((axis) => axis.tag)).size !== selected.length) {
    throw new Error("Axis tags must not be repeated");
  }

  const input = document.createElement("input");
  input.type = "text";
  input.className = "harfrust-demo-input";
  input.setAttribute("aria-label", "Text to shape");
  input.value = container.dataset.text ?? "";
  input.dir = container.getAttribute("dir") || "auto";
  const sliderContainer = document.createElement("div");
  sliderContainer.className = "harfrust-demo-sliders";
  sliderContainer.dir = "ltr"; // sliders stay left-to-right whatever the text direction
  const controls = selected.map((axis) => {
    const label = document.createElement("label");
    const slider = document.createElement("input");
    const value = document.createElement("output");
    label.textContent = `${axis.name} (${axis.tag}) `;
    slider.type = "range";
    slider.min = Math.ceil(axis.min);
    slider.max = Math.floor(axis.max);
    slider.step = "1";
    slider.value = Math.round(axis.default);
    slider.dataset.axis = axis.tag;
    value.textContent = slider.value;
    label.append(slider, value);
    sliderContainer.append(label);
    return { axis, slider, value };
  });
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.classList.add("harfrust-demo-svg");
  svg.setAttribute("role", "img");
  const errorDisplay = document.createElement("div");
  errorDisplay.className = "harfrust-demo-error";
  errorDisplay.setAttribute("role", "alert");
  container.replaceChildren(input, sliderContainer, svg, errorDisplay);

  // The font bytes live inside wasmFont, and these inputs are constant.
  const tags = new TextEncoder().encode(controls.map(({ axis }) => axis.tag).join(""));
  const values = new Float32Array(controls.length);
  const direction = container.getAttribute("dir") || "";
  let size = parseFloat(getComputedStyle(container).fontSize);
  let pending = false;

  function render() {
    pending = false;
    controls.forEach(({ slider }, i) => { values[i] = Number(slider.value); });
    const result = JSON.parse(wasmFont.render_svg(input.value, size, tags, values, direction));
    svg.setAttribute("viewBox", result.viewBox);
    svg.setAttribute("width", result.width);
    svg.setAttribute("height", result.height);
    svg.setAttribute("aria-label", input.value);
    svg.replaceChildren(renderLayers(result.layers));
    errorDisplay.textContent = "";
  }

  // Coalesce bursts of input events into one shape per frame.
  function schedule() {
    if (pending) return;
    pending = true;
    requestAnimationFrame(update);
  }

  function update() {
    try {
      render();
    } catch (error) {
      pending = false;
      svg.replaceChildren();
      errorDisplay.textContent = `Could not shape the text: ${error}`;
      console.error("[harfrust-demo]", error);
    }
  }
  input.addEventListener("input", schedule);
  for (const { slider, value } of controls) {
    slider.addEventListener("input", () => {
      value.textContent = slider.value;
      schedule();
    });
  }
  render();
  return { input, svg, sliders: controls.map(({ slider }) => slider) };
}
