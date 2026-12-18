# Native client: architecture and proof plan

Status: design and proof plan for #31, under epic #16. Nothing in this
document is shipped. There is no native client in Ruse today, no live
protocol code, and no date promised. This document exists so the proof
can be run in small stages and stopped early if the numbers or the
protocol do not support it.

The README progression table is the public status summary. This document is the detail behind the native line of
that table and deliberately does not duplicate it.

## Disclaimer

Ruse is unofficial. It is not made by, endorsed by, or affiliated with
muse.ai or Meta, and nothing here may suggest otherwise. A native
client would talk to the service through an unofficial, reverse
engineered protocol. That can break at any time, without notice, and a
break is not a bug anyone upstream owes us a fix for. Anyone using it
does so with their own account, at their own discretion and their own
risk. The shell fallback (the hosted page in WebView2) stays available
for exactly that reason, and native mode must never become the only way
in unless it is proven reliable, which it may never be.

## Branching policy

There is no long-lived native branch. This repository is main-only.
Native work lands the same way everything else does: short PR branches,
merged to main behind an experimental flag or opt-in while it is
unproven, or left as an unmerged PR if it is not ready to merge even
behind a flag. A branch that lives for weeks collecting native work is
how the shell and the native client drift into two different apps, and
that is explicitly not the plan. Each stage below is sized to be one
short branch, one PR, and one reviewable diff.

## Specification ownership

This document, together with the replay fixtures and event shapes under
`ui/native-replay/`, is the canonical specification for the native and
protocol surface that ships in Ruse. Experimental protocol work may be
explored privately before it is ready to describe in public, but it does
not become part of the shipped surface by existing elsewhere: anything
adopted must land here first, as an update to this document and, where the
event shapes change, to the replay fixtures, so there is exactly one
specification to implement against and to review. If a private experiment
and this document disagree, this document is the one that describes what
Ruse ships.

## Where Ruse is today

The shipped app is a Tauri 2 shell in Rust (`src-tauri/`) hosting the
muse.ai page in the system WebView2 runtime on Windows. The shell
owns the tray, hotkeys, window lifecycle, downloads, dialogs,
notifications, zoom, the updater, and the memory states: visible,
hidden and suspended, optionally destroyed past a threshold leaving
only the small Rust shell (about 7.4 MB measured), and quit. Sign-in
happens on the hosted page itself, inside the window. The app never
sees the password.

That design has a hard minimum cost. While a chat is actually being read or
streamed, the cost is a browser tab: the fixed v1 reference numbers in
`TESTING.md` put visible resting at 657.7 MB total working set on the
reference machine. Suspending and destroying help when the window is
away, and they do nothing while it is in use. Multi-account presence
multiplies that cost by the number of accounts kept live, which is the
problem epic #16 addresses.

The boundary that already governs the shell governs this work too:
the shell chrome is part of this project; hosted page internals are not. No page injection
is added for the native client, and the one existing approved
click-forwarding script in `webview_hooks.rs` is not widened, reused,
or treated as a precedent for reading page content. Native mode does
not scrape the page, does not read the WebView profile, and does not
borrow the hosted session. If it cannot work without doing those
things, that is a stop condition, listed below, not a workaround to find.

## What native means here

Native means all three of these at once:

1. No WebView. In native-only mode, zero `msedgewebview2` processes
   owned by the app exist. That is measurable, and the process count
   column from the #20 measurement work is the evidence, not a claim in a
   README.
2. A renderer built for this project. The transcript, composer, and chat list are drawn
   by code in this repo, with a bounded message model, virtualized
   rows, and a layout cache with a hard size limit. A different
   embedded browser, a hosted page presented as native, or a web UI
   served locally all fail this definition.
3. A protocol client underneath. Messages arrive as normalized events
   from a transport adapter, the same adapter interface the replay
   proof uses, so the renderer never knows or cares whether events
   came from a fixture file or, later and only if the gates pass, the
   real service.

