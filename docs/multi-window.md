# Live multi-account windows: design and staging

Issue #7 asks for multiple profiles signed in at the same time, each
in its own window with its own WebView2 data directory. Profiles
already exist and switching restarts the app. This document records
what landed first, why a second live window is not safe yet, and the
exact gates that remain.

## What landed in the first slice

- `src-tauri/src/windows.rs`: a window registry keyed by profile. Each
  slot owns the state that used to be process-wide singletons in
  `AppCore`: phase, hidden clock, destroy and rebuild flags, recorded
  muse.ai pages, and the profile's resolved config and WebView2 paths.
- Per-slot config (gate 1): each slot owns its profile's `Config`,
  loaded from and saved to that profile's own config file.
  `AppCore::config_snapshot_for` and `AppCore::update_config_for` are
  keyed by profile id; `config_snapshot` and `update_config` remain as
  primary-slot wrappers, so existing single-window callers are
  unchanged. The config lives under the windows lock, which is now
  the config lock (see the lock-order note in `state.rs`).
- Label-keyed routing, first half (gate 2a): the `state.rs`
  accessors (phase, hidden clock, summon and rebuild pending,
  recorded pages, the destroy-allowed family, `begin_destroy`,
  `dispatch`, `destroy_now_refusal`, `rearm_hidden`) have
  label-keyed variants, and the `windowing.rs` actions (apply,
  summon, toggle, hide, destroy, destroy now, crash rebuild,
  recreate, geometry save and its settled save, and the window
  event handler) act on the window they were invoked for. Mini
  mode geometry and the settled-save bookkeeping live in the
  slot, not in process-wide statics. The un-suffixed names remain
  primary-slot wrappers for tray, hotkey and single-instance
  callers, so the one live window behaves exactly as before.
- Label-keyed routing, second half (gate 2b): the per-window
  handlers act on the window they were invoked for. Zoom
  (`set_for`/`step_for`/`reset_for`/`apply_for`) reads and writes
  that profile's config and rescales that window; only the primary
  window's zoom moves the tray checkmarks. Downloads bookkeeping
  is keyed by label: the in-flight count and the reserved-name
  ownership belong to the downloading window, while reserved names
  stay process-wide as a set so two windows never pick the same
  target in the shared downloads folder. Permission, webview-hook
  and profile-key handlers are installed per window from
  `create_window_in_for` and capture that window's label; the
  webview-hook flags (offline page shown, first muse.ai load,
  owed reload, suspend-on-first-load) and the external-link
  dedupe are per label, recorded pages go to that window's slot,
  and a process failure rebuilds or reloads that window.
  Shell chrome host routing is parameterised by host label
  (`sync_for`, `create_overlays_for`, `place_overlays`,
  `focus_host`, `page_navigate_for`, `navigation_state_for`,
  `page_go_for`, `open_downloads_for`); the overlay strips remain
  primary-only behaviour, so syncing or pressing the compact keys
  in a secondary window is a no-op and that page keeps its keys.
  `src-tauri/capabilities/default.json` lists `main` and the
  `profile-*` glob (the Tauri capability schema takes glob
  patterns in the windows list) with an empty permission set, so
  a secondary window gets exactly the Tauri API access the
  primary window has: none. The un-suffixed names remain
  primary-slot wrappers for tray and palette callers.
- Per-slot lifecycle (gate 3): the threshold watch iterates the
  live slots and checks each one against its own profile's
  `destroy_enabled` and `hidden_threshold_minutes`, its own hidden
  clock, and its own downloads in flight
  (`downloads_in_flight_for` for that label), dispatching the
  threshold to that slot only. A visible window is never destroyed
  by another slot's clock, and the download-hold log line is
  written once per hidden period per window, with the flag in the
  slot. Destroy, the suspend-on-first-load retry and crash rebuild
  wait on the specific label: the rebuild thread waits for that
  label to unregister, the retry is armed per label, the rebuild
  target and the rebuild-without-focus choice live in the slot,
  and a summon clears only its own window's focus flag. Destroy
  now was already label-routed in gate 2a and gated by that
  profile's own config.
- Only the primary slot is created, for the active profile, and it
  keeps the historical `main` label. A secondary window will be
  labelled `profile-<id>`; non-slug ids are refused a label.
- Registering a second slot for one profile, or a second slot with a
  taken label, is refused. Two windows can therefore never share a
  data directory or an address.
- Window creation and the window event handler take the label from
  the slot instead of a literal, and window creation takes its data
  directory from the slot's paths.
- Memory guard: the RAM watchdog stores its latest process-tree
  measurement on `AppCore`, and `ram::admit_additional_window` prices
  one more window (estimated 600 MiB) against the user's existing
  warning threshold before it opens. A threshold of 0 disables the
  guard, matching the existing warning. With no measurement yet, an
  additional window is refused rather than priced against a guess.
  The watchdog logs when the guard would refuse, so the estimate can
  be judged against real numbers before it gates anyone.

No second window is built, no tray entry was added, no data directory
moved, and nothing new is injected into the page. Behaviour is
unchanged: switching profiles still restarts Ruse.

## Why a second window is not safe yet

The state machine is per-window now, but the rest of the shell still
addresses one window:

- The tray and the global hotkeys still address the primary
  window: one active profile, restart-switch copy, one tooltip
  memory figure. Per-profile live state and the summon rule are
  gate 4.
- The single-instance handler summons the primary window. With
  several windows it needs a rule for which one comes forward, and
  the tray needs per-profile live state plus a total memory figure.
- GPU mode is per profile, and different browser arguments mean a
  different WebView2 environment. Two windows with different GPU
  modes in one process need a Windows check before they are allowed
  to coexist.
- Middle-click or tray "new window" entry points only make sense
  after the above. Adding the entry first would open a window whose
  close, hide and destroy behaviour is undefined.

## Remaining gates, in order

1. Per-slot config: load, snapshot, update and save keyed by profile,
   with the primary behaviour unchanged. Done; see above.
2. Label-keyed routing, so every handler acts on the window it
   was invoked for. Done: gate 2a (state accessors, windowing
   actions, mini state in the slot) and gate 2b (zoom, downloads,
   permissions, webview hooks, profile keys, shell chrome host
   routing, and the `profile-*` capability pattern); see above.
   Tray and global-hotkey routing is part of gate 4, where the
   per-profile tray rows and summon rule are decided.
3. Per-slot lifecycle: threshold watch, destroy, suspend retry
   and crash rebuild, keyed by label. Done; see above.
4. Tray and single-instance rules: per-profile live state, total
   memory, which window a summon brings forward, and a new-window
   entry that consults the memory guard and explains a refusal.
5. A Windows check with two profiles live at once, including
   different GPU modes, sign-in isolation, hide and destroy of one
   window while the other stays up, and a memory reading against
   the 600 MiB estimate.

Only after gate 5 should profile switching stop restarting the app.
