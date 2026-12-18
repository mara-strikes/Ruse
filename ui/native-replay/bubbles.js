"use strict";
/* Per-speaker chat bubble styles for the native replay renderer (#48).
   Pure data and math only: presets, validation, WCAG contrast, and
   theme export/import. No network, no credentials, synthetic data.
   A style slot exists per speaker kind so each can be styled
   independently: you, this assistant, other assistants, system rows,
   and tool/activity rows. */
const BUBBLE_SLOTS = Object.freeze(["you", "assistant", "other", "system", "tool"]);
const BUBBLE_PRESETS = Object.freeze(["minimal", "pill", "squared", "plain"]);
const MIN_CONTRAST = 4.5; // WCAG AA for normal text

const SLOT_DEFAULTS = {
  minimal: {
    you:       { background: "#000000", color: "#ffffff", radius: 6,  width: 100, align: "left",  density: "cozy",    border: false, glow: false, showName: true,  showAvatar: false },
    assistant: { background: "#000000", color: "#e8e8ea", radius: 6,  width: 100, align: "left",  density: "cozy",    border: false, glow: false, showName: true,  showAvatar: false },
    other:     { background: "#000000", color: "#cfd8e3", radius: 6,  width: 100, align: "left",  density: "cozy",    border: false, glow: false, showName: true,  showAvatar: false },
    system:    { background: "#101012", color: "#b9b9c2", radius: 6,  width: 92,  align: "center", density: "compact", border: true,  glow: false, showName: true,  showAvatar: false },
    tool:      { background: "#0a0a0c", color: "#a8c7a0", radius: 6,  width: 92,  align: "left",  density: "compact", border: true,  glow: false, showName: true,  showAvatar: false }
  },
  pill: {
    you:       { background: "#1d3a6e", color: "#ffffff", radius: 22, width: 78, align: "right", density: "cozy",    border: false, glow: false, showName: false, showAvatar: false },
    assistant: { background: "#17171a", color: "#e8e8ea", radius: 22, width: 86, align: "left",  density: "cozy",    border: false, glow: false, showName: true,  showAvatar: true },
    other:     { background: "#1c2430", color: "#e3ecf7", radius: 22, width: 86, align: "left",  density: "cozy",    border: false, glow: false, showName: true,  showAvatar: true },
    system:    { background: "#101012", color: "#b9b9c2", radius: 999, width: 92, align: "center", density: "compact", border: true, glow: false, showName: false, showAvatar: false },
    tool:      { background: "#0f1a12", color: "#b7ddb0", radius: 14, width: 92, align: "left",  density: "compact", border: false, glow: false, showName: true,  showAvatar: false }
  },
  squared: {
    you:       { background: "#101418", color: "#ffffff", radius: 2, width: 88, align: "right", density: "compact", border: true, glow: false, showName: true,  showAvatar: false },
    assistant: { background: "#0c0c0e", color: "#e8e8ea", radius: 2, width: 96, align: "left",  density: "compact", border: true, glow: false, showName: true,  showAvatar: false },
    other:     { background: "#0c1016", color: "#d7e3f2", radius: 2, width: 96, align: "left",  density: "compact", border: true, glow: false, showName: true,  showAvatar: false },
    system:    { background: "#101012", color: "#b9b9c2", radius: 2, width: 96, align: "center", density: "compact", border: true, glow: false, showName: true,  showAvatar: false },
    tool:      { background: "#0a0f0a", color: "#a8c7a0", radius: 2, width: 96, align: "left",  density: "compact", border: true, glow: false, showName: true,  showAvatar: false }
  },
  plain: {
    you:       { background: "#000000", color: "#ffffff", radius: 0, width: 100, align: "left", density: "cozy", border: false, glow: false, showName: true, showAvatar: false },
    assistant: { background: "#000000", color: "#e8e8ea", radius: 0, width: 100, align: "left", density: "cozy", border: false, glow: false, showName: true, showAvatar: false },
    other:     { background: "#000000", color: "#cfd8e3", radius: 0, width: 100, align: "left", density: "cozy", border: false, glow: false, showName: true, showAvatar: false },
    system:    { background: "#000000", color: "#b9b9c2", radius: 0, width: 100, align: "left", density: "compact", border: false, glow: false, showName: true, showAvatar: false },
    tool:      { background: "#000000", color: "#a8c7a0", radius: 0, width: 100, align: "left", density: "compact", border: false, glow: false, showName: true, showAvatar: false }
  }
};

function cloneStyles(styles) {
  const out = {};
  for (const slot of BUBBLE_SLOTS) out[slot] = { ...styles[slot] };
  return out;
}

function presetStyles(name) {
  if (!BUBBLE_PRESETS.includes(name)) throw new Error(`unknown bubble preset: ${name}`);
  return cloneStyles(SLOT_DEFAULTS[name]);
}

