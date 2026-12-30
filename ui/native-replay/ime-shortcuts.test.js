"use strict";
const { test } = require("node:test");
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");

const shell = readFileSync(join(__dirname, "../shell-chrome.html"), "utf8");
const palette = readFileSync(join(__dirname, "../command-palette.html"), "utf8");

function section(source, start, end) {
  const a = source.indexOf(start), b = source.indexOf(end, a);
  assert.ok(a >= 0 && b > a, "shipped callback missing");
  return source.slice(a, b);
}
function keyEvent(props) {
  return { preventDefault() { this.defaultPrevented = true; }, ...props };
}

// Run the shipped palette keydown handler with synthetic stubs.
function paletteHandler() {
  const actions = [];
  let handler;
  const input = { value: "", focus() {}, select() {} };
  const document = {
    activeElement: input,
    addEventListener(name, callback) { if (name === "keydown") handler = callback; },
    getElementById() { return { focus() {} }; },
  };
  new Function(
    "document", "input", "settingsFilter", "act", "move", "firstEnabled",
    "setActive", "visible", "activateActive",
    section(palette, 'document.addEventListener("keydown"',
      "window.__rusePaletteRender(true);")
  )(document, input, { focus() {} },
    (name) => actions.push(name), () => {}, () => -1, () => {}, [],
    () => actions.push("palette-activate"));
  return { handler, actions };
}

// Run the shipped shell-chrome keydown handler with synthetic stubs.
function shellHandler() {
  const actions = [];
  let handler;
  const document = {
    activeElement: null,
    addEventListener(name, callback) { if (name === "keydown") handler = callback; },
    querySelectorAll() { return []; },
  };
  new Function(
    "document", "act", "state", "profileForEvent", "cancelRailDrag",
    "announceRail",
    "var keyboardNav = false, railDrag = null, suppressClickUntil = 0;" +
    "var pendingFocusId = null, pendingAnnounce = null;" +
    section(shell, 'document.addEventListener("keydown"', "render();")
  )(document, (name) => actions.push(name),
    { side: "left", profiles: [] }, () => null, () => {}, () => {});
  return { handler, actions };
}

test("palette keys during IME composition do not activate or close", () => {
  const { handler, actions } = paletteHandler();
  // Enter confirms an IME candidate; it must not run the selected entry.
  let event = keyEvent({ key: "Enter", isComposing: true });
  handler(event);
  assert.deepEqual(actions, []);
  assert.equal(event.defaultPrevented, undefined);
  // Escape cancels composition; it must not close the palette.
  event = keyEvent({ key: "Escape", isComposing: true });
  handler(event);
  assert.deepEqual(actions, []);
  assert.equal(event.defaultPrevented, undefined);
  // Legacy IME processing key code (229) is composition too.
  event = keyEvent({ key: "Enter", keyCode: 229 });
  handler(event);
  assert.deepEqual(actions, []);
  // Arrow keys move within the candidate list, not the results.
  event = keyEvent({ key: "ArrowDown", isComposing: true });
  handler(event);
  assert.equal(event.defaultPrevented, undefined);
});

test("palette keys outside composition still work", () => {
  const { handler, actions } = paletteHandler();
  handler(keyEvent({ key: "Enter" }));
  assert.deepEqual(actions, ["palette-activate"]);
  handler(keyEvent({ key: "Escape" }));
  assert.deepEqual(actions, ["palette-activate", "palette-close"]);
});

test("shell shortcuts during IME composition are left to the IME", () => {
  const { handler, actions } = shellHandler();
  let event = keyEvent({ key: "k", ctrlKey: true, isComposing: true });
  handler(event);
  assert.deepEqual(actions, []);
  assert.equal(event.defaultPrevented, undefined);
  event = keyEvent({ key: "Escape", keyCode: 229 });
  handler(event);
  assert.deepEqual(actions, []);
  assert.equal(event.defaultPrevented, undefined);
});

test("draft Enter during IME composition confirms text, not submit", () => {
  const app = readFileSync(join(__dirname, "app.js"), "utf8");
  let handler, submitted = 0;
  const draftEl = {
    addEventListener(name, callback) { if (name === "keydown") handler = callback; },
  };
  const document = {
    getElementById() { return { requestSubmit() { submitted++; } }; },
  };
  new Function("draftEl", "document",
    section(app, 'draftEl.addEventListener("keydown"', "/* Bubble panel")
  )(draftEl, document);
  let event = keyEvent({ key: "Enter", shiftKey: false, isComposing: true });
  handler(event);
  assert.equal(submitted, 0);
  assert.equal(event.defaultPrevented, undefined);
  handler(keyEvent({ key: "Enter", shiftKey: false, keyCode: 229 }));
  assert.equal(submitted, 0);
  handler(keyEvent({ key: "Enter", shiftKey: false }));
  assert.equal(submitted, 1);
});

test("shell shortcuts outside composition still work", () => {
  const { handler, actions } = shellHandler();
  handler(keyEvent({ key: "k", ctrlKey: true }));
  assert.deepEqual(actions, ["palette-open"]);
  handler(keyEvent({ key: "Escape" }));
  assert.deepEqual(actions, ["palette-open", "collapse-left"]);
});
