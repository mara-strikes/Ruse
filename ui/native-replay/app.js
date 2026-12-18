"use strict";
/* Native replay transcript prototype.
   Synthetic local data only: turns come from replay.json next to this
   file (or the embedded fallback when opened over file://). No network
   calls to any service, no credentials, no session state.
   Rendering is windowed: only turns near the viewport are DOM nodes,
   two spacers hold the height of the rest, measured heights are cached. */

const OVERSCAN_PX = 900;
const { MAX_MEASURED_CACHE: MEASURED_CAP, prefixSums: makePrefix,
  windowRange: calcWindow, percentile: pct } = window.replayWindowing;
const gate = window.nativeReplayGate(location.search);
const scroller = document.getElementById("scroller");
const turnsEl = document.getElementById("turns");
const spacerTop = document.getElementById("spacer-top");
const spacerBottom = document.getElementById("spacer-bottom");
const statusEl = document.getElementById("status");
const draftEl = document.getElementById("draft");

/* Embedded fallback so file:// opens work; replay.json is the fixture
   of record when served over http (python3 -m http.server). */
const FALLBACK = {
  seed: 20261217,
  turns: [
    { role: "user", text: "does this surface run without a network?" },
    { role: "assistant", text: "Yes. This is the embedded fallback fixture, used when the page is opened straight from disk. Serve the folder over http and it loads replay.json instead, with the long reply and the code block. Either way the turns are invented and nothing leaves the machine." }
  ],
  streamReply: "Streaming from the embedded fallback fixture, one chunk at a time. Only this last turn grows."
};

let turns = [];
let heights = [];        // measured or estimated px per turn
let prefix = [0];        // prefix sums of heights, rebuilt on change
let measured = [];
let streamText = "";
let selected = -1;
let renderQueued = false;
let streamTimer = null;

/* Markdown-lite: paragraphs, fenced code, inline code. Nothing else.
   Built with DOM nodes and textContent only, never innerHTML, so
   fixture text can never become markup. */
function appendInline(parent, text) {
  const bits = text.split(/`([^`]+)`/);
  bits.forEach((bit, i) => {
    if (!bit) return;
    if (i % 2 === 1) {
      const code = document.createElement("code");
      code.textContent = bit;
      parent.appendChild(code);
    } else {
      bit.split("\n").forEach((line, j, arr) => {
        if (line) parent.appendChild(document.createTextNode(line));
        if (j < arr.length - 1) parent.appendChild(document.createElement("br"));
      });
    }
  });
}

function buildBody(text) {
  const body = document.createElement("div");
  body.className = "body";
  const parts = text.split(/```(\w*)\n?/);
  for (let i = 0; i < parts.length; i++) {
    if (i % 2 === 1) continue; // language tag
    const chunk = parts[i];
    if (i % 4 === 2) {
      const pre = document.createElement("pre");
      const code = document.createElement("code");
      code.textContent = chunk.replace(/\n$/, "");
      pre.appendChild(code);
      body.appendChild(pre);
    } else {
      for (const para of chunk.split(/\n{2,}/)) {
        const t = para.trim();
        if (!t) continue;
        const el = document.createElement("p");
        appendInline(el, t);
        body.appendChild(el);
      }
    }
  }
  return body;
}

function estimateHeight(turn) {
  let h = 58; // label + padding + gap
  for (const para of turn.text.split(/\n{2,}/)) {
    if (para.startsWith("```")) {
      h += para.split("\n").length * 20 + 40;
    } else {
      h += Math.max(1, Math.ceil(para.length / 82)) * 25 + 12;
    }
  }
  return h;
}

function rebuildPrefix() { prefix = makePrefix(heights); }

function setTurns(next, note) {
  turns = next;
  heights = turns.map(estimateHeight);
  rebuildPrefix();
  measured = turns.map(() => false);
  selected = -1;
  renderWindow(true);
  if (note) setStatus(note);
}

function offsetOf(index) { return prefix[index]; }

