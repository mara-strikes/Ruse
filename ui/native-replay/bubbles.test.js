"use strict";
const { test } = require("node:test");
const assert = require("node:assert");
const {
  BUBBLE_SLOTS, BUBBLE_PRESETS, presetStyles, contrastRatio, contrastProblems,
  readableTextOn, exportTheme, importTheme, slotForTurn
} = require("./bubbles.js");

test("every preset covers every slot and passes the contrast guard", () => {
  for (const preset of BUBBLE_PRESETS) {
    const styles = presetStyles(preset);
    assert.deepStrictEqual(Object.keys(styles).sort(), [...BUBBLE_SLOTS].sort());
    assert.deepStrictEqual(contrastProblems(styles), [], preset);
  }
});

test("contrast math matches WCAG reference points", () => {
  assert.ok(Math.abs(contrastRatio("#ffffff", "#000000") - 21) < 0.01);
  assert.ok(Math.abs(contrastRatio("#000000", "#000000") - 1) < 0.001);
  assert.strictEqual(readableTextOn("#000000"), "#ffffff");
  assert.strictEqual(readableTextOn("#ffffff"), "#000000");
});

test("the guard names unreadable slots instead of passing silently", () => {
  const styles = presetStyles("minimal");
  styles.you.color = "#111111";
  styles.you.background = "#000000";
  const problems = contrastProblems(styles);
  assert.strictEqual(problems.length, 1);
  assert.strictEqual(problems[0].slot, "you");
  assert.ok(problems[0].ratio < 4.5);
});

test("theme export and import round-trip, and junk is rejected", () => {
  const styles = presetStyles("pill");
  assert.deepStrictEqual(importTheme(exportTheme(styles, "pill")), styles);
  assert.throws(() => importTheme("{}"));
  assert.throws(() => importTheme('{"kind":"ruse-bubble-theme","version":1,"slots":{}}'));
  const tampered = JSON.parse(exportTheme(styles));
  tampered.slots.you.background = "red; background-image: url(x)";
  assert.throws(() => importTheme(JSON.stringify(tampered)));
  const extra = JSON.parse(exportTheme(styles));
  extra.slots.you.evil = true;
  assert.strictEqual(importTheme(JSON.stringify(extra)).you.evil, undefined);
});

test("turns map to speaker slots", () => {
  assert.strictEqual(slotForTurn({ role: "user" }), "you");
  assert.strictEqual(slotForTurn({ role: "assistant" }), "assistant");
  assert.strictEqual(slotForTurn({ role: "system" }), "system");
  assert.strictEqual(slotForTurn({ role: "system", tool: true }), "tool");
  assert.strictEqual(slotForTurn({ role: "assistant", slot: "other" }), "other");
});