Native does not mean: a rewrite of the shell, a new sign-in flow,
automation orchestration (#32, deferred behind this), the compute HUD
(#14), or the compact shell mode (#34). Those are separate pieces that
may one day build on a proven native client. None of them is a reason
to start one.

## Architecture sketch

Three layers, separated so each proof stage can fail
without taking the others with it.

### Transport adapter

One interface, two implementations, built in that order:

- Replay adapter (stage 1): reads synthetic fixture transcripts from
  local files and emits the same normalized events a live transport
  would: conversation list, history page, message appended, streaming
  delta, stream finished, error, presence change. Fixtures are
  invented content, never exported real chats. Replay mode is always
  labelled as replay in the UI, so a screenshot cannot be mistaken for
  a live session.
- Live adapter (stage 4, gated): speaks the unofficial protocol
  described by the stage 3 specification, read-only first. It is the only layer
  allowed to know protocol details. Everything above it sees
  normalized events or a typed error.

The adapter owns reconnect and backoff policy, event ordering, and
deduplication. It does not own rendering, storage of drafts, or
account policy.

### Transcript store and renderer

- A bounded in-memory store per open conversation: message model,
  streaming buffer for the in-flight reply, and a layout cache with an
  explicit entry and byte cap. Long histories page in; they do not all
  stay laid out. If 500 turns dominate memory, the fix is visible-row
  rendering and bounded caches, profiled, before any scope grows.
- Streaming deltas are coalesced before layout. A token at a time must
  never trigger a full transcript relayout.
- Markdown and code rendering is a deliberate subset: paragraphs,
  lists, emphasis, links, inline code, fenced code with plain or
  lightly highlighted text, tables if they prove cheap. Anything
  outside the subset renders as readable plain text, never as a blank
  or a crash. Feature parity with the hosted page is not a goal.
- The transcript follows the #5 palette direction: pure #000
  background, spacing and text weight separate turns, only the
  composer and open menus raised slightly above black, blue used
  sparingly for focus and selection, no persistent glow or animated
  backgrounds in message rows.

Renderer technology is a stage 1 decision, made against the budgets
below, not before. The candidates range from a native Windows surface
drawn by our own code to a lightweight Rust GUI toolkit. The test is
the same for all of them: measured RAM with a long history, scroll
frame times, text quality at fractional scaling, accessibility tree
support, and how much framework weight arrives with it. A toolkit that
consumes the RAM saving it is meant to provide is disqualified by its
own numbers.

### Shell integration

Two options are under consideration, to be decided by the replay proof:

- Same process: the native surface lives in a window the existing
  shell owns, reusing tray, hotkeys, config, logging, and the memory
  ladder. Less machinery, but a renderer fault is a shell fault.
- Supervised child process: the shell starts, watches, and can restart
  a native client process per profile. Better isolation and accurate
  per-account memory accounting, at the cost of IPC and lifecycle
  work.

Either way, the shell remains responsible for window state, profile identity,
and the choice of surface. Native mode is an opt-in per profile behind
an experimental flag, off by default, with the WebView surface one
toggle away and no data loss when switching back. Drafts typed in
native mode are the shell's responsibility to preserve across hide,
destroy, and surface switches, tested the same way #20 tests draft
preservation on hide and restore.

## Stages, in order

Each stage is a short PR branch (see the branching policy). A stage
does not start until the previous stage has reported, and the report
consists of numbers or a specification.

### Stage 1: replay renderer proof

Goal: prove the project's renderer can display a realistic transcript with
no WebView and no network.

In scope: replay adapter, synthetic fixtures (empty chat, 500 turns
with code, one long streaming reply, error and reconnect states),
transcript and composer UI, labelled replay mode, experimental flag,
off by default.

Out of scope: any network code, any sign-in, any protocol research
beyond what fixture shapes need, send path (composer may accept text
and show it as a local echo marked unsent, nothing more).

Acceptance: native-only mode runs with zero app-owned WebView2
processes; the 500-turn fixture scrolls within the budgets below;
streaming fixture appends without full relayout; screenshots at narrow
laptop width showing a long reply, code, selection, and keyboard
focus, per #5.

Stop condition: no renderer candidate meets the scroll and RAM budgets
on the reference-class hardware, or text rendering quality is visibly
worse than the hosted page in a way settings cannot fix.

### Stage 2: RAM checkpoint (#20)

Goal: the table used for the go/no-go decision. This is #20's measurement work applied to
both surfaces on the same machine, same synthetic conversation, one
profile, release builds, median of three runs, private working set and
private bytes in MiB, all app-owned WebView2 processes counted once,
unrelated Edge excluded, no chat contents in logs.

Rows: settled empty, 500 turns with code, streaming peak, 60 seconds
hidden, destroyed where applicable, restore time, ten open and close
cycles with retained memory checked. Native rows use replay and say
so. Build IDs and runtime versions recorded.

Acceptance: a completed baseline table in the repository (in the #20
`docs/ram-baseline.md` format) and a written go/no-go assessment against
the budgets below, posted on #31.

Stop condition: native active RAM is not meaningfully better than
WebView2 while reading and streaming. Meaningfully is defined in the
budgets section before the run, not negotiated after it. If the saving
only appears when hidden, the existing suspend and destroy ladder
already provides that, and the premise of #16 changes.

### Stage 3: protocol spec and research

Goal: a written specification of what the service exposes, in plain
language:
endpoints or channels as observed, event shapes, ordering and
deduplication rules, what a session is and how it is established, rate
limits as observed, and what breaks when any of it changes. The doc
states plainly that the protocol is unofficial and reverse engineered
and can break.

Hard boundary for this stage: research and writing only. No credential
capture, no session token handling, no live authentication code, no
page injection, no reading the WebView profile. If understanding the
protocol appears to require any of those, the stage stops and reports
that as a finding for the maintainers; it does not improvise.

Acceptance: a specification document in the repository, reviewed, with
an explicit list of unknowns. Every unknown that touches authentication
or secrets is deferred as a maintainer question (see security
boundaries), not answered by this stage.

Stop condition: the protocol is unstable across short observation
windows, event ordering cannot be made reliable, or authentication
cannot be done without credential handling that is out of bounds for
this project.

### Stage 4: read-only live proof

Goal: one profile, a maintainer's own account, and live events rendered
by the stage 1 renderer through the stage 3 specification. Read-only: list
conversations, open one, receive streaming replies to messages sent
from elsewhere. No sending from Ruse.

Gated on stages 1 to 3 passing and on the maintainers answering the
deferred questions about secrets. This is the first stage that touches
the real service, and it is deliberately the smallest step that proves
the chain end to end.

Acceptance: a recorded session (numbers and screenshots, no chat
contents in logs) showing live history and a streamed reply in native
mode, zero WebView2 processes, RAM row added to the baseline table,
and a clean fall back to the WebView surface when the live adapter is
switched off or errors.

Stop condition: live behaviour diverges from the specification in ways
that need constant correction, the service restricts the client, or
stability requires reconnect logic aggressive enough to resemble abuse.

### Stage 5: send path

Goal: compose and send from native mode, with clear states: sending,
sent, failed, retry. Draft preservation across hide, destroy, restart,
and surface switch. Attachments only if the spec covers them cleanly;
otherwise explicitly out of scope, with the WebView surface as the
route for them.

Acceptance: send, failure, and retry proven against a maintainer's
account; a draft survives every lifecycle transition #20 tests; a
failed send never silently duplicates or drops a message.

Stop condition: send semantics cannot be made at-most-once from the
client side, or failure states cannot be told apart from success.

### Stage 6: multi-account and persistent integration

Goal: the outcome #16 is aiming for. Native profiles under the profile
system (#7, #8, #9, #10), persistent presence per #15, per-profile
accent and window state, and the account rail (#24) once switching
between accounts is inexpensive. Each additional idle account should
cost the marginal budget below, not another browser.

Acceptance: two or more native profiles live at once inside the
multi-account budget, switching by hotkey and rail, state restored
after restart, WebView fallback still per profile.

Stop condition: the marginal cost per account grows toward WebView
levels once presence and history are real, or profile isolation cannot
be maintained.

## Performance budgets

Proposed budgets, to be confirmed or revised in writing before stage 2
runs, then treated as pass or fail. Reference points are the fixed v1
numbers: 657.7 MB visible resting total working set, 310.8 MB hidden
private, 7.4 MB destroyed shell, on the reference machine in
`TESTING.md`. Budgets are private bytes for the whole app-owned
process tree unless stated, median of three, same machine and workload
for both surfaces.

| Measure | Budget | Why |
| --- | --- | --- |
| Native, one account, settled empty | 200 MiB or less | Must be well under the hidden WebView figure while visible |
| Native, 500 turns with code | 300 MiB or less, and at most half the WebView2 figure for the same fixture | The central claim of the native client |
| Native, streaming peak | Settled figure plus 50 MiB or less | Delta coalescing works, no leak per token |
| Native, hidden 60 seconds | 100 MiB or less, 0 percent CPU at rest | Presence must be inexpensive for multi-account use to be viable |
| Marginal idle account (stage 6) | 30 MiB or less each | Required for #16 |
| Retained after 10 open and close cycles | Within 10 percent of first cycle | No slow memory leak |
| Scroll, 500 turns | p95 frame 33 ms or better on reference-class hardware, no frame over 100 ms in steady scroll | Long histories are the renderer risk |
| Streaming append | No full transcript relayout per delta, input latency under 50 ms while streaming | Typing during a reply must stay responsive |
| Time to first paint, replay | Under 1 second from summon on the reference machine | Summoning is a core shell action |

If a budget is missed, the stage reports the miss and the profile
behind it. Budgets change only by a written revision with reasons,
before a re-run, never retroactively to turn a miss into a pass.

## Evidence that would stop the work, and evidence that would validate it

Any one of these stops the work:

- Stage 2 shows native active RAM is not meaningfully better than
  WebView2 while reading and streaming, by the budgets above.
- The protocol is unstable, undocumented in ways that matter, or
  changes faster than a small project can follow.
- Authentication cannot be done without credential capture, session
  token handling, or page injection, all of which are out of bounds
  for this project. This is a policy decision, not a technical one,
  and it is final unless the maintainers decide otherwise in writing.
- The renderer performs poorly on long histories after profiling of
  visible-row rendering and bounded caches.
- Live use is restricted by the service, or keeping the client
  working starts to require behaviour that looks like evasion.

All of these together, in stage order, validate it:

- Replay proof at budget with zero WebView2 processes.
- A baseline table showing the saving while active, not only hidden.
- A protocol specification with a short, explicit list of unknowns.
- A read-only live session on a maintainer's account, stable across
  reconnects, with clean fallback.
- Only then: send path, then multi-account at marginal budget.

A validated native client still ships as experimental and opt-in
first, with the disclaimer in the UI where the toggle is, not only in
this document.

## Risks

| Risk | Description | Mitigation in this plan |
| --- | --- | --- |
| Protocol breakage | Unofficial protocol changes, native mode stops working, possibly mid-conversation | WebView fallback per profile, typed errors, accurate UI state, no silent retry storms |
| Authentication barrier | Sign-in may not be separable from the hosted page without out-of-bounds handling | Stage 3 finding, maintainer questions deferred, stop condition named in advance |
| Renderer weight | Toolkit or layout costs consume the RAM saving | Budgets measured in stages 1 and 2 before live work exists |
| Long-history performance | 500 turns, code blocks, tables | Virtualized rows, bounded layout cache, profile before expanding scope |
| Feature scope growth | Attachments, voice, rich cards, and every hosted-page feature demanded at once | Deliberate markdown subset, explicit exclusions, fallback surface for the rest |
| Account risk | Unofficial client use is at the user's own risk, stated plainly | Disclaimer at the start of this document, in the README, and at the toggle |
| Maintenance burden | Every protocol change requires ongoing work | Small adapter surface, specification document, willingness to retire native mode if changes become too frequent |
| Two-app divergence | Native and shell diverge on profiles, drafts, and state | Main-only branching policy; the shell owns identity and lifecycle |

## Security boundaries

- Stages 1 to 3 contain no credential capture, no session token
  handling, and no live protocol authentication. Not stubbed, not
  behind a flag, not in a test. Absent.
- No page injection is added at any stage. The hosted page is not
  scraped, its profile is not read, and its session is not borrowed.
- Replay fixtures are synthetic. Real chat contents never enter the
  repo, the fixtures, or the logs. Logs record shapes, counts, and
  timings, never message text, titles, or secrets.
- The live adapter, if it is ever built, is the only component that
  touches protocol details, and it fails closed: on an unrecognized
  event or auth state it stops and surfaces the error, it does not
  guess.
- Deferred for a maintainer decision, not decided by any stage: how authentication
  material would be obtained, where it would be stored, how it would
  be revoked, what happens on password change or sign-out elsewhere,
  and whether any of that is acceptable at all. Stage 4 does not
  start until those questions have written answers.

## Accessibility and touch

Native mode draws its own UI, so it is responsible for its own
accessibility. That is part of the definition, budgeted in stage 1,
not a later refinement.

- Full keyboard path: navigate conversations, move through the
  transcript, compose, send, switch surface, no mouse required.
  Visible focus at all times, blue focus indication per #5, never
  focus by colour alone.
- Screen reader exposure through the platform accessibility tree:
  message list as a list, each message readable in order, streaming
  updates announced politely without stealing focus or reading every
  token.
- Text scaling follows the system setting and the shell zoom keys.
  Layout holds at 200 percent scaling and at the 200 by 120 minimum
  window size the shell already supports.
- Touch is fully supported, matching the #24, #25, and #33 acceptance criteria:
  44 px minimum targets, tap and long-press paths, drag by touch, no
  hover-only actions anywhere in native chrome.
- Contrast on pure #000 is checked, not assumed. Reduced-motion
  setting honoured: no animated backgrounds, no persistent glow, per
  #5, and streaming appears as text arriving, not as effects.

## What stays shell, what becomes native

| Concern | Responsible component |
| --- | --- |
| Tray, hotkeys, summon and hide, memory states | Shell, unchanged |
| Window state, profile identity, per-profile accent | Shell, shared by both surfaces |
| Updater, installer, config file | Shell, unchanged |
| Hosted page, sign-in on the page, WebView2 lifecycle | Shell surface, stays as fallback |
| Transcript, composer, chat list rendering | Native renderer (stage 1) |
| Normalized events, reconnect, deduplication | Transport adapter (replay, then live if gated through) |
| Draft preservation across lifecycle | Shell guarantees, native composer supplies the draft |
| Downloads, dialogs, notifications | Shell, native mode calls the same paths |
| Automation orchestration, compute HUD, compact shell chrome | Not this work: #32, #14, #34 respectively |

## Follow-up issues to file

Listed here for a maintainer to file in order. Each is small: one short
branch and one PR.

1. Replay fixture set and event schema. Acceptance: synthetic fixtures
   for empty, 500 turns with code, streaming, error, and reconnect;
   normalized event types documented in code; no real chat content;
   fixtures load in a unit test.
2. Native transcript renderer behind experimental flag. Acceptance:
   replay mode labelled in UI, zero app-owned WebView2 processes,
   #5 palette, narrow-width screenshots with long reply, code,
   selection, and focus.
3. Scroll and streaming performance pass. Acceptance: p95 frame and
   input latency measured on the 500-turn fixture against the budgets
   in this document, numbers posted on the issue, layout cache caps in
   code and tested.
4. RAM baseline table filled for both surfaces (#20). Acceptance:
   median-of-three table in the repository, build IDs and runtime
   versions recorded, and a go/no-go assessment posted on #31.
5. Protocol specification document. Acceptance: a specification in
   plain language, a list of unknowns, wording that it is unofficial
   and can break, and no credential or token
   handling anywhere in the diff.
6. Accessibility and touch audit of the replay UI. Acceptance:
   keyboard-only walkthrough recorded, screen reader pass, 44 px
   targets verified, 200 percent scaling screenshots.
7. Read-only live adapter. Acceptance: gated on items 4 and 5 and on
   maintainer answers to the deferred questions about secrets; one
   profile, a maintainer's account, live history and a streamed reply
   rendered, and fallback proven.
8. Send path with clear states. Acceptance: sending, sent, failed,
   and retry distinct in UI; draft survives hide, destroy, restart,
   and surface switch; no silent duplicate or drop on failure.
9. Multi-account native profiles. Acceptance: two native profiles
   live inside the marginal budget, hotkey and rail switching, state
   restored after restart, per-profile WebView fallback intact.
10. Native mode retirement switch. Acceptance: one config change
    disables native mode everywhere and returns every profile to the
    WebView surface, tested, so a protocol break is an inconvenience
    and not a trap.

## Open questions for the maintainers

- The deferred questions about secrets in the security section.
  Nothing live starts without written answers.
- Renderer technology preference, if any, or leave it to the stage 1
  numbers.
- Same-process versus supervised child process, if the replay proof
  does not decide it on its own.
- How long native mode stays experimental and opt-in after stage 4,
  and what evidence would change that.

## References

- #31 native protocol client design, this plan's parent issue.
- #16 epic: Ruse as a client front-end.
- #20 RAM measurement, the stage 2 checkpoint.
- #5 OLED palette, transcript direction for the native renderer.
- #15 persistent sessions, #7 to #10 profile system, #24 account
  rail: the stage 6 integration surface.
- #34 compact shell mode: the shell chrome boundary this plan respects.
- `docs/native-protocol-spec.md`: the research-only protocol
  specification for stage 3, including its list of unknowns.
- `TESTING.md` fixed v1 numbers, the baseline every budget is assessed
  against.
