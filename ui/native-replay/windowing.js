"use strict";
/* Pure windowing math for the replay renderer (#41): prefix sums so
   offsets are O(1), binary search so finding the visible range is
   O(log n), and a hard cap on the measured-height cache so a long
   history cannot grow layout state without bound. */
const MAX_MEASURED_CACHE = 1000;

function prefixSums(heights) {
  const prefix = new Array(heights.length + 1);
  prefix[0] = 0;
  for (let i = 0; i < heights.length; i++) prefix[i + 1] = prefix[i] + heights[i];
  return prefix;
}

/* First index whose turn ends after y (prefix[i + 1] > y). */
function firstPast(prefix, y) {
  let lo = 0;
  let hi = prefix.length - 1;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (prefix[mid + 1] > y) hi = mid;
    else lo = mid + 1;
  }
  return lo;
}

function windowRange(prefix, scrollTop, viewportHeight, overscanPx) {
  const count = prefix.length - 1;
  const start = Math.min(count, firstPast(prefix, scrollTop - overscanPx));
  const end = Math.min(count, firstPast(prefix, scrollTop + viewportHeight + overscanPx) + 1);
  return { start, end: Math.max(start, end) };
}

/* Nearest-rank percentile; input is not mutated. */
function percentile(values, p) {
  if (!values.length) return 0;
  const sorted = [...values].sort((a, b) => a - b);
  const rank = Math.ceil((p / 100) * sorted.length);
  return sorted[Math.min(sorted.length - 1, Math.max(0, rank - 1))];
}

if (typeof module !== "undefined") {
  module.exports = { MAX_MEASURED_CACHE, prefixSums, firstPast, windowRange, percentile };
}
if (typeof window !== "undefined") {
  window.replayWindowing = { MAX_MEASURED_CACHE, prefixSums, firstPast, windowRange, percentile };
}