function renderWindow(force) {
  const { start, end } = calcWindow(
    prefix, scroller.scrollTop, scroller.clientHeight, OVERSCAN_PX);
  if (!force && renderWindow.start === start && renderWindow.end === end) return;
  renderWindow.start = start;
  renderWindow.end = end;

  const frag = document.createDocumentFragment();
  for (let i = start; i < end; i++) {
    const t = turns[i];
    const article = document.createElement("article");
    article.className = "turn " + t.role +
      (i === selected ? " selected" : "") +
      (t.streaming ? " streaming" : "");
    article.dataset.index = String(i);
    article.tabIndex = -1;
    article.setAttribute("aria-label",
      "Turn " + (i + 1) + " of " + turns.length + ", " +
      (t.role === "user" ? "you" : t.role));
    const who = document.createElement("p");
    who.className = "who";
    who.textContent = t.role === "user" ? "you" : t.role === "system" ? "system" : "reply";
    article.appendChild(who);
    article.appendChild(buildBody(t.text));
    frag.appendChild(article);
  }
  turnsEl.replaceChildren(frag);

  /* Measure what we just rendered and cache it; spacers absorb the rest.
     The measured cache is capped (#41): past the cap the flags reset and
     heights fall back to their last values as estimates, so layout state
     stays bounded on arbitrarily long histories. */
  let heightsChanged = false;
  for (const el of turnsEl.children) {
    const i = Number(el.dataset.index);
    const h = el.offsetHeight + 10; // plus inter-turn gap
    if (!measured[i] || Math.abs(h - heights[i]) > 1) {
      heights[i] = h;
      measured[i] = true;
      heightsChanged = true;
    }
  }
  if (measured.filter(Boolean).length > MEASURED_CAP) {
    measured = turns.map(() => false);
  }
  if (heightsChanged) rebuildPrefix();
  spacerTop.style.height = offsetOf(start) + "px";
  spacerBottom.style.height =
    Math.max(0, offsetOf(turns.length) - offsetOf(end)) + "px";
  window.__replayMetrics = {
    turns: turns.length,
    domTurns: turnsEl.children.length,
    windowStart: start,
    windowEnd: end
  };
}

function queueRender() {
  if (renderQueued) return;
  renderQueued = true;
  requestAnimationFrame(() => { renderQueued = false; renderWindow(false); });
}
scroller.addEventListener("scroll", queueRender, { passive: true });
window.addEventListener("resize", () => { measured = turns.map(() => false); renderWindow(true); });

function setStatus(msg) { statusEl.textContent = msg; }
function nearBottom() {
  return scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 160;
}
function scrollToEnd() {
  renderWindow(true);
  scroller.scrollTop = scroller.scrollHeight;
  renderWindow(true);
}

/* Streaming: chunks append to the last turn only. */
function streamReply(fullText) {
  if (streamTimer) clearInterval(streamTimer);
  const turn = { role: "assistant", text: "", streaming: true };
  turns.push(turn);
  heights.push(estimateHeight(turn));
  rebuildPrefix();
  measured.push(false);
  const index = turns.length - 1;
  const chunks = [];
  let buf = "";
  for (const ch of fullText) {
    buf += ch;
    if (ch === " " || ch === "\n") { chunks.push(buf); buf = ""; }
  }
  if (buf) chunks.push(buf);
  let at = 0;
  const started = performance.now();
  if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
    turn.text = fullText;
    turn.streaming = false;
    heights[index] = estimateHeight(turn);
    rebuildPrefix();
    renderWindow(true);
    scrollToEnd();
    setStatus("stream done in one step (reduced motion), local fixture only");
    return;
  }
  streamTimer = setInterval(() => {
    const pinned = nearBottom();
    turn.text += chunks.slice(at, at + 3).join("");
    at += 3;
    measured[index] = false;
    heights[index] = estimateHeight(turn);
    rebuildPrefix();
    renderWindow(true);
    if (pinned) scroller.scrollTop = scroller.scrollHeight;
    if (at >= chunks.length) {
      clearInterval(streamTimer);
      streamTimer = null;
      turn.streaming = false;
      renderWindow(true);
      setStatus("stream done: " + chunks.length + " chunks in " +
        Math.round(performance.now() - started) + " ms, local fixture only");
    }
  }, 30);
}

/* 500-turn synthetic replay, generated from a seed so runs compare. */
function generateTurns(count, seed) {
  let s = seed >>> 0;
  const rnd = () => (s = (s * 1664525 + 1013904223) >>> 0) / 4294967296;
  const topics = ["memory ladder", "windowing", "composer focus", "code copy",
    "scroll anchoring", "selection", "streaming chunks", "draft restore"];
  const out = [];
  for (let i = 0; i < count; i++) {
    const topic = topics[Math.floor(rnd() * topics.length)];
    if (i % 2 === 0) {
      out.push({ role: "user", text: "turn " + (i + 1) + ": what about " + topic + "?" });
    } else if (i % 17 === 0) {
      out.push({ role: "assistant", text: "Turn " + (i + 1) + " on " + topic +
        ", with code so layout has something heavy to hold:\n\n```js\n" +
        "const turn = " + i + ";\nrenderWindow(turns, scrollTop);\n" +
        "// heights cached, spacers hold the rest\n```\n\n" +
        "The point is the DOM stays small while the history does not." });
    } else {
      const reps = 1 + Math.floor(rnd() * 3);
      out.push({ role: "assistant", text: ("Turn " + (i + 1) + " on " + topic +
        ": plain synthetic text, long enough to wrap a few lines at laptop " +
        "width and make the height cache earn its keep. ").repeat(reps).trim() });
    }
  }
  return out;
}

