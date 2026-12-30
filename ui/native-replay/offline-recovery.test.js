"use strict";
const { test } = require("node:test");
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");

const page = readFileSync(join(__dirname, "../offline.html"), "utf8");
const script = page.match(/<script>([\s\S]*?)<\/script>/)[1];

// Run the shipped offline-page script with synthetic stubs.
function run(search) {
  const elements = {
    "offline-title": { textContent: "muse.ai did not load" },
    "offline-body": { textContent: "" },
    "offline-note": { textContent: "" },
  };
  const retry = { href: "https://muse.ai" };
  const document = {
    getElementById(id) { return elements[id] || null; },
    querySelector() { return retry; },
  };
  new Function("document", "location", script)(document, { search });
  return { elements, retry };
}

test("a service error says so instead of blaming the connection", () => {
  const { elements, retry } = run(
    "?reason=service&retry=" +
      encodeURIComponent("https://muse.ai/chat/abc")
  );
  assert.match(elements["offline-title"].textContent, /returned an error/);
  assert.match(elements["offline-body"].textContent, /sign-in/);
  assert.equal(retry.href, "https://muse.ai/chat/abc");
});

test("an unknown reason keeps the network wording and home Retry", () => {
  const { elements, retry } = run("?reason=whatever");
  assert.equal(elements["offline-title"].textContent, "muse.ai did not load");
  assert.equal(retry.href, "https://muse.ai");
});

test("Retry is never upgraded away from https muse.ai", () => {
  for (const target of [
    "http://muse.ai/chat/abc",
    "https://muse.ai.example.com/chat/abc",
    "https://www.facebook.com/dialog",
    "not a url",
  ]) {
    const { retry } = run("?retry=" + encodeURIComponent(target));
    assert.equal(retry.href, "https://muse.ai", target);
  }
});

test("the page discloses that an unsent draft is not preserved", () => {
  assert.match(page, /cannot preserve an unsent draft/);
  assert.doesNotMatch(page, /Nothing you typed was lost/);
});

test("Retry wording is conditional on a remembered conversation", () => {
  const remembered = run("?retry=" + encodeURIComponent("https://muse.ai/chat/abc"));
  assert.match(remembered.elements["offline-note"].textContent, /returns to the conversation/);
  const home = run("");
  assert.match(home.elements["offline-note"].textContent, /returns to the muse\.ai home page/);
  assert.doesNotMatch(home.elements["offline-note"].textContent, /returns to the conversation/);
  const hostile = run("?retry=" + encodeURIComponent("https://example.com/chat"));
  assert.match(hostile.elements["offline-note"].textContent, /home page/);
});

test("Retry is keyboard reachable with visible focus", () => {
  assert.match(page, /class="retry"[^>]*autofocus/);
  assert.match(page, /a\.retry:focus-visible/);
});
