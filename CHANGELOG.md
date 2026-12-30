# Changelog

All user facing changes to Ruse. Versions match the installer version.

## [Unreleased]

Compact shell (experimental):

- The strip, account and accent context menus now carry underlined
  access keys, so pressing a row's letter picks it from the keyboard;
  the switch account submenu uses the position digits 1 to 9. A
  profile name containing `&` now shows the ampersand instead of
  turning the next letter into a menu key. In a strip, ArrowUp with
  nothing focused now lands on the last button instead of the second
  last, and Ctrl+Arrow is no longer treated as strip navigation.
- Pinning the sidebar is now a toggle: one press from hover or slim pins
  it expanded (and it stays expanded across restart), and unpinning
  returns it to hover summon. Before, the pin cycled through slim on the
  way, so a first press from the default hover mode silently turned
  hover-expand off instead of pinning. Slim is still available on the
  sidebar mode switch.

OLED black:

- `oled_black` now defaults to on for new profiles, so a fresh
  install gets true black page backgrounds without editing the config
  file. An existing explicit `false` is preserved; only a missing key
  takes the new default. The switch is reachable without the config
  file: the command palette lists **OLED black (next window launch)**
  under Settings, and the compact shell Settings button opens the
  palette filtered to settings. Turning it off and on again takes
  effect on the next window launch, as before.

Identity:

- Ruse uses its own Windows app identity and fresh local profile. Previous
  Ruse previews and Rusty Muse retain their existing files untouched. Sign in
  again after installing this build; no WebView2 data is imported.
- New folded-ribbon Ruse identity across the README, social preview, Windows
  installer, taskbar and tray. The neutral icon stays readable at small sizes,
  with the existing active-profile colour badge preserved in the tray.
- Ruse-owned surfaces use warm ivory and dusty orchid on true black. New
  profiles offer orchid as the first preset; existing saved accents stay intact.
  The hosted page, sign-in, settings and memory behaviour are unchanged.

Native replay (experimental):

- Copy selected turn, Back to top, and Jump to end in the native
  replay menu now return keyboard focus to the menu button and clear
  `aria-expanded`, fixing a keyboard/screen-reader trap. Escape and
  outside clicks already did this. The menu button toggle also clears
  `aria-expanded` correctly on close.
- Accessibility fixes for the native replay UI: bubble-panel
  checkboxes now meet the 44 pixel minimum touch target; the menu
  cycles focus with the arrow keys and has an accessible name;
  clicking a turn moves focus there; selection state is exposed with
  `aria-selected`; streaming chunks are announced through a polite
  live region.

Profiles:

- The tray menu gains a **Profiles** submenu. Each profile has its own
  sign-in, settings, window state, and zoom, and the menu shows each
  profile's disk usage once it has been measured.
- **Add account** seeds the new profile's settings from the current ones
  and starts signed out. **Rename profile** changes the display name and
  updates that profile's live window title, and the tray tooltip when it
  is the active profile, without a restart; the profile data and sign-in
  are untouched.
  **Delete profile** permanently deletes a profile that is neither active
  nor the default, after a confirmation that names it and defaults to
  Cancel.
- Each profile has an accent colour, chosen from presets or a custom
  hex under **Profiles**, then **Accent colour (active profile)**. It
  paints the window border and a square on the tray icon, and the
  window title names the active profile. Shell surfaces only; the
  page is never recoloured.
- `Ctrl+Alt+P` (or `Ctrl+Shift+P`) cycles to the next profile from
  anywhere, and `Ctrl+Shift+1` to `Ctrl+Shift+9` inside the window
  switch to the profile at that menu position; the **Profiles** menu
  and the tray tooltip show the position and shortcut. `Ctrl+1` to
  `Ctrl+9` no longer switch profiles and are reserved for chat
  navigation. `profile_cycle_hotkey` in the config file names another
  combination or turns the global hotkey off, and
  `profile_direct_hotkeys` set to `"off"` disables the direct
  selection keys.
- **Quiet notifications (this profile)** in the tray menu suppresses
  shell toasts and the download dialog for the active profile only.
  The tray tooltip names the active profile and, once measured, the
  memory in use.
- A new profile copies shell preferences such as OLED black, GPU
  mode, and the destroy threshold. It does not copy window geometry,
  the status endpoint, update bookkeeping, or any sign-in data.
- Switching profiles with a live window asks first, because an
  unsent draft would be lost in the restart. The shell cannot see
  the draft without reading the page, so it warns about the risk
  rather than claiming a draft exists.
- Switching profiles restarts Ruse. The active profile is named in
  words in the tray menu and, with the experimental compact shell
  on, in its context menu under **Switch account (restarts Ruse)**.
- Each tray profile row now says whether that profile's window is
  live, destroyed or not open, and **Profiles**, then **Open in new
  window** opens a profile in its own window. The memory guard is
  consulted first and a refusal shows its figures. Parallel
  windows stay off by default behind
  `experimental_parallel_windows` in the active profile's config
  file; while it is off the entry explains the refusal and
  switching keeps restarting Ruse. With it on, a summon brings
  forward the most recently used live window.
