"use strict";
const { test } = require("node:test");
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");

const source = readFileSync(join(__dirname, "app.js"), "utf8");

// Run the deployed menu callbacks with synthetic elements and events.
function verifyMenu(source, scenario, assert) {
  const block = source.slice(source.indexOf("/* Menu */"), source.indexOf('document.getElementById("btn-stream")'));
  const nodes = new Map();
  let active, copied, ended = false, rendered = false;
  const node = (id) => {
    if (!nodes.has(id)) {
      const listeners = {};
      const attributes = {};
      nodes.set(id, {
        hidden: id === "menu",
        attributes,
        listeners,
        addEventListener(type, callback) { listeners[type] = callback; },
        setAttribute(name, value) { attributes[name] = value; },
        focus() { active = id; }
      });
    }
    return nodes.get(id);
  };
  const document = node("document");
  document.getElementById = node;
  const navigator = { clipboard: { writeText(text) { copied = text; } } };
  const scroller = { scrollTop: 100 };
  const turns = [{ text: "Synthetic turn" }];
  new Function("document", "navigator", "scroller", "turns", "selected", "setStatus",
    "renderWindow", "scrollToEnd", block)(
    document, navigator, scroller, turns, scenario === "no-selection" ? -1 : 0,
    () => {}, () => { rendered = true; }, () => { ended = true; });
  const menu = node("menu");
  const button = node("btn-menu");
  button.listeners.click();
  assert(menu.hidden === false && button.attributes["aria-expanded"] === "true");
  assert(active === "menu-copy");
  if (scenario === "outside") {
    node("composer").focus();
    document.listeners.click({ target: { closest: () => null } });
  } else if (scenario === "escape") {
    menu.listeners.keydown({ key: "Escape", preventDefault() {} });
  } else if (scenario === "toggle") {
    button.listeners.click();
  } else {
    node(scenario === "no-selection" ? "menu-copy" : "menu-" + scenario).listeners.click();
  }
  assert(menu.hidden === true);
  assert(button.attributes["aria-expanded"] === "false", "the button still reports the hidden menu as expanded");
  assert(active === (scenario === "outside" ? "composer" : "btn-menu"), "focus returned to the wrong element");
  if (scenario === "copy") assert(copied === "Synthetic turn");
  if (scenario === "no-selection") assert(copied === undefined);
  if (scenario === "top") assert(rendered && scroller.scrollTop === 0);
  if (scenario === "end") assert(ended);
}

for (const scenario of ["copy","no-selection","top","end","outside","escape","toggle"]) {
  test(`native replay menu dismissal keeps focus and expanded state correct: ${scenario}`, () => {
    verifyMenu(source, scenario, assert.ok);
  });
}
