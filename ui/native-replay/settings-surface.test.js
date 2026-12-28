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
function strip(expanded, settingsEnabled) {
  const actions = [];
  function el() {
    return { dataset: {}, attrs: {}, children: [], handlers: {},
      appendChild(child) { this.children.push(child); return child; },
      setAttribute(key, value) { this.attrs[key] = value; },
      addEventListener(name, callback) { this.handlers[name] = callback; },
      querySelector() { return { remove() {} }; } };
  }
  const root = el(), document = { createElement: el };
  new Function("root", "document", "state", "act", "renderRail", "suppressClickUntil",
    section(shell, "function button(action", "function note(") +
    section(shell, "function renderLeft(root)", "function renderRight(root)") +
    "renderLeft(root);")(root, document, { expanded, settingsEnabled, leftMode: "hover" },
      action => actions.push(action), () => {}, 0);
  return { root, actions };
}
test("settings entry appears in both strip modes and sends only the fixed action", () => {
  for (const expanded of [false, true]) {
    const {root, actions} = strip(expanded, true);
    const gear = root.children.find(e => e.dataset.action === "settings-open");
    assert.ok(gear);
    assert.equal(gear.attrs["aria-label"], "Ruse settings");
    gear.handlers.click();
    assert.deepEqual(actions, ["settings-open"]);
  }
});
test("disabled command palette does not show a dead settings button", () => {
  const {root} = strip(false, false);
  assert.ok(!root.children.some(e => e.dataset.action === "settings-open"));
});
function openedSettings(settingsOnly) {
  const entries = [{group:"Profiles", id:"profile:a"}, {group:"Settings", id:"setting:oled-black"}, {group:"Actions", id:"action:home"}];
  const window = {__RUSE_PALETTE__: {entries, settingsOnly}};
  const input = {value:"stale", focus(){}, select(){}};
  let pressed, visible;
  const settingsFilter = {setAttribute(_key,value){pressed=value;}};
  new Function("window","input","settingsFilter","setVisible",
    "var state = {}, settingsOnly = false, activeIndex = 0;" +
    section(palette,"function filterEntries(query)", "function firstEnabled(") +
    "function render(){setVisible(filterEntries(input.value));}" +
    section(palette,"window.__rusePaletteRender = function (reset)",'settingsFilter.addEventListener("click"') +
    "window.__rusePaletteRender(true);")(window,input,settingsFilter,value => visible=value);
  return {pressed, ids:visible.map(e=>e.id), query:input.value};
}
test("direct Settings opens the existing catalog in settings-only mode", () => {
  assert.deepEqual(openedSettings(true), {pressed:"true",ids:["setting:oled-black"],query:""});
});
test("normal command palette keeps all groups and resets the query", () => {
  assert.deepEqual(openedSettings(false), {pressed:"false",ids:["profile:a","setting:oled-black","action:home"],query:""});
});