- The tray memory line and tooltip now name the figure as the
  process-tree total and show how many windows are live, instead
  of attaching the total to the active profile alone.
- The default profile keeps the existing data folders exactly, so an
  upgraded install keeps its sign-in, settings, and window state with
  nothing moved or copied. Other profiles live under `profiles\<id>\`,
  and the registry is `profiles.json` beside `config.json`. A corrupt
  registry is renamed aside and Ruse starts on the default profile,
  leaving the other profile folders untouched.
- Downgrading to a build from before profiles is safe for the default
  profile. The old build ignores `profiles.json` and `profiles\`; if a
  different profile was active, it starts on the default profile's data.

Native window border:

- The native window outline is now its own per-profile setting,
  `window_border`, separate from the account accent. `system` keeps
  the Windows default, `profile-accent` follows the active registry
  accent, `none` removes it, and a `#rrggbb` colour paints it. The
  default stays `system`, so no existing install changes appearance
  on upgrade, and an invalid hand-edited value falls back to
  `system`. The tray gains **Set native window border…** and the
  command palette a **Native window border** entry; both save the
  value for the active profile and repaint the live window without a
  restart.
- The hidden-window destroy delay is now editable without opening
  the config file: the tray gains **Set hidden-window memory
  recovery delay…** and the command palette a matching entry. Both
  validate 1 to 1440 minutes, save to `hidden_threshold_minutes` for
  the active profile, and leave a failed write without changing the
  running timer. They never turn **Enable destroy** on; that remains
  the separate gate.
- The command palette gains **Rename current profile** and **Change
  current profile accent** entries, routed to the same flows the tray
  menu uses.
- Measured profile disk usage now walks the folders off the UI
  thread, and the tray reloads profile rows on the main thread so a
  native menu write never races the scan.

Command palette:

- `Ctrl+K` inside the window opens a centered command palette
  listing profiles, shell actions and settings toggles, grouped
  and fuzzy searched. Arrow keys, Enter and Esc work, mouse and
  touch targets are at least 44 pixels, reduced motion is
  honoured, and the palette is announced as a dialog. Profile
  rows switch through the same path as the tray menu, including
  the restart confirmation; settings rows toggle through the tray
  menu handler, so the check marks agree afterwards.
- The palette works with compact shell mode on or off and never
  resizes the page, so the chat does not reflow. It is a shell
  owned overlay window created on first use and closed with the
  main window. The search query never leaves the palette page,
  and the hosted page is not read or injected into.
- `command_palette_enabled` in the config file is the kill
  switch, on by default. While it is off no palette window is
  created and `Ctrl+K` reaches the page untouched. `Ctrl+K` is an
  in-window key only, never a global shortcut.
- Chat search and new side chat are not in the palette yet. They
  need the native renderer and the chat navigation work; no
  placeholder rows are shown for them. The temporary chat rows
  (new and convert to saved) are shell owned and wired.

Temporary chat:

- A temporary chat is a disposable, unsaved window on muse.ai with
  its own fresh profile data and a `Temporary chat` title suffix, so
  it is clearly marked and never mistaken for a saved conversation.
  `Ctrl+Shift+N` opens it (or focuses the one already open), and the
  command palette offers **New temporary chat** and **Convert
  temporary chat to saved**. Converting asks first, then the window
  stops being disposable and its data is kept. Closing a temporary
  chat with unsaved input asks before discarding it, and switching
  profiles warns while one is open with unsaved input. Only one
  temporary chat exists at a time, its data is profile scoped, and
  the page is never read or injected into.
- A temporary chat folder now carries a disposable marker, removed
  when the chat is converted to saved. At startup Ruse removes
  marked temporary folders left behind by a quit, crash or kill
  that never ran the clean close cleanup, so their local browser
  data does not survive indefinitely. Converted folders, which keep
  the same name, are never removed by this recovery.
- A temporary chat now refuses to open when its folder or disposable
  marker cannot be created, instead of opening on storage a crash
  could strand unmarked. The refused folder is left in place, never
  wiped, and startup recovery keeps it like any other unmarked
  folder.

Experimental compact shell chrome:

- A new `experimental_compact_shell` config switch, off by default.
  When it is on, slim shell owned strips sit at both edges of the
  window: back, forward, reload and home on the left with expanded,
  slim and hover sidebar modes, and an auto hiding inspector on the
  right with shell and window tabs. The strips overlay the page, so
  expanding one never resizes the page or reflows the chat, and the
  hosted page is not injected into or restyled. The page's own
  sidebar and inspector remain page owned; this chrome sits beside
  them rather than replacing them.