function load500() {
  const t0 = performance.now();
  const generated = generateTurns(500, 20261217);
  const t1 = performance.now();
  setTurns(generated);
  scrollToEnd();
  const t2 = performance.now();
  const m = window.__replayMetrics;
  m.generateMs = Math.round((t1 - t0) * 10) / 10;
  m.firstRenderMs = Math.round((t2 - t1) * 10) / 10;
  setStatus("500 synthetic turns: generated in " + m.generateMs +
    " ms, first window rendered in " + m.firstRenderMs + " ms, " +
    m.domTurns + " turn nodes in the DOM");
}

/* Perf evidence (#41): ?perf=1 loads the 500-turn fixture and scrolls
   it programmatically, recording frame and render times. Results land
   in the status line, window.__replayPerf, and a data attribute so a
   headless run can read them back. Budgets: docs/native-client.md. */
function runPerf() {
  load500();
  const loadMetrics = { ...window.__replayMetrics };
  scroller.scrollTop = 0;
  renderWindow(true);
  const frameMs = [];
  const renderMs = [];
  let frames = 0;
  let last = performance.now();
  const step = () => {
    const now = performance.now();
    if (frames > 0) frameMs.push(now - last);
    last = now;
    const t0 = performance.now();
    scroller.scrollTop += 650;
    renderWindow(false);
    renderMs.push(performance.now() - t0);
    frames++;
    if (frames < 140 && scroller.scrollTop + scroller.clientHeight < scroller.scrollHeight) {
      requestAnimationFrame(step);
      return;
    }
    const m = window.__replayMetrics;
    const perf = {
      turns: turns.length,
      domTurns: m.domTurns,
      frames,
      generateMs: loadMetrics.generateMs,
      firstRenderMs: loadMetrics.firstRenderMs,
      p95FrameMs: Math.round(pct(frameMs, 95) * 10) / 10,
      maxFrameMs: Math.round(Math.max(...frameMs) * 10) / 10,
      p95RenderMs: Math.round(pct(renderMs, 95) * 100) / 100,
      measuredCacheCap: MEASURED_CAP
    };
    window.__replayPerf = perf;
    document.body.dataset.perf = JSON.stringify(perf);
    setStatus("perf: " + perf.turns + " turns, " + perf.domTurns +
      " DOM turn nodes, p95 frame " + perf.p95FrameMs + " ms, max frame " +
      perf.maxFrameMs + " ms, p95 render " + perf.p95RenderMs + " ms");
  };
  requestAnimationFrame(step);
}

/* Keyboard path (#42): arrows move the selected turn, Home/End jump,
   Escape closes the menu and returns focus to its button. */
function selectTurn(index, focus) {
  if (!turns.length) return;
  selected = Math.min(turns.length - 1, Math.max(0, index));
  scroller.scrollTop = Math.max(0, offsetOf(selected) - 80);
  renderWindow(true);
  if (focus) {
    const el = turnsEl.querySelector('[data-index="' + selected + '"]');
    if (el) el.focus({ preventScroll: true });
  }
  setStatus("turn " + (selected + 1) + " of " + turns.length + " selected");
}
scroller.addEventListener("keydown", (e) => {
  if (e.key === "ArrowDown") { e.preventDefault(); selectTurn(selected + 1, true); }
  else if (e.key === "ArrowUp") { e.preventDefault(); selectTurn(selected - 1, true); }
  else if (e.key === "Home") { e.preventDefault(); selectTurn(0, true); }
  else if (e.key === "End") { e.preventDefault(); selectTurn(turns.length - 1, true); }
});

/* Selection: click a turn to select it, blue edge marks it. Text
   selection inside turns is native and untouched. */
turnsEl.addEventListener("click", (e) => {
  const el = e.target.closest(".turn");
  if (!el) return;
  if (window.getSelection().toString()) return; // selecting text, not the turn
  selected = Number(el.dataset.index);
  renderWindow(true);
});

