"use strict";
const { test } = require("node:test");
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");

const source = readFileSync(join(__dirname, "shell-chrome.html"), "utf8");
const start = source.indexOf("function render() {");
const end = source.indexOf("window.__ruseChromeRender = render;", start);
assert.ok(start >= 0 && end > start, "render callback missing from the shipped asset");
const renderSource = source.slice(start, end);

// Execute the shipped render callback; only DOM replacement and renderer
// population are fixtures. No hosted page or WebView is contacted.
function rerender({active, profiles = ["profile:a", "profile:b"], keyboard = true,
                   hasFocus = true, pending = null}) {
  const body = {};
  let focused = active;
  let candidates = [];
  const node = (dataset) => ({dataset, disabled: false,
    focus() { focused = this; }, scrollIntoView() {}});
  const root = {
    style: {},
    set textContent(_) { focused = body; candidates = []; },
    querySelectorAll(selector) {
      assert.equal(selector, "[data-profile-id]");
      return candidates.filter(n => n.dataset.profileId);
    },
    querySelector(selector) {
      const action = /^\[data-action="([^"]+)"\]$/.exec(selector);
      assert.ok(action, "unexpected selector: " + selector);
      return candidates.find(n => n.dataset.action === action[1]) || null;
    }
  };
  const document = {
    body,
    documentElement: {style: {setProperty() {}}},
    get activeElement() { return focused; },
    hasFocus() { return hasFocus; },
    getElementById(id) { assert.equal(id, "chrome"); return root; }
  };
  const populate = () => {
    candidates = profiles.map(profileId => node({profileId}));
    candidates.push(node({action: "rail-add"}), node({action: "reload"}));
    return candidates;
  };
  // Model renderRail's existing one-shot pendingFocusId behavior, so a
  // refresh cannot override the explicit focus chosen by a reorder.
  new Function("document", "window", "validAccent", "keyboardNav", "state",
               "pendingFocusId", "populate", `
    function renderLeft() {
      var buttons = populate();
      var moved = buttons.find(b => b.dataset.profileId === pendingFocusId);
      if (moved) { moved.focus(); pendingFocusId = null; }
    }
    function renderRight() { populate(); }
    ${renderSource}
    render();
  `)(document, {}, x => x || "#c6a4ca", keyboard,
     {side: "left", accent: "#c6a4ca", expanded: true}, pending, populate);
  return focused === body ? null : focused.dataset;
}

test("ordinary account rail refresh restores the same profile by identity", () => {
  assert.deepEqual(rerender({active: {dataset: {profileId: "profile:b"}}}),
                   {profileId: "profile:b"});
});
test("a deleted focused account falls back to Add account", () => {
  assert.deepEqual(rerender({active: {dataset: {profileId: "missing"}}}),
                   {action: "rail-add"});
});
test("a strip without document focus cannot steal focus from the chat", () => {
  assert.equal(rerender({active: {dataset: {profileId: "profile:b"}}, hasFocus: false}), null);
});
test("mouse navigation does not restore stale keyboard focus", () => {
  assert.equal(rerender({active: {dataset: {profileId: "profile:b"}}, keyboard: false}), null);
});
test("existing action restoration remains intact", () => {
  assert.deepEqual(rerender({active: {dataset: {action: "reload"}}}), {action: "reload"});
});
test("explicit reorder focus wins over ordinary render restoration", () => {
  assert.deepEqual(rerender({active: {dataset: {profileId: "profile:b"}}, pending: "profile:a"}),
                   {profileId: "profile:a"});
});