- Every hover behaviour has a touch equivalent: 44 pixel targets,
  tap to expand, long-press for the context menu, edge swipe to open
  and close. The keyboard path is Ctrl+Shift+B for the sidebar,
  Ctrl+Shift+I for the inspector and Ctrl+Shift+C to turn the mode
  off, plus arrow keys, Shift+F10 and Esc inside the strips. While
  the mode is off those keys pass through to the page untouched.
- Right-clicking a strip opens a short native context menu with the
  pin states checked, and the compact shell switch
  itself at the bottom. Turning the mode off closes both strips and
  restores the standard shell exactly; the panel choices are kept
  for the next time it is turned on.
- Each strip is a small WebView2 window with its own profile folder,
  so the mode spends some memory the standard shell does not. The
  left strip carries the account rail below.
- The inspector keyboard path now completes: `Ctrl+Shift+I` shows the
  panel and moves focus into it, tab and pin changes keep focus on
  the control used, and `Esc` or the shortcut again returns focus to
  the chat. A pinned inspector stays open on toggle, matching `Esc`
  and hover leave, and hover summon still never takes focus from
  the composer.

Account rail:

- With the experimental compact shell on, the left strip carries an
  account rail: one 44 pixel button per profile, painted in the
  profile accent colour with its initials, since the shell has no
  avatar source. The active account carries an accent ring and a
  dot that is filled while its window is live and hollow once the
  window is destroyed. Inactive accounts show no dot, because no
  window exists for them, and there is no unread badge.
- Clicking or tapping another account switches through the same
  path as the tray menu, including the restart confirmation, and
  the expanded rail states that switching restarts Ruse. Clicking
  the active account returns focus while its window is live and
  reopens the window once it is destroyed. The plus button adds an
  account through the existing new profile flow.
- Hover, keyboard focus and long-press show the account name in an
  app styled label inside the slim strip, and the expanded row
  shows the name, state and `Ctrl+Shift+digit` shortcut (while the
  direct profile keys are enabled). The slim
  strip window is 44 pixels wide and cannot float a tooltip
  outside itself, so the label lives in the strip and the expanded
  panel shows the name and state on each row.
- Right-click, long-press or `Shift+F10` on an account opens its
  own native menu: open or switch (stating that switching
  restarts Ruse), rename, accent colour presets and custom hex
  for that account, quiet notifications and destroy window now
  for the active account while its window is live, and delete
  profile below a separator, confirmed in plain language and
  disabled with the reason for the active and default profiles.
  A non-active account also offers open in new window, through
  the same memory guard and `experimental_parallel_windows`
  switch as the tray row, so while parallel windows are off it
  explains the refusal instead of opening anything.
  Right-clicking elsewhere in a strip still opens the strip
  context menu.
- Accounts can be reordered on the rail: drag with the mouse,
  long-press to lift and drag on touch, or focus an account and
  press `Alt+ArrowUp` or `Alt+ArrowDown`. The order persists and
  is the one order the rail, tray menu, command palette and
  `Ctrl+Shift+digit` all follow. `Esc` or dropping outside the
  rail cancels a drag and changes nothing.
- The rail exists only inside compact mode. Turning compact mode
  off closes both strips and restores the standard shell exactly.

Provider status strip:

- The tray menu gains a disabled status line. With the config-only
  `hud_status_endpoint` set, opening the menu reads provider
  reachability and shows how many providers answered and how long ago
  that was checked, labelled stale past the cache lifetime. It shows
  reachability only, never a remaining quota figure. Unset, which is
  the default, no request is made.

Mini mode:

- A tray **Mini mode** toggle collapses the window to the 200 by 120
  minimum as a status strip and expands it back to the exact
  pre-collapse position, size and maximized state. Mini geometry is
  never written over the saved normal geometry, and collapsing does not
  hide, suspend, or start the destroy clock. Double clicking the strip
  title bar also expands it.

Per-profile window restore:

- Window position, size and maximized state are stored per profile
  (`gpu-on`, `gpu-off`) under `window_by_profile`, so switching GPU mode
  no longer inherits the other mode geometry. The legacy `window` field
  mirrors the active profile, existing configs seed their active profile
  from it, and geometry is saved once a move or resize settles, so it
  survives a crash or a hard kill.

Memory line and warning in the tray:

- The tray menu shows the private working set of the shell plus its
  WebView2 descendants in MiB, refreshed when the menu opens and once a
  minute. No number is shown before the first successful read, and a
  failed read clears it.
- The optional `ram_warning_threshold_mib` config threshold is off by
  default, because no measured baseline has landed yet. When set, it
  warns once per threshold crossing.
- The warning offers Destroy now only through the existing Enable
  destroy gate. It never destroys on its own.

The Ruse rename:

- The user-visible name is now Ruse: product name, window title, tray
  tooltip and menu, installer display name, toasts, dialogs and the
  offline page. Ruse is a fork of Rusty Muse by Samer Askar (MIT), and
  the upstream credit stays.
- The bundle identifier and every data directory name are unchanged, so
  existing installs keep their sign-in, config and zoom. Version numbers
  are unchanged in this pass.
