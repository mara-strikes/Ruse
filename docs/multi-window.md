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

- Tray, hotkeys, zoom, compact shell chrome, downloads, permissions
  and the webview hooks still look up the `main` label or act on
  the primary slot (gate 2b). A summon, hide, destroy or zoom
  aimed at one window must not land on the other. Downloads
  bookkeeping is process-wide and is keyed per label there.
- The threshold watch, destroy-now, crash rebuild and suspend retry
  operate on the primary slot. Each window needs its own hidden
  clock check and rebuild path, keyed by label.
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
   was invoked for. Gate 2a (state accessors, windowing actions,
   mini state in the slot) is done; see above. Gate 2b remains:
   tray, hotkeys, zoom, shell chrome overlays, downloads,
   permissions and webview hooks, plus the `profile-*` window
   pattern in `src-tauri/capabilities/default.json`, verified
   against the Tauri capability schema in the same slice.
3. Per-slot threshold watch, destroy, suspend retry and crash
   rebuild.
4. Tray and single-instance rules: per-profile live state, total
   memory, which window a summon brings forward, and a new-window
   entry that consults the memory guard and explains a refusal.
5. A Windows check with two profiles live at once, including
   different GPU modes, sign-in isolation, hide and destroy of one
   window while the other stays up, and a memory reading against
   the 600 MiB estimate.

Only after gate 5 should profile switching stop restarting the app.
