# Muse feature compatibility and upstream provenance

Tracking for issue #122. This is the ongoing feature-compatibility lane: a compact
matrix of official Muse features versus Ruse behavior, plus a separate record of
Rusty Muse upstream commit/tag provenance. It is not a client, not a polling
service, and not a new daemon. Nothing here simulates official behavior, injects
into the page, copies upstream branding, or introduces unsupported protocol
features.

## How to read this

- **Official availability** is what muse.ai publishes in its own release notes or
  shows in the signed-in web/desktop surface. Account- and rollout-gated features
  are not universally available; a feature listed as "available" may still be
  absent from a given account.
- **Ruse WebView behavior** is what the shell actually does with the hosted
  muse.ai page in WebView2. Ruse loads muse.ai itself and injects nothing beyond
  the one approved click-forwarding script (see `AGENTS.md` and `webview_hooks.rs`).
- **Native-client limitation** applies only to the proof-stage native replay
  surface behind `experimental_native_replay`, which has synthetic data and no
  live transport. The native client is not a supported way into muse.ai.
- **Verified revision/platform** is the exact source revision and platform the
  claim was checked against, so each row can be re-checked later.
- **Remaining gap** is what is still unknown or missing before Ruse could be said
  to support the feature.

## Compatibility matrix: Muse Network and Spaces

| Feature | Official web/desktop availability | Ruse WebView behavior | Native-client limitation | Verified revision/platform | Remaining gap |
| --- | --- | --- | --- | --- | --- |
| Muse Network | Not found in public muse.ai release notes or homepage as of 2026-12-25; availability unverified and possibly account/rollout-gated | Not simulated. The shell loads muse.ai in WebView2 and does not inject Network UI, behavior, or branding | n/a (proof stage, no live transport) | muse.ai homepage checked 2026-12-25; Ruse main `6189ed0` on Windows | Whether Network exists as an account-visible feature, and whether the signed-in surface exposes it |
| Create a space | Not found in public muse.ai release notes or homepage as of 2026-12-25; availability unverified and possibly account/rollout-gated | Not simulated. No space creation UI, lifecycle handling, permissions, or shared-space behavior is added by the shell | n/a (proof stage, no live transport) | muse.ai homepage checked 2026-12-25; Ruse main `6189ed0` on Windows | Actual creation, shared-space lifecycle, permissions, multi-profile isolation, reconnect, platform parity |

The private Ruse Windows candidate displayed "Network" and "Create a space" after
sign-in per the issue, but actual creation, the shared-space lifecycle,
permissions, multi-profile isolation, reconnect, and platform parity remain
unverified. Mutating checks must use disposable authorized fixture accounts, not
the owner's personal account.

## Rusty Muse upstream provenance (separate from Ruse's release version)

Upstream: https://github.com/sameraskar/rusty-muse (MIT licensed), tracked at the
`upstream` remote in this repo. Ruse's independent release version is recorded in
`package.json`, `src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json` and the
`muse-wrapper` entry in `src-tauri/Cargo.lock`, and these four must agree at a
release (see `release.yml`).

| Upstream reference | Commit | Date | Version in files | Notes |
| --- | --- | --- | --- | --- |
| upstream/main head | `49f89eca` | 2026-12-16 | 1.1.6 | "Document companion use with the official app" |
| upstream/main tag v1.1.6 | `e56b5e47` | 2026-12-16 | 1.1.6 | Latest stable upstream release |
| upstream/beta head (v1.2.0-beta.10) | `27379b25` | 2026-12-25 | 1.2.0-beta.10 | Beta prerelease channel, development paused until mid-January 2027 |

Relationship to Ruse main (`6189ed0`, version 1.1.6): `upstream/main` is an
ancestor of Ruse main, so Ruse main contains all of upstream main through
`49f89eca` plus Ruse-specific changes. Ruse main is not an ancestor of
`upstream/main`. Ruse has not merged any `v1.2.0-beta.*` work, and none of the
beta channel's file-access, computer-use, kill-switch, tunnel, or native protocol
work is part of Ruse.

No upstream commit or tag mentions Muse Network, Spaces, shared spaces,
multi-profile support, or platform parity. All upstream network references relate
to the optional Cloudflare tunnel functionality, not a Muse Network feature.

## What this does not do

- Does not scrape muse.ai, collect credentials, or run a daemon.
- Does not simulate official Network or Spaces behavior.
- Does not introduce unsupported protocol features or copy upstream branding.
- Does not change signing, profile isolation, native renderer gates, or the #108
  identity hold.
- Does not open implementation PRs: no missing functionality has been verified
  yet, so there is nothing verified to implement.
