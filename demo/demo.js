import { addWasmDemo } from "./harfrust-demo-js/harfrust-demo.js";

// Start each tester when it nears the viewport, so the page loads quickly
// even with many fonts.
const observer = new IntersectionObserver(
  (entries) => {
    for (const entry of entries) {
      if (!entry.isIntersecting) continue;
      observer.unobserve(entry.target);
      start(entry.target);
    }
  },
  { rootMargin: "400px" }
);

function start(tester) {
  addWasmDemo(tester.id, tester.dataset.family).catch((error) => {
    tester.textContent = `Could not initialize the demo: ${error}`;
    tester.classList.add("demo-error");
    console.error(tester.id, error);
  });
}

document.querySelectorAll(".tester").forEach((tester) => observer.observe(tester));

// Highlight the nav entry for the section currently in view.
const links = new Map(
  [...document.querySelectorAll(".sidebar a[href^='#'][href]:not([href='#top'])")].map((a) => [a.getAttribute("href").slice(1), a])
);
const spy = new IntersectionObserver(
  (entries) => {
    for (const entry of entries) {
      if (entry.isIntersecting) {
        links.forEach((a) => a.removeAttribute("aria-current"));
        links.get(entry.target.id)?.setAttribute("aria-current", "true");
      }
    }
  },
  { rootMargin: "-20% 0px -70% 0px" }
);
document.querySelectorAll("section.demo").forEach((s) => spy.observe(s));