/* Menu */
const menu = document.getElementById("menu");
const menuBtn = document.getElementById("btn-menu");
menuBtn.addEventListener("click", () => {
  const open = menu.hidden;
  menu.hidden = !open;
  menuBtn.setAttribute("aria-expanded", String(open));
  if (open) document.getElementById("menu-copy").focus();
});
menu.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    menu.hidden = true;
    menuBtn.setAttribute("aria-expanded", "false");
    menuBtn.focus();
  }
});
document.addEventListener("click", (e) => {
  if (!e.target.closest(".menu-wrap")) {
    menu.hidden = true;
    menuBtn.setAttribute("aria-expanded", "false");
  }
});
document.getElementById("menu-copy").addEventListener("click", async () => {
  menu.hidden = true;
  if (selected < 0) { setStatus("no turn selected, click one first"); return; }
  try {
    await navigator.clipboard.writeText(turns[selected].text);
    setStatus("copied turn " + (selected + 1) + " as plain text");
  } catch { setStatus("clipboard unavailable in this context"); }
});
document.getElementById("menu-top").addEventListener("click", () => {
  menu.hidden = true; scroller.scrollTop = 0; renderWindow(true);
});
document.getElementById("menu-end").addEventListener("click", () => {
  menu.hidden = true; scrollToEnd();
});

document.getElementById("btn-stream").addEventListener("click", () => streamReply(streamText));
document.getElementById("btn-500").addEventListener("click", load500);
document.getElementById("btn-reset").addEventListener("click", () => boot(true));

document.getElementById("composer").addEventListener("submit", (e) => {
  e.preventDefault();
  const text = draftEl.value.trim();
  if (!text) return;
  draftEl.value = "";
  turns.push({ role: "user", text });
  heights.push(estimateHeight(turns[turns.length - 1]));
  rebuildPrefix();
  measured.push(false);
  renderWindow(true);
  scrollToEnd();
  streamReply("Local synthetic reply. Your draft went nowhere, this text " +
    "came from a string in app.js, and the transcript above is invented.");
});
draftEl.addEventListener("keydown", (e) => {
  if (e.key === "Enter" && !e.shiftKey) {
    e.preventDefault();
    document.getElementById("composer").requestSubmit();
  }
});

async function boot(reset) {
  if (!gate.enabled) {
    document.getElementById("disabled").hidden = false;
    scroller.hidden = true;
    document.querySelector(".composer-wrap").hidden = true;
    for (const id of ["btn-stream", "btn-500", "btn-reset", "btn-menu"]) {
      document.getElementById(id).hidden = true;
    }
    setStatus(gate.retired
      ? "native replay is retired; the WebView surface remains the way in"
      : "native replay is off; enable the experimental flag to view it");
    return;
  }
  document.getElementById("disabled").hidden = true;
  let fixture = FALLBACK;
  let source = "embedded fallback fixture";
  try {
    const res = await fetch("replay.json");
    if (res.ok) { fixture = await res.json(); source = "replay.json"; }
  } catch { /* file:// or missing fixture: fallback stands */ }
  streamText = fixture.streamReply || FALLBACK.streamReply;
  const params = new URLSearchParams(location.search);
  if (params.get("perf") === "1") { runPerf(); return; }
  if (params.get("turns") === "500") { load500(); return; }
  setTurns(fixture.turns.map((t) => ({ ...t })),
    "replay loaded from " + source + ": " + fixture.turns.length +
    " synthetic turns, windowed rendering, no network");
  if (!reset) {
    if (params.get("shot") === "1") {
      /* Deterministic screenshot state: long reply in view, one turn
         selected, a text range selected, composer focused. */
      selected = Math.min(3, turns.length - 1);
      renderWindow(true);
      draftEl.focus();
      const el = turnsEl.querySelector('[data-index="' + selected + '"]');
      if (el) {
        scroller.scrollTop = Math.max(0, el.offsetTop - 134);
        renderWindow(true);
        const p = turnsEl.querySelector(
          '[data-index="' + selected + '"] .body p');
        if (p && p.firstChild) {
          const range = document.createRange();
          range.setStart(p.firstChild, 0);
          range.setEnd(p.firstChild, Math.min(46, p.firstChild.length));
          const sel = window.getSelection();
          sel.removeAllRanges();
          sel.addRange(range);
        }
      }
    } else if (params.get("stream") === "1") {
      streamReply(streamText);
    } else if (params.get("end") === "1") {
      scrollToEnd();
    }
  }
}
void boot(false);
