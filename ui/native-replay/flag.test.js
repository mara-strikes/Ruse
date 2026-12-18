"use strict";
const { test } = require("node:test");
const assert = require("node:assert");
const { nativeReplayGate } = require("./flag.js");

test("renderer is off by default", () => {
  assert.strictEqual(nativeReplayGate("").enabled, false);
  assert.strictEqual(nativeReplayGate("?turns=500").enabled, false);
});

test("explicit experimental opt-in enables the renderer", () => {
  assert.strictEqual(nativeReplayGate("?experimental=1").enabled, true);
  assert.strictEqual(nativeReplayGate("", { experimental: true }).enabled, true);
});

test("retirement wins over every opt-in", () => {
  const gate = nativeReplayGate("?experimental=1&retired=1", { experimental: true });
  assert.strictEqual(gate.enabled, false);
  assert.strictEqual(gate.retired, true);
  assert.strictEqual(nativeReplayGate("?experimental=1", { retired: true }).enabled, false);
});
