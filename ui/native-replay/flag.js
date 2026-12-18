"use strict";
/* Experimental gate for the native replay renderer (#40).
   Off by default. The renderer runs only when the caller explicitly
   opts in with ?experimental=1 (or a stored opt-in passed in by the
   shell), and a retirement signal always wins over the opt-in (#44).
   Synthetic fixture data only; this gate grants no network access. */
function nativeReplayGate(search, stored) {
  const params = new URLSearchParams(search || "");
  const optIn = params.get("experimental") === "1" || Boolean(stored && stored.experimental);
  const retired = params.get("retired") === "1" || Boolean(stored && stored.retired);
  if (retired) return { enabled: false, retired: true, reason: "retired" };
  if (!optIn) return { enabled: false, retired: false, reason: "experimental flag is off" };
  return { enabled: true, retired: false, reason: "experimental opt-in" };
}
if (typeof module !== "undefined") module.exports = { nativeReplayGate };
if (typeof window !== "undefined") window.nativeReplayGate = nativeReplayGate;
