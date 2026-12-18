"use strict";
const { test } = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");
const { EVENT_TYPES, validateFixture, fixtureToEvents } = require("./events.js");

const dir = path.join(__dirname, "fixtures");
const names = ["empty.json", "long-500.json", "streaming.json", "error.json", "reconnect.json"];

for (const name of names) {
  test(`fixture ${name} loads and validates`, () => {
    const fixture = JSON.parse(fs.readFileSync(path.join(dir, name), "utf8"));
    validateFixture(fixture);
    const events = fixtureToEvents(fixture);
    for (const event of events) assert.ok(EVENT_TYPES.includes(event.type), event.type);
  });
}

test("long fixture holds 500 turns with code blocks", () => {
  const fixture = JSON.parse(fs.readFileSync(path.join(dir, "long-500.json"), "utf8"));
  assert.strictEqual(fixture.turns.length, 500);
  assert.ok(fixture.turns.some((turn) => turn.text.includes("```rust")));
});

test("invalid fixture is rejected", () => {
  assert.throws(() => validateFixture({ turns: [{ role: "nobody", text: "x" }], streamReply: "" }));
});
