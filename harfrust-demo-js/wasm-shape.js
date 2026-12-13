import { addWasmDemo } from "./harfrust-demo.js";

async function start() {
  const demo = await addWasmDemo("wasm-display", "Noto Nastaliq Wasm");
  const otText = document.getElementById("ot-text");
  const wasmText = document.getElementById("wasm-text");
  const toggle = document.getElementById("wasm-switch");

  function updateText() {
    otText.textContent = demo.input.value;
    wasmText.textContent = demo.input.value;
  }
  function updateVisibility() {
    demo.svg.toggleAttribute("hidden", !toggle.checked);
    wasmText.hidden = toggle.checked;
  }
  demo.input.addEventListener("input", updateText);
  toggle.addEventListener("change", updateVisibility);
  updateText();
  updateVisibility();
}

start().catch((error) => {
  const message = document.getElementById("wasm-display");
  message.textContent = `Could not initialize the demo: ${error}`;
  message.classList.add("wasm-error");
  console.error("[wasm-shape]", error);
});
