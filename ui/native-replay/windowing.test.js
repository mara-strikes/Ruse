"use strict";
const { test } = require("node:test");
const assert = require("node:assert");
const { MAX_MEASURED_CACHE, prefixSums, firstPast, windowRange, percentile } = require("./windowing.js");

test("prefix sums and binary search agree with a linear scan", () => {
  const heights = Array.from({ length: 500 }, (_, i) => 40 + (i % 7) * 13);
  const prefix = prefixSums(heights);
  assert.strictEqual(prefix[500], heights.reduce((a, b) => a + b, 0));
  for (const y of [0, 1, 5000, prefix[500] - 1, prefix[500] + 100]) {
    let expected = 500;
    let sum = 0;
    for (let i = 0; i < 500; i++) { sum += heights[i]; if (sum > y) { expected = i; break; } }
    assert.strictEqual(firstPast(prefix, y), expected, `y=${y}`);
  }
});

test("window range stays a small slice of a 500-turn history", () => {
  const prefix = prefixSums(new Array(500).fill(100));
  const range = windowRange(prefix, 20000, 800, 900);
  assert.ok(range.end - range.start < 40, JSON.stringify(range));
  assert.deepStrictEqual(windowRange(prefix, 0, 800, 900), { start: 0, end: 18 });
});

test("percentile is nearest-rank and the cache cap is explicit", () => {
  assert.strictEqual(percentile([10, 20, 30, 40], 95), 40);
  assert.strictEqual(percentile([], 95), 0);
  assert.strictEqual(MAX_MEASURED_CACHE, 1000);
});
