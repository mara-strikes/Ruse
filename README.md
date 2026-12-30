# Ruse

![Ruse](assets/ruse-hero.png)

[![Build](https://github.com/mara-strikes/Ruse/actions/workflows/build.yml/badge.svg)](https://github.com/mara-strikes/Ruse/actions/workflows/build.yml)
[![License](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platform](https://img.shields.io/badge/platform-Windows-lightgrey.svg)

A featherweight Muse client for Windows. The official surface is heavy; this one is not.

**Unofficial.** Ruse is not made by, endorsed by or affiliated with muse.ai or Meta. An official Muse app for Windows is available on the [Microsoft Store](https://apps.microsoft.com/detail/9ppfk9b2fp5m). Ruse is a separate, independent fork with no telemetry and no analytics: you sign in on muse.ai itself, inside the window, and the app never sees the password.

## What it does today

- **Reduced memory use**: renderer process limit, spare renderer disabled, back/forward cache off, GPU process opt-in, memory target stays low while visible
- **200×120 minimum window size**: the window can shrink to a small status strip
- **GPU toggle**: off by default, keeps its own profile and sign-in
- **OLED true black** (fork only): `oled_black` rewrites dark backgrounds to #000. On by default for new profiles; existing explicit choices are preserved and it can be changed in Ruse settings for the next window launch
- **Destroy on hide**: past a threshold the WebView is destroyed, leaving a ~7.4 MB shell; summon reloads the last chat, draft is gone

## Where this is headed

Source status and release status are separate. Features merged on `main` are not necessarily available in a downloadable release. Experimental flags remain opt-in.

| Piece | State |
| --- | --- |
| Shell v1 (WebView window, memory states, OLED black) | Merged and live on `main` |
| Profiles | Merged on `main`: tray profile manager with restart-based switching. Parallel profile windows are an experimental opt-in (`experimental_parallel_windows`, off by default) and are not shipped as a default |
| Compact shell mode (collapsible sides, inspector) | Experimental opt-in behind `experimental_compact_shell`, off by default, not in a release yet. The account rail is part of the same opt-in |
| Native client (no WebView) | Proof stage only: a local replay transcript prototype lives in `ui/native-replay/` behind the `experimental_native_replay` flag (off by default), synthetic data, no live transport, not shipped. With the flag on, a tray entry opens it in a local window labelled as experimental synthetic replay; that window is still a WebView, so no zero-WebView2 claim is made. It waits on RAM measurements before any go decision |

**First launch after the fork identity change:** Ruse starts with an empty local profile under `%LOCALAPPDATA%\quest.mara.ruse`. Earlier Ruse previews and Rusty Muse used the same local folder. This release does not copy, move or delete it. Sign in again and re-create the profiles you want; keep the old folder if you need to roll back. Do not copy WebView2 session data between apps.

## How it differs from upstream Rusty Muse

| Aspect | Upstream Rusty Muse (Samer Askar) | This fork (Ruse) |
| --- | --- | --- |
| Reduced memory use | Not present | Renderer limit, no spare renderer, no bfcache, low memory target while visible |
| Minimum window size | 900×600 | 200×120 |
| GPU acceleration | On by default | Off by default, per-profile |
| OLED true black | No | `oled_black` switch, on by default for new profiles (page recolours dark backgrounds); change it in Ruse settings |
| Destroy on hide | Added in 1.1.x, off by default | Same behaviour, off by default |
| Upstream credit | The original | Fork of Rusty Muse by Samer Askar (MIT) |

Upstream: https://github.com/sameraskar/rusty-muse (MIT licensed)

### Maintaining the fork

Keep Ruse a thin downstream of Rusty Muse. Check upstream `main` regularly and before releases; merge new upstream commits through a short-lived PR, retaining their ancestry and license notices. Keep Ruse-specific changes additive or isolated, and avoid unrelated refactors and repository-wide formatting. Review conflicts around profile isolation, memory limits, defaults, branding and the fork-only updater; run the existing Windows checks and test with a throwaway profile before releasing. Never silently replace Ruse with an upstream installer.

Prefer upstream fixes for shared foundations when useful and welcome. Check the maintainer’s contribution and AI policies before offering any changes; do not submit upstream PRs without the fork owner's approval. No new sync service or unattended merges are required.

### Upstream compatibility checks

Deterministic checks run locally and in CI on every push and pull request, with no credentials, no network and no live account:

- `cargo test`: navigation and the sign-in host boundary (allowlisted hosts stay in the window, lookalikes and other hosts do not), profile isolation (each profile has its own config and WebView2 directories, and sign-in data is never copied between profiles), supported settings (defaults, clamping, and a save and load round trip of every key), and offline recovery (the offline page is shown only for a network failure on a first load, a crashed browser process rebuilds to the last completed muse.ai page, and the bundled offline page keeps its Retry link).
- `node --test ui/native-replay/*.test.js`: the replay fixture regression tests.

Optional manual and live checks stay out of CI, because they need a Windows machine, a real account or the live site:

- The `TESTING.md` acceptance script on a Windows machine, with a throwaway profile, before a release and after an upstream sync that touches navigation, profiles or defaults.
- A live sign-in pass (sign in, restart, destroy and summon) after an upstream sync, since the partner sign-in pages can change without notice.
- A manual **Check for updates** from the tray, which exercises the live release check the deterministic suite can only test offline.

Sync cadence: check upstream `main` regularly and before releases, and merge through a short-lived PR as above. After a sync, the deterministic checks must pass and the manual sign-in pass above is the release gate.

Known unsupported: the native client is a proof stage prototype with synthetic data and no live transport, and parallel profile windows are an experimental opt-in, not a shipped default. The hosted muse.ai page is upstream controlled and can change at any time; Ruse does not scrape it or inject anything beyond the one approved click forwarding script.

Graceful failure, by design: navigation to a host outside the allowlist is blocked rather than followed, a network failure on a first load shows the offline page with a Retry link instead of a blank window, a corrupt config file loads defaults instead of failing to start, and a retired or broken experimental surface can be switched off in the config file (for native replay, `native_mode_retired`) without touching the stock shell.

## Install

1. Download `Ruse_<version>_x64-setup.exe` from the [releases page](https://github.com/mara-strikes/Ruse/releases). Until the first fork release is published there, use the installer artifact from the latest green [Actions run](https://github.com/mara-strikes/Ruse/actions/workflows/build.yml) instead.
2. Run it. If the blue SmartScreen box appears, choose **More info**, then **Run anyway**. It appears because the installer is unsigned, not because anything is wrong with the file.
3. It installs per user, in your own AppData, with no administrator prompt.
4. Start Ruse from the Start menu. The first launch loads muse.ai and asks you to sign in on the site itself. Ruse never sees the password.

Uninstalling keeps your sign-in profile: the uninstaller asks about deleting application data and leaves it alone unless you tick the box.

Configuration file (hand editable):

```
%LOCALAPPDATA%\quest.mara.ruse\config.json
```

Delete it to return to defaults. If it is missing or corrupt, Ruse starts with defaults instead of failing.

## Discretion

This is an unofficial project. It is not made by, endorsed by or connected to Meta. You use it at your own discretion with your own account. The native protocol work is reverse engineered and can break.

## First five minutes

- Sign in to muse.ai in the window. It stays signed in across restarts.
- Press `Ctrl+Alt+M` to hide the window. Press it again to bring it back.
- Press `Ctrl+Alt+S` for a screenshot of the primary screen. It lands on the clipboard and Ruse comes to the front. Paste with `Ctrl+V`.
- Close the window with X. Ruse keeps running in the notification area; the first time this happens Windows shows a notification that says so.
- To really quit: right click the tray icon and choose **Quit Ruse**.

## Hotkeys

| Action | First choice | Fallback 1 | Fallback 2 |
| --- | --- | --- | --- |
| Show and hide | `Ctrl+Alt+M` | `Ctrl+Shift+M` | `Ctrl+Alt+Space` |
| Screenshot to clipboard | `Ctrl+Alt+S` | `Ctrl+Shift+S` | none |
| Next profile (restarts Ruse) | `Ctrl+Alt+P` | `Ctrl+Shift+P` | none |

If another program already owns a combination, Ruse tries the next one in the list and tells you in a notification which one it actually registered. If every combination is taken it says so and keeps running with tray access only.

Pressing show/hide while the window is visible and focused hides it. While it is visible but behind other windows it brings it to the front. Hotkeys work while the window is hidden, minimized or destroyed.

The next profile hotkey cycles through the profiles in menu order and restarts Ruse, like switching from the tray. Set `profile_cycle_hotkey` in the config file to another combination, for example `"Alt+grave"`, or to `"off"` to register nothing. Inside the window, `Ctrl+Shift+1` to `Ctrl+Shift+9` switch to the profile at that menu position, and the **Profiles** menu shows each position and shortcut. A position with no profile leaves the key to the page. `Ctrl+1` to `Ctrl+9` are reserved for chat navigation and do not switch profiles. Set `profile_direct_hotkeys` to `"off"` in the config file to disable the direct selection keys entirely.

Page zoom has its own keys, which only act while the window has focus: `Ctrl+=` steps up, `Ctrl+-` steps down and `Ctrl+0` returns to 100 percent. The tray **Zoom** menu does the same from outside the window.

## Quit, hide and the memory states

Ruse has four states, and they are the whole point of the project:

1. Visible. The page runs normally. Memory looks like a browser tab, which is expected.
2. Hidden or minimized. The WebView2 controller is set invisible, the memory usage target is set low and the page is suspended, like a sleeping tab.
3. Hidden past the threshold (30 minutes by default), with **Enable destroy** ticked. The window and the WebView are destroyed completely. Only the small Rust shell and the tray icon remain (7.4 MB measured). Summoning recreates the window on the last muse.ai page it had finished loading, or on the home page if it never got that far.
4. Quit. Nothing stays resident.

The threshold is `hidden_threshold_minutes` in the config file. Whether it can destroy at all is `destroy_enabled`, the tray **Enable destroy** checkmark.

Measured on a reference machine (Windows 11 Pro, Intel i5-2400, 8 GB DDR3, hard disk, Radeon HD 6450) on 2026-12-11. These are the frozen v1 numbers, and `TESTING.md` holds the limits a later build may not exceed. Your own numbers will differ with the page you have open and the machine you run it on.

| State | Measured | Limit |
| --- | --- | --- |
| Visible, resting | 657.7 MB total working set | 780 MB |
| Hidden and suspended | 310.8 MB private total, 0% CPU | 400 MB, 0% CPU |
| Destroyed | 7.4 MB, the Rust shell only | 25 MB |
| Summon from destroyed | 7 to 10 seconds, still signed in | 20 seconds |

**Unsent drafts are at risk in one mode only.** With **Enable destroy** ticked, the shell cannot tell whether a voice recording is running, an upload is in flight or a draft is unsent, because detecting that would need page injection, which this project does not do. Ticking it means a hidden window may be destroyed at the threshold and that work is lost. The switch is read every 15 seconds, so ticking it while the window is already hidden and past the threshold destroys within 15 seconds, without a restart; unticking it stops the next destroy. With **Enable destroy** unticked (the default) the WebView is never destroyed automatically, the chat, the draft text and the attachment stay exactly where they were, and the weight stays at the hidden and suspended level instead of falling to the 7.4 MB shell. That is the memory trade: 7.4 MB destroyed, about 310 MB suspended with the state preserved. Minimizing still suspends the page in both modes, and restoring it is instant.

**Destroy now** in the tray menu does the same thing on demand. It is greyed out and unclickable while **Enable destroy** is unticked. **Enable destroy** is the only switch; the 1.1.x **Keep ready** toggle is gone. 1.1.1 wrote Keep ready off into every config, so 1.1.2's migration read that as "wants destroy" and turned destroy on for most upgraders. 1.1.3 resets it once, for new installs and for upgraders alike: after this update **Enable destroy** is off whatever your config said before, and a tick you make afterwards is kept. To get the 7.4 MB shell, tick it yourself.

## Tray menu

- **Open Ruse**: show and focus the window, recreating it if it was destroyed.
- **Screenshot to clipboard**: same as the hotkey.
- **Enable destroy**: when on, a window hidden past the threshold is destroyed, and **Destroy now** is clickable. Off by default, which keeps the chat, the draft and any attachment alive in the suspended page while Ruse sits in the tray. Existing installs that had **Keep ready** on are migrated to off.
- **Set hidden-window memory recovery delay…**: asks for the hidden threshold in minutes (1 to 1440) for the active profile and saves it to `hidden_threshold_minutes`. It never turns destroy on by itself; **Enable destroy** stays the separate gate. Shortening the delay can close an eligible hidden window on the next check.
- **Set native window border…**: asks for the outline for the active profile: `system`, `profile-accent`, `none`, or a `#rrggbb` colour. It saves to `window_border` and repaints the live window without a restart. The profile accent, tray badge and title are unchanged.
- **Mini mode**: collapse the window to a 200 by 120 status strip, and expand it back to exactly the position, size and maximized state it had. Mini geometry is never saved over the normal geometry, and mini mode does not hide, suspend or destroy anything. Expand from the same menu item, or by double clicking the strip title bar.
- **Status**: a disabled line showing how many configured providers are reachable and how long ago that was checked, labelled stale past the source cache lifetime. Reachable means the probe endpoint answered; it is not a remaining quota figure, and no such figure is shown. The line reads `Status: not configured` until `hud_status_endpoint` is set in the config file, and it refreshes only when the tray menu opens.
- **Memory**: a disabled line showing the total private working set of the shell plus its WebView2 descendants in MiB, with the number of live windows, refreshed when the menu opens and once a minute. The total covers every live window; it is not one profile's figure. The tray tooltip names the active profile and the same total with the live count. The optional `ram_warning_threshold_mib` config threshold is off by default; when set, crossing it warns once and offers Destroy now only through the Enable destroy gate.
- **Start with Windows**: when on, Ruse starts in the tray at sign-in without creating a WebView until you summon it. Off by default.
- **Check for updates**: a manual check, which runs even when automatic checks are off. It always ends on a native dialog: a progress dialog if the answer takes over a second, the version you are on when there is nothing newer, the update offer, or a plain reason with **Retry** and **Close**.
- **Download complete dialog**: on by default. A small native dialog names the finished file and offers **Open folder** and **Close**. It cannot be refused by Windows, so it is the report that always arrives, even when Ruse sits in the tray.
- **Check for updates automatically**: on by default. The shell checks once shortly after startup and then at most once every 24 hours while Ruse is resident, including when the window is destroyed and only the tray is left. A failed check waits six hours before the next automatic attempt, so a broken endpoint cannot turn the ten minute tick into a retry loop.
- **Profiles**: one entry per profile with a checkmark on the active one, whether its window is live, destroyed or not open, and its disk usage once measured. **Open in new window** opens a profile in its own window: the memory guard is consulted first and a refusal shows its figures, and while `experimental_parallel_windows` is off (the default) the entry explains that instead of opening anything. Picking a profile whose window is already live focuses that window. **Add account** asks for a name and seeds the new profile's settings from the current ones; it starts signed out. **Rename profile** changes the display name and updates that profile's live window title and, for the active profile, the tray tooltip immediately; the profile data and sign-in are untouched. **Delete profile** permanently deletes a profile that is neither active nor the default, after a confirmation that names it; a profile with a live window must have that window destroyed first. **Accent colour (active profile)** picks a preset or custom hex that paints a square on the tray icon and, while `window_border` is `"profile-accent"`, the window outline; the window title names the active profile. Switching profiles restarts Ruse.
- **Zoom**: 80, 100, 110, 125, 150, 175, 200, 225 and 250 percent, with a checkmark on the one in use. Inside the window `Ctrl+=` steps up, `Ctrl+-` steps down and `Ctrl+0` returns to 100 percent. The choice is saved, so a window rebuilt after the destroy threshold, or after a restart, comes back at the same zoom.
- **Save log for support**: zips the log files into the support folder, opens that folder and opens a prefilled GitHub issue so you can attach the zip.
- **Open Downloads folder**.
- **Destroy now**: destroys the window and the WebView immediately instead of waiting for the hidden threshold. The tray icon stays, and summoning recreates the window.
- **Quit Ruse**: saves state and ends the process.

A second launch of Ruse does not start a second copy: it summons the window that is already running, even if that window is hidden or was destroyed.

## Updates

Ruse checks its own GitHub releases for updates, never upstream Rusty Muse releases. Until the fork publishes its first signed release, that check finds nothing and offers nothing. The check is done by the Rust shell, never by the page: the remote muse.ai page has no Tauri API access at all, and the updater plugin is only reachable from the shell.

When a newer version exists, a native Windows dialog offers **Update now**, **Later**, or **View release notes**. Update now downloads the signed installer and runs it in passive mode, which shows the installer progress without asking questions. Later records that version and stops the automatic prompt for it; manual checks still offer it.

The installer signature is verified against a public key compiled into the app (`plugins.updater.pubkey` in `src-tauri/tauri.conf.json`), so a modified installer is refused. The update manifest itself is not signed: tampering with it can only point the app at a file signed with the project key, which may be an older release. The update endpoint is this repo's releases.

## Configuration

One hand editable file:

```
%LOCALAPPDATA%\quest.mara.ruse\config.json
```

Delete it to return to defaults. If it is missing or corrupt, Ruse starts with defaults instead of failing.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `window.width` | number | `1400` | Restored window width in logical pixels. Minimum 200. |
| `window.height` | number | `900` | Restored window height in logical pixels. Minimum 120. |
| `window.x` | number or null | `null` | Restored left position. Ignored if it would be off screen. |
| `window.y` | number or null | `null` | Restored top position. Ignored if it would be off screen. |
| `window.maximized` | boolean | `false` | Restore maximized. |
| `window_by_profile` | object | `{}` | Window geometry per profile (`gpu-on`, `gpu-off`), same shape as `window`. Written by Ruse; `window` mirrors the active profile so older builds still restore it. |
| `hud_status_endpoint` | string or null | `null` | Optional plain HTTP provider status endpoint for the tray status line, for example a private network status service. Unset means no request is made. |
| `hidden_threshold_minutes` | number | `30` | Minutes hidden before the WebView may be destroyed, and only when `destroy_enabled` is on. Clamped to 1 to 1440. |
| `gpu_acceleration` | boolean | `false` | Hardware acceleration. Off uses a separate profile, see below. |
| `oled_black` | boolean | `true` | Fork only: rewrite dark page backgrounds to true black (#000) for OLED screens. Existing explicit choices are preserved; change in Ruse settings for the next window launch. |
| `window_border` | string | `"system"` | Native window outline, independent of the profile accent. `"system"` keeps the Windows default, `"profile-accent"` follows the active profile's accent, `"none"` removes it, or a `#rrggbb` colour paints that outline. Set from the tray (**Set native window border…**) or the command palette; an invalid value falls back to `"system"`. |
| `destroy_enabled` | boolean | `false` | Allow the hidden window to be destroyed at the threshold and **Destroy now** to work. Off keeps the draft and the attachment alive. Migrated from the retired `keep_ready` and reset to off once during that migration, so the default is off for new installs and upgraders alike. |
| `destroy_default_applied` | boolean | `true` on a fresh install, `false` when the key is missing | Set by Ruse once the migration above has run. Deleting this key resets `destroy_enabled` to off the next time Ruse starts; so does a downgrade to 1.1.2 and back, once. |
| `start_with_windows` | boolean | `false` | Start at sign-in, in the tray. |
| `first_hide_notice_shown` | boolean | `false` | Set by Ruse after the first X-to-tray notification. |
| `download_complete_dialog` | boolean | `true` | Native dialog naming a finished download, with Open folder and Close. The tray toggle writes this. |
| `experimental_native_replay` | boolean | `false` | Experimental native replay renderer. Off by default, config file only. When `true` (and `native_mode_retired` is `false`), the tray menu gains a Native replay (experimental, synthetic data) entry that opens the local replay surface in its own window. Synthetic local data only; no live transport, no sign-in, and the shipped shell surface is unchanged either way. |
| `native_mode_retired` | boolean | `false` | Native mode retirement switch. Setting it to `true` disables native mode everywhere and returns every profile to the WebView surface, whatever `experimental_native_replay` says: the tray entry disappears and the replay window will not open. |
| `zoom_factor` | number | `1.0` | Page zoom as a factor: `1.5` is 150 percent. The tray **Zoom** menu and the Ctrl keys write this. Clamped to 0.5 to 3.0. |
| `command_palette_enabled` | boolean | `true` | Command palette: `Ctrl+K` inside the window opens a centered overlay listing profiles, shell actions and settings toggles, with fuzzy search. Works with compact shell mode on or off and never resizes the page. Set it to `false` to disable the palette entirely; `Ctrl+K` then reaches the page untouched. Chat search is not in the palette yet; it lands with the native renderer. |
| `experimental_compact_shell` | boolean | `false` | Experimental compact shell chrome: slim shell owned strips at both window edges with navigation, a collapsible sidebar and an auto hiding inspector, overlaying the page without resizing it. Off by default; toggle it from the tray menu (Compact shell (experimental)) or set it in the config file. While it is off the standard shell is unchanged. Turning it off, from the tray or from the chrome, restores the standard shell exactly. |
| `experimental_parallel_windows` | boolean | `false` | Experimental parallel profile windows. Off by default and set in the active profile's config file. While it is off, **Profiles**, then **Open in new window** explains the refusal and switching profiles restarts Ruse. While it is on, a second profile window may open only after the memory guard admits it. It stays experimental until the two-window Windows check in `docs/multi-window.md` (gate 5) passes. |
| `compact_left_mode` | string | `"hover"` | Left strip behaviour in compact mode: `"expanded"`, `"slim"` or `"hover"` (slim until hovered, tapped or reached by keyboard). |
| `compact_right_pinned` | boolean | `false` | Keep the right inspector open in compact mode instead of auto hiding it to its edge strip. |
| `compact_right_tab` | string | `"shell"` | Inspector tab last shown in compact mode: `"shell"` or `"window"`. |
| `update_check_enabled` | boolean | `true` | Automatic update checks, at most one every 24 hours. The tray toggle writes this. |
| `last_update_check` | string or null | `null` | UTC timestamp of the last finished check, written by Ruse. |
| `last_update_failure` | string or null | `null` | UTC timestamp of the last failed automatic check. The next automatic attempt waits six hours from it. |
| `notifications_quiet` | boolean | `false` | Suppress shell toasts and the download complete dialog for this profile only. The tray **Quiet notifications (this profile)** checkmark writes this. |
| `profile_cycle_hotkey` | string or null | `null` | Global hotkey that cycles to the next profile. `null` tries `Ctrl+Alt+P`, then `Ctrl+Shift+P`. `"off"` registers nothing. Any other string is the one combination to try. Read from the active profile's config file. |
| `profile_direct_hotkeys` | string or null | `null` | Direct profile selection keys inside the window (`Ctrl+Shift+1` to `Ctrl+Shift+9`, by menu position). `null` or `"on"` enables them. `"off"` disables them so the combination stays with the page or another application. Read from the active profile's config file. |
| `dismissed_version` | string or null | `null` | Version you answered Later on. Automatic checks skip that version; manual checks still offer it. |
| `dismissed_at` | string or null | `null` | UTC timestamp of that Later answer. |

### The GPU switch uses its own profile

WebViews with different browser arguments use different data directories, so the GPU off mode has its own profile folder:

```
%LOCALAPPDATA%\quest.mara.ruse\webview2-gpu-off
```

Flipping `gpu_acceleration` means signing in again in that profile. Each profile keeps its own window position, size and maximized state, saved shortly after a move or resize settles, so the geometry also survives a crash or a hard kill. The GPU on profile, `%LOCALAPPDATA%\quest.mara.ruse\webview2`, is the main one.

## Profiles

Ruse can keep more than one profile, each with its own sign-in, settings, window state, and zoom. The tray **Profiles** submenu creates, renames, deletes, and switches profiles, shows whether each profile's window is live, destroyed or not open, and can open a profile in a new window. Switching restarts Ruse so the new profile starts from a clean state. Profiles run side by side in separate windows only with the experimental `experimental_parallel_windows` switch on in the active profile's config file and the memory guard admitting the extra window; a summon then brings forward the most recently used live window.

The default profile lives directly in Ruse’s own data folder:

```
%LOCALAPPDATA%\quest.mara.ruse\config.json
%LOCALAPPDATA%\quest.mara.ruse\webview2
%LOCALAPPDATA%\quest.mara.ruse\webview2-gpu-off
```

Upgrades within the new Ruse identity retain sign-in and settings. The first upgrade from the shared legacy identity starts fresh; the old files remain untouched. Other profiles live under `profiles\<id>\` in the same folder, each with its own `config.json` and both WebView2 directories, so the GPU switch stays per profile. The registry of profiles is `profiles.json` beside `config.json`. Downloads, logs, autostart registration, and update checks stay app-wide, although the `start_with_windows` and update-check settings themselves are stored in the active profile's config and follow it.

Deleting a profile permanently deletes its sign-in, settings, and browsing data. The active profile and the default profile cannot be deleted. If `profiles.json` is ever corrupt, Ruse renames it aside to `profiles.json.corrupt-<timestamp>` and starts on the default profile, leaving the other profile folders untouched on disk.

Rolling back to a preview with the legacy identity reads the old folder, not the new Ruse data. Keep both folders if you need to roll back; do not copy session data between them.

## Logs

```
%LOCALAPPDATA%\quest.mara.ruse\logs\muse.log
```

Plain text, 1 MB per file, at most five files (`muse.log` plus `muse.1.log` to `muse.4.log`). Lifecycle events only: start, show, hide, suspend result, destroy, recreate, hotkey registration, blocked navigation origins, navigation failures, download completion, zoom changes. Never page content, never full URLs, never anything you typed. Timestamps are UTC.

## Reporting problems

Open an issue at https://github.com/mara-strikes/Ruse/issues and use the bug report template. It asks for the app version, your Windows version, what you clicked, what happened and the log tail from

```
%LOCALAPPDATA%\quest.mara.ruse\logs\muse.log
```

Read the tail before you post it and remove anything personal. The log records origins and hosts only, never page text, but it does record local paths and file names.

For a security issue, see `SECURITY.md`.

## Clearing sign-in

Delete the WebView2 profile folder while Ruse is not running:

```
%LOCALAPPDATA%\quest.mara.ruse\webview2
```

The next launch shows muse.ai signed out. Deleting the whole `%LOCALAPPDATA%\quest.mara.ruse` folder clears the sign-in profile, the config and the logs together.

## External links

On a muse.ai page, any link to another host opens in your default browser instead of inside the window, once per click, whether the page opens it through a new window or a plain link. That includes facebook.com, meta.com and instagram.com links in a chat, so a partner page never replaces the chat you have open. On a partner page itself, its links behave as that site handles them; an outside link there opens your browser through the new window path. Sign-in navigation inside the window is unchanged and still finishes in Ruse.

Sign-in (email, confirmation code and authenticator) runs entirely inside the window and depends on muse.ai's own flow. If muse.ai changes that flow to a host Ruse does not allow, the blocked host is logged by origin and the allowlist needs one more entry.

Ruse registers one small script on muse.ai pages only that forwards an outside click to the browser when the site's own script would otherwise swallow it; it reads no page content, changes nothing on the page and sends nothing except that one `window.open` call. The window itself allows muse.ai, facebook.com, meta.com and instagram.com and their subdomains. A new window on muse.ai itself, and any non-web scheme such as `mailto:`, does not replace the chat either: the first goes to your browser, the second is dropped. Every external request and blocked navigation is logged by origin only (scheme and host, never the path), so the allowlist can be completed from evidence if a flow ever needs one more host.

The click forwarding script is a deliberate, approved exception to this project's no-injection rule. The rule stands everywhere else: no other script is registered, and the script has one job, forwarding a click on a muse.ai page to a link outside muse.ai. `AGENTS.md` states its exact scope.

## Downloads

Downloads land in your own Downloads folder, the path Windows gives the WebView, for example `D:\Downloads` if that is where your Downloads folder lives. Files keep the name the site sends, cleaned where Windows would refuse it: control characters and `\ / : * ? " < > |` are removed, Unicode format characters such as the bidi overrides are removed too, and Windows device names such as `CON` or `LPT1` get a leading underscore (`_CON`), because a leading underscore is a real file name and `download` is not. A `Content-Disposition` header that only carries a bare token like `attachment` falls back to the name in the URL. An existing file is never overwritten: the second copy becomes `name (1).ext`, and names are reserved as soon as a download starts so two downloads can never share one, and released when the download finishes, fails or is cancelled. The chosen name and the WebView2 default path are logged, every toast logs whether Windows accepted it, the tray tooltip names the file while it downloads and returns to `Ruse` a few seconds after it ends, and the tray menu has **Open Downloads folder**. A finished download also raises a small native dialog naming the file with **Open folder** and **Close**, shown on its own thread so it arrives while Ruse is hidden in the tray; the tray toggle **Download complete dialog** turns it off and it is on by default. That dialog is the one report Windows cannot refuse.

## Known limits

- No local file bridge. Ruse adds no native file picker of its own and no native API to the page: uploads go through muse.ai's own file picker and drag and drop, and the site's browser-side uploader does the rest.
- An unsent draft, a running recording or an upload in flight is lost if the window is destroyed at the threshold, which only happens with **Enable destroy** ticked. It is off by default and **Destroy now** is disabled while it is off.
- A WebView2 crash loses the draft even with destroy off. A browser process crash rebuilds the window on the last chat, without focus while hidden; a renderer crash asks before reloading, and the reload loses the draft too.
- A left click on the tray icon opens Ruse whenever it is hidden, minimized or closed to the tray. Only a window that is already on screen and not minimized is hidden to the tray by the same click.
- Untested, accepted: Windows shutdown with Ruse in the tray, the offline page on real network loss, and the hotkey on an AltGr keyboard layout.
- Turning GPU acceleration off switches to a separate profile, so sign in once in that mode; turning it back on returns to the normal, still signed in profile. Ruse warns with a toast the first time the GPU off profile is created.
- The installer and the exe are not Authenticode signed, so SmartScreen may warn on first install. The update itself is signed with the project's updater key and checked before it runs.
- No Microsoft Store listing, no settings window. The tray toggles and the config file are the settings.
- No watched folder, no screenshot region selection, no configurable hotkeys.
- Toasts need a registered app identity and Windows notifications on; when a toast is refused Ruse logs the reason and the download completion still arrives as a dialog. See `TESTING.md`.
- No telemetry and no analytics of any kind.

## Building it

Builds run on GitHub Actions; a local Rust toolchain is optional. The workflow in `.github/workflows/build.yml` installs Node and Rust, verifies the checked-in Windows icon set (see [artwork and palette](assets/README.md)), runs `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test` and `npx tauri build`, then uploads the NSIS installer artifact. Pushing a `v*` tag runs `.github/workflows/release.yml`, which attaches the same installer to a GitHub release with the matching changelog section.

Pinned versions: Tauri 2.13.0, tauri-build 2.8.0, Tauri CLI 2.13.0, the official plugins global-shortcut 2.4.1, single-instance 2.5.5, autostart 2.7.0, opener 2.7.3, updater 2.14.1, webview2-com 0.39.1 and windows 0.62.2 (the versions Tauri 2.13.0 itself resolves; autostart 2.7.0 needs tauri ^2.12), plus notify-rust 4 for toasts and winreg 0.52 to write the app identity key that toasts need (write only: a failed write is logged, nothing is read back). Toasts do not go through a Tauri notification plugin: its Windows backend discards the result of the call, so a refused toast still looked sent. The build steps and the rules a change must follow are in `AGENTS.md`.

## Licence

MIT, copyright Samer Askar, 2026. See `LICENSE`.