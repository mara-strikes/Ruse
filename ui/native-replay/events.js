"use strict";
/* Normalized native transcript event schema (experimental, #39).
   Synthetic fixtures only: no real chat content, no credentials, no
   network, no live protocol. Event types a future native client would
   normalize a transport into before rendering:
     turn.appended  { role: "user"|"assistant"|"system", text: string }
     turn.streaming { text: string }   chunk appended to the last turn
     turn.completed {}
     turn.error     { message: string }
     session.reconnected {}
   Fixture files carry { label, seed, turns[], streamReply } and map to
   events with fixtureToEvents below. */
const EVENT_TYPES = Object.freeze([
  "turn.appended",
  "turn.streaming",
  "turn.completed",
  "turn.error",
  "session.reconnected",
]);
const ROLES = Object.freeze(["user", "assistant", "system"]);

function validateFixture(fixture) {
  if (!fixture || typeof fixture !== "object") throw new Error("fixture must be an object");
  if (!Array.isArray(fixture.turns)) throw new Error("fixture.turns must be an array");
  for (const turn of fixture.turns) {
    if (!ROLES.includes(turn.role)) throw new Error(`unknown role: ${turn.role}`);
    if (typeof turn.text !== "string") throw new Error("turn.text must be a string");
  }
  if (typeof fixture.streamReply !== "string") throw new Error("fixture.streamReply must be a string");
  return fixture;
}

function fixtureToEvents(fixture) {
  validateFixture(fixture);
  const events = fixture.turns.map((turn) => ({ type: "turn.appended", role: turn.role, text: turn.text }));
  if (fixture.streamReply) {
    events.push({ type: "turn.streaming", text: fixture.streamReply });
    events.push({ type: "turn.completed" });
  }
  return events;
}

if (typeof module !== "undefined") module.exports = { EVENT_TYPES, ROLES, validateFixture, fixtureToEvents };
