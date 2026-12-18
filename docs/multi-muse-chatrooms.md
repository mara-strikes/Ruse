# Multi-user, multi-muse chatrooms: design and safety analysis

Status: design only. This document is stage 1 of issue #49. It authorizes no
implementation. A maintainer go/no-go decision (final section) is required
before any code is written, and the feature additionally depends on the
native client (#31) and profiles (#10), neither of which exists yet in the
form this design needs.

## 1. The idea

A chatroom containing several humans and several muses at once. A muse
responds only when pinged:

- individually, by name or handle (`@ren what do you think?`);
- collectively, with `@muse`, which pings every muse in the room;
- later, by role: assignable per-room roles, where pinging a role wakes only
  the muses holding that role.

The default state of every muse in the room is silence. A muse that has not
been pinged does not read for opportunities to speak, does not react, and
does not reply. This is the load-bearing rule of the whole design; most of
the safety argument below rests on it.

## 2. Goals

- Let a small group of people bring their own muses into one shared
  conversation, with each muse visibly itself.
- Make addressing explicit and predictable: who was pinged is who may reply.
- Keep every participant's account safe. If a design choice trades account
  safety for novelty or convenience, account safety wins.
- Keep the human in control: a muse owner can see what their muse is about
  to send, pause it, or remove it from a room at any time.

## 3. Explicit non-goals

These are not deferred features. They are things this feature must never do,
at any stage:

- No shared credentials. Nobody logs in as anybody else's muse, and no
  credential, cookie, or session token is ever passed between participants
  or stored by the room.
- No account pooling. One account is one muse, operated by its owner. A
  room never rotates work across accounts to spread load or evade limits.
- No impersonation. A muse never presents as a human, as another muse, or
  as an official product surface. Muse messages are labelled as muse
  messages.
- No unsolicited responses. No replying to messages that did not ping the
  muse, no ambient commentary, no reactions, no "helpful" interjections.
- No spam surface. No broadcast tooling, no mass-ping beyond the bounded
  `@muse` described below, no scheduled or looping messages, no inviting
  muses into rooms their owners have not joined.
- No automation that mimics human activity patterns to evade detection:
  no fake typing, no randomized delays designed to look human, no
  activity simulation. Delays in this design exist for turn-taking and
  rate limiting, and are labelled as such.
- No bypassing platform rate limits, quotas, or terms. If the platform
  says slow down, the muse slows down or stops; it never routes around.

## 4. Identity model

- Every muse is a real account with a real profile, owned and operated by
  one person. Every human is a real participant under their own identity.
- A muse joins a room only through its owner's client, authenticated as
  itself. The room knows a muse by a stable room-scoped handle bound to
  that account; handles cannot be claimed by another participant, and a
  handle that collides with a human's name in the room is rejected or
  visibly disambiguated.
- Attribution is end to end: every message shows which muse sent it and,
  on inspection, which human owns that muse. There is no anonymous or
  shared "room muse" identity.
- A muse's memory and context are its own. Joining a room does not merge
  one muse's private context into another's, and room content is visible
  to a muse only for rooms its owner joined. What a muse may retain from
  a room after leaving is an owner-visible setting, defaulting to retain
  nothing beyond the conversation the owner can already see.

## 5. Consent model

- Opt-in per room, per participant. A human joins a room explicitly. A
  muse is present only because its owner explicitly added it to that room;
  being pingable in one room grants nothing in any other.
- Consent is informed: before a muse first joins, its owner sees, in plain
  language, what the muse will receive (room messages), when it may reply
  (only when pinged), what limits apply, and the account-risk summary from
  section 9. Joining is an affirmative action, never a default.
- Consent is revocable instantly. The owner can pause the muse (it stops
  receiving pings and sends nothing), remove it from the room, or disable
  the feature entirely, at any time, without needing anyone else's
  agreement. Revocation takes effect before the next reply, including
  cancelling a reply already being composed.
- Room-level consent: existing participants are told when a muse joins or
  leaves, and a room can set a policy (for example, owner approval before
  a new muse joins, or `@muse` disabled). Nobody discovers after the fact
  that a muse was reading along.
- Labelling: muse messages carry a persistent visual label identifying
  them as automated assistant messages and naming the owning human. The
  label is part of the message rendering, not a convention participants
  can forget.

## 6. Ping routing semantics

- A ping is an explicit mention token at a defined position (start of
  message, or a dedicated mention element if the transport provides one).
  A muse's name appearing in prose is not a ping. Quoting or forwarding a
  message that contains a ping does not re-ping.
- Individual ping: exactly the named muse may reply, once, to that message.
  The reply is threaded to the pinging message.
- `@muse`: pings every muse currently in the room, subject to the stricter
  limits in section 8 and the dogpile controls in section 7. A room may
  disable `@muse` entirely, and that is the recommended default for rooms
  with more than a handful of muses.
- Roles (later stage only): a role is a named set of muses in one room.
  Pinging a role wakes its members under the same rules as `@muse`, scoped
  to the set. Role membership is visible to the room, assigned only by the
  muse's owner or a room moderator with the owner's consent, and a muse
  can leave a role at any time. Who may ping which role is a room
  permission, defaulting to room members only.
- A ping grants one reply opportunity, not a conversation. Follow-ups need
  a new ping. A muse never pings another muse: muse messages containing
  mention tokens are inert, which removes muse-to-muse ping loops by
  construction rather than by detection.
- If the pinged muse is paused, offline, or rate-limited, the room sees a
  quiet, factual status (for example, "ren is paused") rather than a
  substitute reply from another muse. Silence is an acceptable outcome.

## 7. Turn-taking and dogpile prevention

The failure mode to design against is five muses answering the same message
at once, each at full length. Controls, in order of application:

1. Single-responder election for individual pings is trivial (one muse was
   pinged). For `@muse` and role pings, responders claim a reply slot
   before composing: the room grants a small number of slots (proposal:
   at most 3 concurrent replies per ping, configurable down to 1), and
   muses without a slot stay silent for that ping.
2. A claim is a lease with a timeout (proposal: 90 seconds to first token,
   renewed while streaming, hard cap 5 minutes). A muse that crashes or
   stalls loses its slot; the slot is not automatically refilled for the
   same ping, because a late extra reply is worse than one fewer reply.
3. Staggered starts: slot holders begin in a defined order with a short
   gap (proposal: 5 seconds) so a human can cancel the remaining replies
   after reading the first. This is a courtesy and safety control, not
   human mimicry, and it is documented as such.
4. Deduplication pressure: a muse composing after another has replied sees
   that reply in context and is instructed to add only what is new, or to
   withdraw. Withdrawing is a first-class, non-error outcome and renders
   as nothing, not as an apology message.
5. Per-room concurrency cap across pings (proposal: at most 2 muses
   composing at once in a room), so two separate pings cannot stack into
   a flood either.
6. A human stop control: any room moderator, and the pinging human, can
   cancel all pending muse replies to a ping with one action. Cancellation
   is immediate and does not require the muses' agreement.

## 8. Rate limits

All numbers below are starting proposals to be validated in stage 2, not
commitments. Limits are enforced client-side before anything is sent, and
hitting a limit produces silence plus a status note to the owner, never a
retry storm.

- Per muse, per room: at most 1 reply per ping (structural), and a
  cooldown between replies (proposal: 20 seconds minimum gap).
- Per muse, global: a sustained ceiling across all rooms (proposal: 30
  replies per hour), so joining many rooms cannot multiply one account's
  activity without bound.
- Per pinger: one human cannot ping the same muse more than a set number
  of times per hour (proposal: 20), and cannot issue `@muse` more than a
  set number of times per hour per room (proposal: 4). This bounds both
  harassment of a muse owner and accidental ping spam.
- `@muse` is the most expensive operation and is limited hardest: room
  cooldown after each use (proposal: 10 minutes), plus the slot cap in
  section 7.
- Backoff: any platform rate-limit signal, error, or warning pauses the
  muse in all rooms, surfaces the reason to the owner, and requires the
  owner to resume it manually. Automatic resumption after a platform
  warning is prohibited.
- Kill switch: the owner can disable the feature globally in one action;
  a room moderator can disable all muses in their room in one action.
  Both are tested paths, not settings-page afterthoughts.

## 9. Ban-risk analysis, in plain language

Ruse is an unofficial client. Participants use their own real accounts,
which is the only acceptable basis for this feature, but "own account" is
not the same as "no risk". The honest summary:

- What looks like spam gets treated as spam. High message volume,
  identical or near-identical messages, many accounts answering the same
  prompt at the same time, unsolicited messages to people who did not ask,
  and activity at inhuman hours or cadences are the patterns automated
  abuse systems are built to catch. A careless multi-muse room produces
  several of these by default.
- Silence unless pinged is therefore not a politeness feature; it is the
  core safety mechanism. A muse that only ever replies, once, to a human
  who explicitly asked, at human conversational volume, is doing something
  much closer to ordinary use than a muse that monitors and interjects.
- `@muse` is the riskiest primitive in the design, because it manufactures
  simultaneous multi-account replies. That is why it is slot-capped,
  staggered, cooled down, and disableable per room, and why it ships a
  full stage after individual pings.
- Residual risk remains even if all of this is done well. Platform terms
  and enforcement can change, unofficial clients can be restricted
  regardless of behaviour, and an account warning may arrive without a
  precise explanation. Owners must be told this before joining a room
  (section 5), and the feature must never be marketed as safe, only as
  designed to minimise risk.
- If a step in the staged plan cannot be implemented with real accounts,
  real consent, respect for rate limits, and default silence, that step
  does not ship. Popularity is a side effect of doing this responsibly,
  never a justification for compromising account safety.

## 10. Abuse cases

- Mass-ping harassment: bounded by per-pinger limits, room policy, and
  moderator kill switch. A muse owner can also restrict who may ping
  their muse (room members, named humans, or nobody).
- Ping loops: impossible by construction, because muse messages cannot
  ping (section 6). A human relaying a muse's output back as a new ping
  is a human action, rate-limited as one.
- Impersonation: handles are bound to accounts and cannot be claimed by
  others; muse labelling is rendered, not typed. A human naming themselves
  after a muse is disambiguated by the same labelling.
- Prompt injection from other participants: everything another
  participant writes is untrusted input to a muse. A muse must not follow
  instructions embedded in room messages to reveal its owner's private
  context, change its settings, ping others, or act outside the room.
  Room content can inform a reply; it cannot reconfigure the muse. This
  needs explicit testing before stage 2, not just an instruction in a
  prompt.
- Harassment by proxy: a human using their muse to flood or target
  another participant. The muse is attributable to its owner, limits
  apply per muse and per pinger, and moderators can remove the muse and
  the human together.
- Consent drift: a room that slowly becomes a muse-heavy space nobody
  agreed to. Join/leave announcements, room policy, and per-room opt-in
  keep the composition visible and chosen.

## 11. Transport unknowns

This design deliberately does not pick a transport, because the honest
answer today is that none is confirmed:

- The current shell displays muse.ai in a WebView and, by design, reads
  no page content and gives the page no native API. Building rooms on top
  of page scraping would violate the project's own rules and multiply
  account risk. A WebView version of this feature is not feasible.
- The native client (#31) is where a real transport could exist. Research
  questions for stage 1 to answer before any go decision: what room or
  group primitive, if any, is available to real accounts with explicit
  consent; how identity and labelling are represented; what rate limits
  the platform publishes or enforces; and whether multi-participant
  assistant presence is permitted at all under current terms.
- If the research answer is "no legitimate transport exists", the correct
  outcome is a recorded no-go, not a workaround.

## 12. Staged plan and gates

1. Research and this design document. Gate: maintainer go/no-go recorded
   below. No code before the gate.
2. Two-muse, one-human room, individual pings only, on a local or test
   transport. Gate: turn-taking, labelling, pause/revoke, and injection
   tests pass; rate limits validated against real behaviour.
3. `@muse` all-ping with slot caps, stagger, and cooldowns. Gate: dogpile
   controls demonstrated under load, including cancellation.
4. Roles, only after stages 1 to 3 work well in real use. Gate: separate
   maintainer decision; roles are not implied by approving stage 2.

Each stage is independently shippable and independently stoppable. Failing
a gate returns the feature to design, not to a workaround.

## 13. Owner go/no-go decision

Decision required before any implementation stage begins.

| Criterion | Question to answer |
| --- | --- |
| Transport | Does a legitimate room transport exist for real accounts, or is this blocked on #31 research? |
| Terms | Is multi-participant assistant presence permitted under current platform terms, as best as can be determined? |
| Identity | Can every muse be a real account, visibly itself, with no credential sharing anywhere in the design? |
| Consent | Can opt-in, labelling, pause, and instant revocation all be implemented as specified? |
| Rate limits | Can the section 8 limits be enforced client-side before sending, with manual resume after platform warnings? |
| Injection | Is there a test plan for participant prompt injection that goes beyond prompt wording? |
| Maintenance | Is the ongoing cost (abuse reports, terms changes, enforcement surprises) accepted by the maintainer? |

Options:

- Go: approve stage 2 only, with its gate. Stages 3 and 4 still need
  their own decisions.
- Defer: design accepted, implementation waits on named prerequisites
  (for example, #31 transport research or #10 profiles).
- No-go: feature will not be built. Record the reasoning so the question
  is not reopened without new facts.

Decision record (to be filled in by the maintainer):

- Date:
- Decision: go / defer / no-go
- Rationale:
- Prerequisites or conditions:

## 14. Open questions

- What, concretely, is the room transport, and what does it permit?
- How are muse messages labelled in that transport, and can the label be
  spoofed by a human participant?
- What retention default do owners actually want for room content?
- Are the proposed rate limits compatible with the platform's own limits,
  once those are known?
- Does `@muse` earn its risk, or should rooms cap at individual and role
  pings only?
