# Native replay transcript (experimental)

A static prototype of a native transcript surface for Ruse: pure black
transcript, turns separated by spacing and weight, composer and menus
slightly raised, blue only for focus and selection, no spellcheck
squiggle, no glow, no animated background, no branding.

It renders synthetic turns from a local fixture. It does not talk to
muse.ai or any other service, captures no credentials, holds no
session tokens, injects nothing into any page, and does not touch the
shell v1 WebView path. It is a proof slice for #31/#20, not a shipped
native client.

## Open it

Serve the folder so `replay.json` loads:

```sh
cd ui/native-replay
python3 -m http.server 8765
# then open localhost port 8765 in a browser
```

Opening `index.html` straight from disk also works; it falls back to a
small embedded fixture because browsers block `fetch` over `file://`.

Useful query strings: `?turns=500` loads the 500-turn synthetic replay,
`?shot=1` sets a deterministic screenshot state (long reply in view, a
turn and a text range selected, composer focused), `?end=1` starts at
the end of the fixture, `?stream=1` starts the fixture stream on load.

## What to poke

- **Stream reply** appends the fixture reply chunk by chunk. Only the
  last turn grows; the composer keeps its draft.
- **500 turns** generates a seeded 500-turn history in the browser and
  reports generation and first-render time in the status line.
- Click a turn to select it (blue edge), then Menu, Copy selected turn.
  Selecting text inside turns is native browser selection.
- Type in the composer and press Enter: your turn is appended and a
  canned synthetic reply streams back. Nothing is sent anywhere.

## Rendering note

Windowing: only turns near the viewport exist as DOM nodes (overscan
900px each side), two spacer divs hold the height of the rest, and
measured turn heights are cached so scrolling back does not re-measure.
Unseen turns use a text-length estimate that the cache corrects on
first render. At 500 turns the DOM holds a few dozen turn nodes, not
500. Known prototype limits: streaming re-renders the visible window
per chunk (fine at this size, wrong at scale), height estimates can
make the scrollbar thumb drift slightly before turns are measured, and
markdown support is paragraphs, fenced code and inline code only.

## What this proves, and what it does not

Proves: the transcript surface (long reply, code block, selection,
keyboard focus, composer, streaming append, 500-turn windowing) can be
built as plain local UI with no WebView in the surface itself.

Does not prove: any memory saving, any protocol, any live behaviour.
RAM numbers still need the #20 Windows sitting (same machine, same
synthetic conversation, median of three, WebView process count). No
live transport exists here and none should be added to this folder
without its own issue and an explicit owner call.

## Experimental flag, performance, accessibility

The renderer is off by default (#40). It runs only with an explicit
opt-in: `?experimental=1` here, or `experimental_native_replay: true`
in the shell config file, which is the decision point the shell
consults (`Config::native_replay_enabled`). Without the opt-in the page
shows a disabled notice and loads no fixture. A retirement signal
overrides every opt-in; see #44. The shipped WebView surface is
unchanged either way, and native mode has not shipped.

Performance (#41): `?experimental=1&perf=1` loads the 500-turn fixture
and scrolls it programmatically, reporting p95 frame time, maximum
frame time, p95 render time, and DOM turn count in the status line.
Windowing offsets are prefix sums with binary search, and the
measured-height cache is capped at 1000 entries. Pure logic lives in
`windowing.js` and `flag.js`, covered by `node --test
ui/native-replay/*.test.js`.

Accessibility and touch (#42): every control is at least 44px tall,
including at narrow widths; the transcript is keyboard navigable
(arrow keys move between turns, Home and End jump, Escape closes the
menu and returns focus); focus is visible and never colour alone;
`prefers-reduced-motion` disables transitions and makes streaming
arrive in one step; forced-colours mode keeps focus and selection
visible. Screen reader exposure (list/role markup plus a polite live region for
streaming announcements) and reduced motion are implemented in code.
A live 200 percent scaling / screen reader sitting on Windows still
needs a device session; the code-side audit is complete.

## Adjustable bubbles

With the experimental flag on, **Bubbles** opens per-speaker styling
(#48): you, this assistant, other assistants, system rows, and tool
rows each have their own slot. Presets (true black minimal, pill,
squared, no-bubble plain text) apply to all slots at once; fine
controls then adjust colour, text colour, corner radius, width,
alignment, density, border, glow, name, and avatar per speaker, with a
live sample preview that can switch between wide and narrow.

The contrast guard checks every slot against WCAG AA (4.5 to 1). If a
combination is hard to read, the panel says so in plain language,
offers a one-click text fix, and pauses theme export until every
speaker is readable, so unreadable bubbles are never produced
silently. Styles are saved per profile on this device
(`?profile=name` selects the slot until the profile system supplies a
real one) and export or import as a small versioned JSON theme file;
imports are validated field by field and unknown keys are dropped.
Changing bubbles re-measures turn heights while keeping the selected
turn anchored, and reduced-motion settings are respected.

## Retirement switch

Setting `native_mode_retired: true` in the shell config disables
native mode everywhere and returns every profile to the WebView
surface, whatever the experimental flag says (#44). The decision is
made in one place, `Config::native_replay_enabled`, and the replay
page mirrors it: a retirement signal overrides every opt-in and the
page explains that the WebView surface remains the way in. Clearing
the switch restores exactly what the experimental flag said; no other
config change is needed either way.