function defaultBubbleStyles() { return presetStyles("minimal"); }

/* WCAG 2.x relative luminance and contrast ratio for #rrggbb colours. */
function luminance(hex) {
  const match = /^#([0-9a-f]{6})$/i.exec(hex || "");
  if (!match) throw new Error(`colour must be #rrggbb: ${hex}`);
  const value = parseInt(match[1], 16);
  const channel = (shift) => {
    const c = ((value >> shift) & 0xff) / 255;
    return c <= 0.03928 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
  };
  return 0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0);
}

function contrastRatio(foreground, background) {
  const a = luminance(foreground);
  const b = luminance(background);
  const [light, dark] = a >= b ? [a, b] : [b, a];
  return (light + 0.05) / (dark + 0.05);
}

/* Slots whose text would be hard to read. The UI warns in plain
   language and refuses to export a theme in this state, so unreadable
   bubbles are never produced silently. */
function contrastProblems(styles) {
  const problems = [];
  for (const slot of BUBBLE_SLOTS) {
    const ratio = contrastRatio(styles[slot].color, styles[slot].background);
    if (ratio < MIN_CONTRAST) problems.push({ slot, ratio: Math.round(ratio * 100) / 100 });
  }
  return problems;
}

/* Black or white, whichever reads better on this background. */
function readableTextOn(background) {
  return contrastRatio("#ffffff", background) >= contrastRatio("#000000", background)
    ? "#ffffff" : "#000000";
}

const ALIGNMENTS = Object.freeze(["left", "right", "center"]);
const DENSITIES = Object.freeze(["compact", "cozy"]);

function validateSlotStyle(slot, style) {
  if (!style || typeof style !== "object") throw new Error(`${slot}: style must be an object`);
  luminance(style.background);
  luminance(style.color);
  if (!Number.isFinite(style.radius) || style.radius < 0 || style.radius > 999) {
    throw new Error(`${slot}: radius out of range`);
  }
  if (!Number.isFinite(style.width) || style.width < 40 || style.width > 100) {
    throw new Error(`${slot}: width must be 40 to 100 percent`);
  }
  if (!ALIGNMENTS.includes(style.align)) throw new Error(`${slot}: unknown alignment`);
  if (!DENSITIES.includes(style.density)) throw new Error(`${slot}: unknown density`);
  for (const key of ["border", "glow", "showName", "showAvatar"]) {
    if (typeof style[key] !== "boolean") throw new Error(`${slot}: ${key} must be true or false`);
  }
  /* Whitelist copy: imported themes can never smuggle extra keys in. */
  return {
    background: style.background.toLowerCase(),
    color: style.color.toLowerCase(),
    radius: style.radius,
    width: style.width,
    align: style.align,
    density: style.density,
    border: style.border,
    glow: style.glow,
    showName: style.showName,
    showAvatar: style.showAvatar
  };
}

function exportTheme(styles, name) {
  const clean = {};
  for (const slot of BUBBLE_SLOTS) clean[slot] = validateSlotStyle(slot, styles[slot]);
  return JSON.stringify({ kind: "ruse-bubble-theme", version: 1, name: name || "custom", slots: clean }, null, 2);
}

function importTheme(text) {
  const parsed = JSON.parse(text);
  if (!parsed || parsed.kind !== "ruse-bubble-theme" || parsed.version !== 1) {
    throw new Error("not a version 1 Ruse bubble theme");
  }
  const styles = {};
  for (const slot of BUBBLE_SLOTS) styles[slot] = validateSlotStyle(slot, parsed.slots && parsed.slots[slot]);
  return styles;
}

/* Which slot a transcript turn uses. Tool rows arrive as system turns
   flagged by the fixture; other assistants are named in the preview. */
function slotForTurn(turn) {
  if (turn.slot && BUBBLE_SLOTS.includes(turn.slot)) return turn.slot;
  if (turn.role === "user") return "you";
  if (turn.role === "system") return turn.tool ? "tool" : "system";
  return "assistant";
}

if (typeof module !== "undefined") {
  module.exports = {
    BUBBLE_SLOTS, BUBBLE_PRESETS, MIN_CONTRAST, presetStyles, defaultBubbleStyles,
    contrastRatio, contrastProblems, readableTextOn, validateSlotStyle,
    exportTheme, importTheme, slotForTurn
  };
}
if (typeof window !== "undefined") {
  window.replayBubbles = {
    BUBBLE_SLOTS, BUBBLE_PRESETS, MIN_CONTRAST, presetStyles, defaultBubbleStyles,
    contrastRatio, contrastProblems, readableTextOn, validateSlotStyle,
    exportTheme, importTheme, slotForTurn
  };
}