- The updater now checks this fork's own GitHub releases instead of
  upstream Rusty Muse releases, so an installed Ruse never offers an
  upstream build as an update. Signing key migration is a follow up:
  the pinned updater public key must match the fork's release signing
  key before the first fork release can install as an update.

Lower memory use on low-RAM machines:

- The WebView renderer count is capped at one, the spare renderer Chromium
  keeps warm is disabled, and the back forward cache is off. Sign in pages
  no longer spawn extra renderer processes that stay resident.
- GPU acceleration is off by default on a fresh install, which drops the
  GPU process and stops the chat window holding the graphics card. It can
  still be turned on in the config file, and each mode keeps its own
  profile and sign in as before.
- The WebView memory usage target now stays at low while the window is
  visible, instead of returning to normal when the window is shown.

One shell palette around OLED black (fork only):

- Shell colours now live in one palette module anchored on true
  black. The offline page and the placeholder page sit on #000
  instead of the old blue grey, the window background is black
  before first paint when `oled_black` is on, and the OLED page
  script paints the palette black. Native dialogs, toasts and
  the tray menu stay in the Windows theme: the OS owns those
  surfaces and offers no colour to set.

True black OLED mode (fork only):

- A new `oled_black` config switch, off by default and set in the
  config file only. When it is on, the injected page script also
  rewrites dark page backgrounds to true black (#000), which is the
  colour an OLED panel switches off. This is a deliberate break with
  the upstream untouched page rule, kept inside this fork.

Smaller minimum window size:

- The window can now be resized down to 200 by 120, from a previous
  minimum of 900 by 600.

Upstream compatibility smoke checks (#99):

- New deterministic tests, all running in the existing CI with no
  credentials and no network: profile paths are disjoint between
  profiles and the GPU on and off directories stay apart within a
  profile, every supported config key survives a save and load round
  trip set to a non-default value, host matching at the sign-in
  boundary ignores case and a trailing dot while lookalikes stay
  blocked, and the bundled offline page is tied to the shell constant
  that points at it, Retry link included.
- The README now separates these deterministic checks from the
  optional manual and live upstream checks, and records the sync
  cadence, the known unsupported surfaces and the graceful failure
  behaviour in the Maintaining the fork section.

## [1.1.6] - Rusty Muse

Muse is now Rusty Muse. The new name shows in the window title, the tray
tooltip and menu, dialogs, toasts and the offline page. The repository moved
to https://github.com/sameraskar/rusty-muse. GitHub redirects the old
address, and installed copies keep finding updates.

Rusty Muse is an unofficial open source wrapper for muse.ai. It is not made
by, endorsed by or affiliated with muse.ai or Meta. An official Muse app for
Windows is available on the Microsoft Store
(https://apps.microsoft.com/detail/9ppfk9b2fp5m). Rusty Muse is a separate,
independent project that focuses on privacy, a small Rust shell and fewer
permissions.

Enable destroy is off by default, for new installs and for upgraders. Left
off, nothing is destroyed: while the app sits in the tray, the page keeps
your chat, your draft and any attachment, and Destroy now in the tray menu is
greyed out. Tick it if you want the hidden app to fall to a shell of about
7.4 MB. After the hidden threshold, the WebView is destroyed and only the Rust
shell and the tray icon remain. When you summon the app, it reloads the last
chat and you are still signed in, but the draft is gone.

Development is paused until mid January 2027. What happens after that depends
heavily on adoption: if people use the app and ask for more, development
continues. Bug reports are still welcome, and critical fixes will be
considered.

The installer file name, install folder, Start Menu shortcut, binary name and
bundle identifier keep their old names on purpose. Renaming them would make
an update install a second copy, break toasts and lose your sign-in, settings
and zoom.

## [1.1.5] - stable base

No new control. This release closes the 1.1.4 re-audit and is the base the
beta branch starts from.

Rusty Muse is an unofficial wrapper. It is not affiliated with, endorsed by or
connected to muse.ai or Meta.

- **Installing and updating.** Windows SmartScreen may warn on a fresh install
  because the installer is not code signed with a publisher certificate; choose
  More info, then Run anyway. An installed 1.1.x offers this version through its
  own update dialog, so no manual download is needed.
- Sign-in (email, confirmation code, authenticator) stays inside the app. A
  partner link clicked in a chat opens in your default browser and leaves the
  chat untouched.

- **Enable destroy stays off by default, upgraders included.** Nothing in this
  release turns it on. With it off, Rusty Muse keeps the page, the chat, the draft and
  any attachment while it sits in the tray. Tick it only if you want the 7.4 MB
  tray shell instead of a suspended page; a summon after a destroy then reloads
  the last chat, and the draft is gone.
- A crash rebuild, and a summon after a destroy, go back to the chat on screen.
  Rusty Muse now records the address on every change, including moves between chats
  that never reload the page. Only https muse.ai addresses are kept.
- A crash rebuild never takes focus while hidden, minimized, or on screen but
  behind another window. A browser crash still loses the draft; see Known
  limits in `README.md`.
- A page that fails while Rusty Muse is in the tray no longer raises a dialog over
  your work. The reload question waits for the next time you open Rusty Muse.
- A minimized rebuild gets the same suspend retry as a hidden one.
- A summon pressed during a crash rebuild is no longer lost, and a destroy
  that fails to close the window no longer leaves a summon behind.
- The log keeps only the scheme and host of any address, from Rusty Muse or from a
  library, so chat and video paths never reach `muse.log`.
- Docs corrected to match the code: the click script's scope, the update
  manifest wording, the destroy marker default and its reset after a
  downgrade, and stale test steps.

## [1.1.4] - re-audit of 1.1.3 closed

No new control. The remaining findings from the re-audit are fixed, with unit
tests on the pure decision logic and machine tests listed in `TESTING.md`.

- Partner links inside a chat leave through clicks as well as new windows: a
  plain `facebook.com`, `meta.com` or `instagram.com` link in the chat body
  opens in your default browser, and the chat, the draft and any attachment
  stay in the window. The click script now runs on muse.ai documents only and
  forwards every anchor to a host outside muse.ai; it reads no page content and
  changes no DOM.
- A crash rebuild goes back to the last muse.ai page the window had finished
  loading, not the home page, and never takes focus while still hidden. If the
  crash lands before the first page finishes loading, the rebuild starts on the
  home page; the window never saw a page to go back to.
- A rebuilt hidden window is suspended again once its page has loaded, so a
  page that never finished loading cannot stay awake (minimized followed in
  1.1.5).
- A destroy that is waiting for a download is no longer raced by a failing
  window: the decision is made under the same lock as the phase, and
  **Destroy now** clears the wait so the next hidden period destroys on time.
- New-window requests now log whether the gesture was user initiated, so a
  gesture-less `window.open` can be judged from the log. Behaviour is
  unchanged pending that machine test.
- Window positions survive a monitor that reports an unusable scale factor.
- The update manifest is not signed; `README.md` now says so, and a
  `rust-version` of 1.82 in `Cargo.toml` matches the code the minimum toolchain
  must compile.

## [1.1.3] - audit fixes, and one migration correction

The re-audit of 1.1.2 is worked through in this release. No new control; the
only user visible change is that **Enable destroy** is now off for everyone after
the upgrade, which is what 1.1.2 meant but did not deliver.

- **Enable destroy is off for every install, upgraders included.** 1.1.1 wrote
  Keep ready off into every config, and the 1.1.2 migration read that as "wants
  destroy", so most upgraders ended up with destroy on and lost the state
  preservation 1.1.2 promised. A one time migration now resets that converted
  value to off and marks the config so a later tick is never reset again. Tick
  **Enable destroy** yourself if you want the 7.4 MB shell and accept the risk to
  an unsent draft.
- Links that open a new window on facebook.com, meta.com or instagram.com now go
  to your default browser like any other outside link, instead of replacing the
  chat. Sign-in navigation inside Rusty Muse is unchanged, so the sign-in flow still
  finishes in the window.
- A summon that lands while a destroy is in flight now queues the window for a
  rebuild instead of leaving the shell with no window.
- A rebuilt window is shown or hidden where it was before the failure, waits for
  the failed window to go away before it is created, and starts each window with
  its own offline state.
- Start with Windows is realigned after the tray is built, so the checkmark and
  the startup log agree with Windows on first start.
- A minimized window never saves its geometry or starts the destroy clock.
- **A download in flight holds the destroy**, and the hold is logged once rather
  than on every check.
- A new window on muse.ai, and any non-web scheme such as `mailto:`, no longer
  replaces the chat: the first opens in your browser like an outside link, the
  second is dropped, so a mail link cannot take the window away from your draft.
- The 1.1.2 changelog overstated one zoom fix: zoom steps do not skip a hidden
  window. The line now says what the code does. The other 1.1.2 lines are
  unchanged and backed by tests.
- Docs and code comments corrected where they disagreed with the code: the
  update check follows GitHub's redirect (the signature is the protection, not
  redirect refusal), Rusty Muse also writes a registry key for its app identity and,
  when ticked, an autostart Run entry, the issue form no longer claims paths are
  never logged, and the top level docs describe destroy as depending on
  **Enable destroy**.

## [1.1.2] - review fixes, and a switch for destroy

The full code review of 1.1.1 is worked through in this release. Everything
below is a fix to behaviour that was already promised; the only new control is
**Enable destroy**.

- **Enable destroy replaces Keep ready.** One tray checkmark decides whether a
  hidden window may be destroyed after the threshold. Ticked: the threshold
  destroy runs and **Destroy now** is clickable. Unticked, and it is off on a new
  install: no automatic destroy ever runs, **Destroy now** is greyed out, and the
  chat, the draft text and any attachment stay alive in the suspended page while
  Rusty Muse sits in the tray. The memory trade is explicit: 7.4 MB for the shell alone
  when destroyed, or the suspended level with the state preserved. An install
  that had Keep ready on is migrated to destroy off, and one that had it off is
  migrated to destroy on, so nothing starts destroying work that used to be kept.
- Minimizing no longer counts as hiding. The page is suspended while the window
  sits on the taskbar, the taskbar button stays, and the destroy clock does not
  start. Restoring resumes the same page instead of reloading it.
- The offline page now appears only when it should. It was blocked by the app's
  own allowlist, and any failed muse.ai navigation replaced the page; now it
  loads for a first load that really failed at the network, never over a working
  chat.
- AltGr characters (`Ctrl` plus `Alt` on Windows) are typed into the page again
  instead of being read as zoom shortcuts.
- Start with Windows failures reset the checkmark to what Windows actually has,
  and the startup log line shows the new state rather than the old one.
- A failed window destroy is retried after another full threshold instead of
  never, and the phase it leaves behind is the one that matches the live window.
- A download in flight holds the threshold destroy until it finishes, so a long
  download is not lost to the memory saving.
- A manual update check that fails no longer delays the next automatic check by
  six hours, and a manual check can no longer leave the update path thinking a
  check is still running.
- Crash handling follows the kind of process that failed. A renderer failure
  offers the reload dialog once rather than several stacked ones, a failure
  WebView2 recovers from is left alone, and a dead browser process is rebuilt
  instead of being asked to reload.
- Summoning the window during an in-flight destroy keeps it: the summon is
  replayed once the rebuild is done instead of hiding the window just asked for.
- Closing Rusty Muse at a Windows shutdown, restart or logoff never holds the session
  open. Only a window close with no system shutdown behind it keeps Rusty Muse in the
  tray.
- A tray click toggles by what the window is doing, not by whether it has focus,
  so a click on a visible window hides it as the docs describe.
- Downloads keep the real file name more reliably: Unicode format characters,
  including the bidi overrides that make Explorer show a different name from the
  file on disk, are removed along with the characters Windows refuses.
- The "still running" tray notice is recorded when it is shown, so it appears
  once rather than on every close.
- The logger and the panic hook start before any app setup, so a crash during
  start-up is written to the log instead of vanishing.
- Links from the page reach the default browser only for `http` and `https`. A
  `file:` or registered custom scheme URI is ignored and logged.
- The release workflow now refuses to publish when the tag and the three version
  files disagree, and every CI and release build resolves dependencies from the
  committed lock file with `--locked`. The updater crate is pinned exactly.
- Documentation corrected where it described behaviour the code did not have:
  update checks do happen, device names get a leading underscore, notifications
  are granted to muse.ai, uninstall keeps only the profile, and the script count
  includes Tauri's own bootstrap.

## [1.1.1] - zoom to 250 percent and reproducible builds

- Zoom steps reach 250 percent. The tray **Zoom** menu now offers 80, 100, 110,
  125, 150, 175, 200, 225 and 250 percent, and `Ctrl+=` walks the same ladder.
  A stored zoom from an older build is untouched and still applies.
- Reproducible builds. `src-tauri/Cargo.lock` is committed, so CI and a local
  build resolve the same dependency versions instead of the newest matching one.
- First release delivered by auto-update. A 1.1.0 install offers 1.1.1 in the
  update dialog, downloads the signed installer, verifies its signature and
  installs it in place.

## [1.1.0] - automatic updates and crash visibility

The update path, the crash path and the download path are finished in this
release.

- Automatic updates. A native dialog offers Update now, Later or View release
  notes. Update now installs a signed NSIS installer in passive mode. The shell
  checks shortly after startup and then at most every 24 hours while Rusty Muse is
  resident, including when the window is destroyed and only the tray remains.
  Later records that version so automatic checks stop offering it; manual checks
  still do. The tray gains Check for updates, Check for updates automatically
  and Destroy now.
- Check for updates always answers on a native dialog, never a toast alone: a
  **Checking for updates** progress dialog when the answer takes over a second,
  **You are up to date** with the version, the update offer, or **Could not check
  for updates** with a plain reason and **Retry** and **Close**. Automatic checks
  stay quiet unless an update exists.
- Update check backoff. A failed automatic check is not retried for six hours,
  and the 24 hour cadence still runs from the last successful look, so a broken
  endpoint cannot turn the ten minute tick into a retry loop. The log holds one
  line per attempt.
- Crash visibility. A panic in the shell now writes its location and message to
  the same rotating log, instead of disappearing. When the WebView2 process
  itself dies, the failure is logged and Rusty Muse offers to reload the page.
- Save log for support. The tray action zips the log files, opens the support
  folder and opens a prefilled GitHub issue, so a report arrives with the
  version and the log attached by hand.
- Downloads. The name the site sends is cleaned before it is used: control
  characters, path separators and Windows reserved names are removed, a bare
  token such as `attachment` never becomes the file name, and `filename*` wins
  over `filename` in `Content-Disposition`. The reserved name is released when
  a download finishes, fails or is cancelled, so the next download of the same
  name does not take a numbered copy. A download shows a toast at its start and
  its end, and the tray tooltip names the file while it runs, then goes back to
  the plain tooltip.
- Toast delivery. Windows shows a toast only when the AppUserModelID resolves to
  a registered app, and the notification plugin discarded the result of that
  call, so a refused toast still logged as shown. Rusty Muse now sets its process app
  id, writes the `HKCU` AppUserModelId key with the display name and the icon,
  and checks for the Start Menu shortcut at startup, logging which part is
  missing. The toast call goes straight to the Windows API and logs every
  attempt with its outcome, accepted or the error and its HRESULT. The installer
  stamps the AppUserModelID on the Start Menu shortcut on every install,
  including an update or a silent install.
- Download complete dialog. A small native dialog names the finished file and
  offers **Open folder** and **Close**, on its own thread, so it appears even
  while Rusty Muse is in the tray. The tray gains **Download complete dialog**, on by
  default. The update dialog wording is now **Could not reach the release
  server.**
- Permissions. Microphone and camera are granted to muse.ai only. The sign-in
  hosts that stay inside the window get no native permission at all.
- Page zoom. The tray gains a **Zoom** submenu: 80, 100, 110, 125, 150, 175 and
  200 percent, with a checkmark on the one in use. Inside the window `Ctrl+=`
  steps up, `Ctrl+-` steps down and `Ctrl+0` returns to 100 percent. The choice
  is stored as `zoom_factor` in the config, clamped to 0.5 to 3.0, so a window
  rebuilt after the destroy threshold, or after a restart, comes back at the
  same zoom. The keys go through WebView2's accelerator callback and the page
  script count is unchanged: the click forwarder is still the only script. Every
  change writes one `zoom` line to the log. The default stays 100 percent.
- Startup. The reachability probe that ran before the window was created is
  gone. It blocked the first paint on a slow network; the window now opens
  immediately and a failed first load shows the offline page instead. Build and
  show timings are logged.
- Reliability. A summon during an in-flight destroy no longer leaves a window
  that a later close destroys without hiding to the tray. Config writes are
  atomic, so a crash mid-write cannot leave a half written file. Clipboard
  writes retry when another process holds the clipboard. WebView2 strings are
  freed after reading, so the permission, download and new window handlers no
  longer leak.

## [1.0.0] - first finished release, Stage B

The Stage A gate passed on SAM_11 on 2026-12-11 with 0.1.3, so 1.0.0 closes the
remaining Stage B gaps and freezes the measured numbers as the regression bar.

- Log rotation. The rename chain stopped one step early, so `muse.4.log` was
  deleted on every rotation and never filled: four files were kept instead of the
  documented five, and the oldest day of history went missing before its turn.
  The chain now fills every archive slot, and two unit tests pin the plan and the
  files actually left on disk.
- GPU off sign-in warning. Turning `gpu_acceleration` off starts a separate
  WebView2 profile, which begins signed out. Rusty Muse now logs that fact on every
  start in that mode and shows one toast the first time the profile is created,
  so the fresh sign-in is expected rather than surprising. On by default, so
  nothing changes for anyone who leaves the setting alone.
- Documentation. `README.md` is the final reader document: install including
  SmartScreen, hotkeys, tray behaviour, the measured weight ladder, the config
  reference, log location, the approved click script exception and the known
  limits. `TESTING.md` is now the v1 acceptance script and carries the frozen
  regression bar with the 2026-12-11 measurements, the gate history, and the
  Windows notification settings check that must pass before a missing toast is
  called a failure. `AGENTS.md` records the standing build, token, file and
  release rules.
- No behaviour proven at the Stage A gate changed in this version.

## [0.1.3] - link clicks, numbered downloads, toast proof

Fixes three findings from the SAM_11 0.1.2 gate.

- External links. On 0.1.2 a normal click and a Ctrl+click on a github.com link
  did nothing and logged nothing, while right-click then open in new window
  reached the WebView2 handler and opened the browser, so muse.ai's own script
  swallows the click before WebView2 sees a navigation. Samer approved this one
  narrow exception to the no-injection rule: a capture-phase click listener,
  registered as a document-creation script, forwards a plain http or https
  anchor click whose host is outside the allowlist to `window.open`, which the
  existing handler turns into the default browser. It reads no page content,
  writes nothing to the DOM, sends nothing anywhere other than that
  `window.open`, runs once however often it is registered, and leaves
  allowlisted links, same-page anchors, other schemes and anchor-less clicks
  alone. Registration and injection log success or failure.
- Download numbering. On 0.1.2 the second `download-test.txt` overwrote the
  first and the log showed the same target twice: the live path only asked
  whether the file existed when the download started, so two starts could pick
  the same name. Targets are now reserved in the process before the file exists,
  still numbered around files already on disk, and the WebView2 default path is
  logged next to the chosen one.
- Toasts. The toast call's own result was never logged, so nothing on SAM_11
  could say whether Windows accepted it. `notification shown` or
  `could not show notification` is now logged for every toast, the download
  completion one and the screenshot one alike.

## [0.1.2] - external links and download names

Fixes two 0.1.1 gate failures, both handled below Tauri, on the CoreWebView2
itself.

- External links. On SAM_11 a github.com link inside the window did nothing and
  no blocked line appeared in the log, so the click never reached Tauri's
  navigation or new-window handlers. A `NewWindowRequested` handler now logs
  every request origin only; allowlisted URIs open in the existing window and
  the rest go to the default browser with the result logged. WebView2 never
  creates a window of its own. A two second URI dedupe keeps one click from
  opening the browser twice when the Tauri fallback also fires.
- Download names. muse.ai serves attachments as blob URLs, so the URL has no
  file name and 0.1.1 always saved `download`, `download (1)`. A
  `DownloadStarting` handler now takes the name from `ContentDisposition`, then
  from WebView2's suggested `ResultFilePath`, then from the URL, cleans it the
  same way and saves with the existing numbered-copy rule. The completion and
  failure toasts follow the download operation state.
- The Tauri `on_download` path was replaced by the direct handler so a file can
  never be saved twice. The Tauri `on_new_window` path was removed for the same
  reason; `on_navigation` stays as a fallback and shares the dedupe.

## [0.1.1] - Meta sign-in inside the window

Fixes the 0.1.0 gate failure where the window stayed black and the sign-in flow
opened in the default browser.

Changed:

- Navigation allowlist now includes `facebook.com`, `meta.com` and
  `instagram.com` and their subdomains, so the Meta account sign-in completes
  inside the Rusty Muse window. `facebook.com` came from the blocked origin in the
  0.1.0 log (`https://www.facebook.com`); `meta.com` and `instagram.com` are the
  account pages the same flow can reach after the Facebook step. Every other
  host still opens in the default browser and blocked origins are still logged
  origin only.
- Unit tests cover the three new hosts and the lookalikes
  `facebook.com.example.com`, `notfacebook.com` and `meta.com.example.com` as
  blocked.

## [0.1.0] - prototype gate

First build, made to prove the risky parts on the target machine before anything
else is added.

Added:

- Tauri 2 shell (Rust) around muse.ai in the system WebView2 runtime, one window,
  standard Windows title bar, minimum size 900x600.
- Tray icon with Open Rusty Muse, Screenshot to clipboard, Keep ready, Start with
  Windows, Open Downloads folder and Quit Rusty Muse. Left click toggles show and hide.
  Closing with X hides to the tray and shows a one time notification explaining
  where Rusty Muse went and how to quit.
- Show and hide hotkey `Ctrl+Alt+M`, falling back to `Ctrl+Shift+M` and then
  `Ctrl+Alt+Space`, and a notification naming the combination that registered.
- Screenshot hotkey `Ctrl+Alt+S`, falling back to `Ctrl+Shift+S`, capturing the
  primary screen to the clipboard as a bitmap and then summoning the window.
- Weight ladder: visible, hidden and suspended (invisible controller, low memory
  target, `TrySuspend`), hidden and destroyed after the threshold (default 30
  minutes, configurable), and quit with nothing resident.
- `Keep ready` toggle that prevents destruction, and a first summon after
  destruction that recreates the window on the same profile.
- Single instance: a second launch summons the running window, including from
  the hidden or destroyed state.
- Dedicated WebView2 profile at `%LOCALAPPDATA%\com.samer.musewrapper\webview2`,
  so sign-in and remembered permissions survive restarts, tray hides and
  recreation.
- Permission decisions in Rust through WebView2's permission request event:
  microphone, camera and notifications allowed for muse.ai only, geolocation and
  clipboard reads denied, everything else left at the WebView2 default.
- HTML5 drag and drop from Explorer by turning off Tauri's native drag handler,
  and a working attach picker through the normal Windows file picker.
- Downloads to the Downloads folder with the site's file name and numbered
  copies on collision, plus a completion toast.
- Navigation policy: muse.ai and subdomains stay in the window, everything else
  opens in the default browser, blocked origins logged without paths.
- Offline page with a retry link when muse.ai cannot be reached at startup.
- One JSON config file with safe defaults, and one rotating log of 1 MB per file
  with at most five files.

Known limits in this build:

- Unsent drafts, in-flight uploads and running voice recordings cannot be
  detected from the shell without page injection, so the hidden threshold can
  destroy a page in the middle of one. The threshold and Keep ready are the only
  protections.
- The installer is unsigned, so SmartScreen warns on first run.
- Everything in this list is compiled and packaged by GitHub Actions; the
  behaviour on the target machine is proven by the test script in TESTING.md.
