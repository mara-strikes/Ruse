# Playtest Checklist for Ruse v1.x

**Date:** 2026-12-18
**Branch:** main
**Version:** To be determined from git tags

## Overview

This checklist covers the major features added in the recent work, including native replay renderer, profile system improvements, and UI enhancements.

## Feature Testing

### 1. Native Replay Renderer (Experimental)

**Enable the feature:**
1. Open `config.json` in the app data directory
2. Set `"experimental_native_replay": true`
3. Restart Ruse
4. Navigate to a transcript with `?experimental=1` in the URL

**Test the native renderer:**
- [ ] The native replay UI appears instead of the hosted page
- [ ] The experimental flag is respected (off by default)
- [ ] Long replies render smoothly (500+ turns)
- [ ] Code blocks render correctly
- [ ] Text selection works
- [ ] Keyboard focus is visible and accessible
- [ ] Arrow keys move between turns
- [ ] Home/End jump to first/last turn
- [ ] Escape closes menus

**Test performance:**
- [ ] Frame rate is acceptable (target: <33ms p95)
- [ ] First render completes in reasonable time
- [ ] Scrolling is smooth

### 2. Adjustable Per-Speaker Chat Bubbles

**Access the bubbles panel:**
1. In native replay mode with `?experimental=1`
2. Open the bubbles settings panel
3. Select different speaker slots: You, This Muse, Other Muses, System, Tools

**Test presets:**
- [ ] True Black Minimal preset looks good
- [ ] Pill preset renders correctly
- [ ] Squared preset renders correctly
- [ ] No-Bubble preset shows plain text

**Test fine controls:**
- [ ] Change bubble colour and see preview update
- [ ] Change text colour and see preview update
- [ ] Adjust corner radius
- [ ] Adjust width
- [ ] Change alignment
- [ ] Toggle name visibility
- [ ] Toggle avatar visibility
- [ ] Adjust border and glow effects

**Test contrast guard:**
- [ ] Create an unreadable colour combination (e.g., dark text on dark background)
- [ ] Verify warning appears
- [ ] Verify text fix button works
- [ ] Verify export is blocked until readable

**Test theme export/import:**
- [ ] Export current bubble styles as a theme file
- [ ] Import a previously exported theme
- [ ] Verify theme is applied correctly

**Test per-profile persistence:**
- [ ] Change bubble styles for a profile
- [ ] Switch profiles
- [ ] Verify bubble styles persist for the new profile

### 3. Profile Accent Colours

**Set a profile accent colour:**
1. Open the profile menu (tray or shell menu)
2. Select a profile
3. Set its accent colour

**Test the accent colour:**
- [ ] Window border is painted with the accent colour
- [ ] Tray icon reflects the accent colour
- [ ] Accent colour is applied consistently
- [ ] Multiple profiles have different accent colours
- [ ] Accent colours are visually distinct

### 4. Per-Profile Window Registry

**Test window geometry restoration:**
1. Open Ruse and resize the window
2. Move the window to a different position
3. Minimize and restore
4. Close Ruse completely
5. Restart Ruse
- [ ] Window restores to the saved position
- [ ] Window restores to the saved size
- [ ] Maximization state is preserved

**Test with multiple profiles:**
1. Set up multiple profiles with different window positions
2. Switch between profiles
3. Restart Ruse
- [ ] Each profile restores its own window geometry
- [ ] No geometry is lost or corrupted

**Test crash recovery:**
1. Open Ruse and set a window position
2. Kill the process from Task Manager
3. Restart Ruse
- [ ] Window geometry is restored after crash

**Test GPU mode switching:**
1. Enable GPU acceleration in one profile
2. Disable GPU acceleration in another profile
3. Restart Ruse
- [ ] Each profile maintains its own window geometry
- [ ] No geometry is shared between GPU modes

### 5. Tray Mini Mode Status Strip

**Test mini mode:**
1. Click the tray icon to show the tray menu
2. Select "Mini mode" or use the tray toggle
- [ ] The main window collapses to a 200x120 status strip
- [ ] The status strip shows profile information
- [ ] The status strip shows provider reachability
- [ ] Expanding the status strip restores the main window

**Test tray menu:**
- [ ] All tray menu items work correctly
- [ ] Profile switching works from tray
- [ ] Always-on-top toggle works
- [ ] Quit works correctly

### 6. Account Switcher in Shell Menu

**Test the account switcher:**
1. Click the app menu (top-left)
2. Navigate to the account switcher section
- [ ] All configured profiles are listed
- [ ] Active profile is highlighted
- [ ] Switching profiles works
- [ ] Profile switch requires restart (current behavior)

### 7. Profile Cycling Hotkeys

**Test global hotkey cycling:**
1. Open Ruse with multiple profiles
2. Press `Ctrl+Alt+P`
- [ ] Ruse restarts with the next profile
- [ ] Profile cycling wraps around to the first profile

