# Native protocol specification (research only)

Status: research document for #43, under the plan in
`docs/native-client.md` (#31). Nothing here is implemented against a
live service. No live traffic was captured for this document, no
account was used, and no credential, session, or token handling of any
kind appears in it. Where this document does not know something, it
says so in the list of unknowns rather than guessing.

## Unofficial and breakable

Ruse is unofficial. It is not made by, endorsed by, or affiliated with
muse.ai or Meta. A native client would depend on an unofficial,
reverse engineered protocol. That protocol can change or break at any
time, without notice, and a break is not a bug anyone upstream owes
this project a fix for. The WebView surface remains the supported way
in, and the retirement switch (#44) exists so that a protocol break is
an inconvenience, not a trap.

## What this specification covers

This document specifies the boundary inside Ruse, not the service:

1. The normalized event model the renderer consumes.
2. The transport adapter contract that produces those events.
3. Ordering, deduplication, reconnect, and error behaviour.
4. The unknowns that must be answered, and by whom, before any live
   work is even proposed.

It deliberately does not specify endpoints, request shapes, or
authentication. Those are unknown at this stage, and finding them out
is gated research that requires an explicit maintainer decision (see
"Decisions required" below). Any future version of this document that
describes the service itself must state how each claim was observed,
when, and how it can be re-checked without capturing secrets.

## Normalized event model

The renderer never sees transport details. A transport adapter, replay
or (if the gates in `docs/native-client.md` ever pass) live, emits
normalized events. The current vocabulary is implemented and tested in
`ui/native-replay/events.js` against synthetic fixtures:

| Event | Payload | Meaning |
| --- | --- | --- |
| `turn.appended` | `role` (`user`, `assistant`, `system`), `text` | A complete turn joins the transcript. |
| `turn.streaming` | `text` | A chunk appended to the in-flight assistant turn. |
| `turn.completed` | none | The in-flight turn is finished. |
| `turn.error` | `message` | The in-flight turn failed; the message is shown, not retried silently. |
| `session.reconnected` | none | The transport recovered; the UI says so and re-checks state. |

Rules the model already enforces, and any live adapter must preserve:

- Fixture and event text is data, never markup. The renderer builds
  DOM nodes with `textContent` only.
- A streaming chunk only ever grows the last turn. Earlier turns are
  immutable once appended; corrections arrive as new events, not
  edits in place, until a future revision of this document says
  otherwise with a deduplication story to match.
- Roles are a closed set. An unrecognized role or event type is a
  typed error that stops the adapter, never a guess.
- Logs record shapes, counts, and timings only. Message text, titles,
  and secrets never enter logs, fixtures, or this repository.

## Transport adapter contract

One interface, two implementations, built in order: the replay adapter
(synthetic local fixtures, labelled replay in the UI) and, only if
every gate passes, a live adapter that is read-only first.

The adapter owns:

- Event ordering. Events reach the renderer in transcript order. If
  the underlying transport can deliver out of order, the adapter
  buffers and reorders, or fails closed; it does not hand the
  renderer a guess.
- Deduplication. Reconnects and retries must not duplicate a turn.
  Until the service offers stable identifiers that this project is
  permitted to use, deduplication keys are an open unknown, not an
  assumption.
- Reconnect and backoff. Bounded, jittered, and visible in the UI.
  No retry storms, no behaviour that resembles evasion, and a clean
  fall back to the WebView surface when the adapter gives up.
- Error taxonomy. At minimum: offline, rate limited, protocol
  changed (unrecognized shape), session no longer valid, and unknown.
  Each maps to distinct UI copy and a distinct next action. "Session
  no longer valid" means return to the WebView surface to sign in
  there; it never triggers credential handling in Ruse.

The renderer owns none of this. It renders normalized events, keeps
the draft, and reports timings.

## What breaks when the protocol changes

Expected breakage, in rough order of likelihood:

- Event shapes change: the adapter fails closed on the unrecognized
  shape, native mode shows a plain error, and the retirement switch
  returns every profile to the WebView surface.
- Streaming semantics change (chunking, completion signal): replies
  may render incomplete. The completed state must never be faked; a
  turn that did not complete is shown as interrupted.
- Ordering or identity semantics change: duplicated or reordered
  turns. This is the failure mode most likely to mislead a reader, so
  it is a stop condition, not a cosmetic bug.
- Access is restricted: native mode stops. Working around a
  restriction is out of scope for this project.

## Unknowns

Explicitly unknown at this stage. Each item names who can answer it.

1. What the service exposes to a native client at all, and whether
   any of it is documented or stable. (Gated research; maintainer
   decision required before observation begins.)
2. How a session is established and maintained without credential
   capture, session token handling, page injection, or reading the
   WebView profile, all of which are out of bounds. If it cannot be
   done without those, the native client stops here. (Maintainer
   decision; possibly a permanent stop.)
3. Stable identifiers for conversations and turns that may be used
   for ordering and deduplication. (Gated research.)
4. Rate limits as observed, and what respectful client behaviour
   looks like under them. (Gated research; observation must stay
   well inside ordinary use of one's own account.)
5. Whether history can be paged without downloading an entire
   conversation, which the memory budgets in `docs/native-client.md`
   depend on. (Gated research.)
6. Attachment, tool, and activity row shapes, and whether they can
   be rendered as readable plain text when unsupported. (Gated
   research; plain-text fallback is the default.)
7. Whether the RAM checkpoint (#20) justifies any of this. If native
   mode does not save meaningful memory while reading and streaming,
   the premise changes and this specification stays a document.
   (Measurement, then a go or no-go assessment on #31.)

## Decisions required before live work

No live adapter, and no research that touches a real account, starts
until maintainers have answered in writing:

- Is observing the protocol with a maintainer's own account
  acceptable, and under what limits?
- How would authentication material be obtained, stored, and revoked,
  if that is acceptable at all? What happens on password change or
  sign-out elsewhere?
- What evidence would retire native mode permanently, and who calls
  it?

Until those answers exist, the only transport in this repository is
the synthetic replay adapter, and that is a deliberate state, not a
gap to fill quietly.

## References

- `docs/native-client.md`: stages, budgets, security boundaries.
- `ui/native-replay/events.js` and its fixtures: the event model as
  implemented and tested.
- #31 (design and proof plan), #40 (renderer behind a flag), #44
  (retirement switch), #20 (RAM checkpoint).