**Test Ctrl+digit hotkeys:**
1. With multiple profiles configured
2. Press `Ctrl+1` through `Ctrl+9`
- [ ] Each hotkey switches to the corresponding profile
- [ ] Profiles are in the correct menu order
- [ ] Pressing a key with no profile does nothing (passes through)

**Test single profile behavior:**
1. With only one profile configured
2. Press the cycling hotkeys
- [ ] Nothing happens (no restart)
- [ ] No error messages

**Test custom hotkey combinations:**
1. Set a custom hotkey combination in profile config
2. Test the custom combination
- [ ] Custom combination cycles profiles
- [ ] If combination cannot be registered, a toast appears
- [ ] If combination collides with a default, it logs but doesn't break

### 8. Per-Profile Window Registry and Memory Guard

**Test memory guard:**
1. Create multiple profiles with open windows
2. Monitor memory usage
- [ ] Each profile's window has its own memory allocation
- [ ] Memory is not leaked when switching profiles
- [ ] Memory guard prevents excessive resource usage

**Test per-profile settings:**
1. Set different settings for different profiles
2. Switch between profiles
3. Verify settings are preserved
- [ ] Download directories are separate
- [ ] Sign-in state is separate
- [ ] Window geometry is separate

## Regression Testing

### General Functionality

- [ ] Ruse starts correctly
- [ ] Signing into muse.ai works
- [ ] Creating new chats works
- [ ] Viewing transcripts works
- [ ] The hosted page (non-experimental) still works correctly
- [ ] No WebView2 processes are leaked

### Window Management

- [ ] Window can be moved
- [ ] Window can be resized
- [ ] Window can be maximized/minimized
- [ ] Window can be closed properly
- [ ] Window destroys correctly when closed
- [ ] Summon from tray works

### Settings and Configuration

- [ ] Config file is saved correctly
- [ ] Settings persist across restarts
- [ ] GPU acceleration toggle works
- [ ] Theme settings work
- [ ] Download directory settings work

### Tray Functionality

- [ ] Tray icon appears in system tray
- [ ] Tray menu opens correctly
- [ ] All tray menu items work
- [ ] Tray icon shows correct state
- [ ] Clicking the icon toggles the window

## Accessibility Testing

### Keyboard Navigation

- [ ] All controls are accessible via keyboard
- [ ] Focus is visible when navigating
- [ ] Escape key closes menus
- [ ] Tab key navigates through controls
- [ ] Enter key activates controls

### Screen Reader Support

- [ ] All controls have proper labels
- [ ] Status messages are announced
- [ ] Error messages are announced
- [ ] Success messages are announced

### Visual Accessibility

- [ ] Text contrast is sufficient
- [ ] Font sizes are legible
- [ ] Focus indicators are visible
- [ ] Colorblind mode works (if supported)
- [ ] High contrast mode works (if supported)

### Motion and Animation

- [ ] `prefers-reduced-motion` is respected
- [ ] No flashing or strobing animations
- [ ] Animations are smooth and not distracting

## Performance Testing

### Startup Performance

- [ ] Ruse starts within reasonable time (<5 seconds)
- [ ] No lag during startup
- [ ] No error messages during startup

### Memory Usage

- [ ] Memory usage is reasonable (<200MB for normal operation)
- [ ] Memory does not grow unbounded during use
- [ ] Memory is released when windows are closed

### CPU Usage

- [ ] CPU usage is reasonable during normal operation
- [ ] No CPU spikes during idle
- [ ] Scrolling is smooth

### Storage Usage

- [ ] Config file is small and readable
- [ ] No unnecessary files are created
- [ ] Data directories are organized

## Edge Cases and Stress Testing

### Multiple Profiles

- [ ] Create 5+ profiles
- [ ] Switch between profiles rapidly
- [ ] Switch profiles while windows are open
- [ ] All profiles work correctly

### Extreme Window Sizes

- [ ] Test with very small window (200x120)
- [ ] Test with very large window (3840x2160)
- [ ] Test with window off-screen

### Network Conditions

- [ ] Test with slow network
- [ ] Test with intermittent connection
- [ ] Test while reconnecting

### System Stress

- [ ] Test while other applications are running
- [ ] Test while system is under load
- [ ] Test during file operations

## Known Limitations

Document any limitations encountered:

- [ ] List any bugs or issues found
- [ ] Note any features that don't work as expected
- [ ] Document any workarounds found

## Recommendations

- [ ] List any improvements or features that would be valuable
- [ ] Note any usability issues
- [ ] Suggest any changes to the design

## Sign-Off

**Playtest completed by:**
Date:

**Overall rating:** [ ] Excellent [ ] Good [ ] Fair [ ] Poor

**Comments:**
