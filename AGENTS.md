# Working rules for this repository

These apply to anyone sending a change, human or automated. They are
requirements, not advice.

Muse is an unofficial project. It is not made by, endorsed by or connected to
muse.ai or Meta, and nothing here may suggest otherwise.

## Builds and checks

- GitHub Actions is the build machine. `.github/workflows/build.yml` runs
  `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test` and an NSIS
  package build for every push and pull request. Do not add a build step that
  needs a toolchain, SDK or service the workflow does not already install.
- A change is done when the Actions run for its commit is green. Read the failing
  step and fix the cause; never add `continue-on-error` or skip a step to get a
  green run.
- Try to keep CI the only required setup: a contributor without a local Rust
  toolchain can still build and test the project by pushing a branch.
- Tests cover behaviour, not implementation details. A test that only restates
  the code is worth less than one that would fail on a real regression.
- Never download Rust, a toolchain, crate sources or crate archives into this
  project folder. No `rustup`, no `cargo vendor`, no unpacked crate trees, no
  scratch target directories. GitHub Actions is the only machine that compiles
  anything here, so when a check needs cargo, push a branch and read the run.
  Build artifacts come back through the Actions API, never from a local build.

## Files and code

- No em dashes in any file. Use a comma, a colon or two sentences.
- PowerShell files, if any are added, are pure ASCII or UTF-8 with a BOM.
- Edit source files with exact text replacement. Do not rewrite them with
  one-line scripts that corrupt quotes or braces.
- The click forwarding script in `src-tauri/src/webview_hooks.rs` is the only
  script this project injects into the page, and it exists for one job: sending
  an off-allowlist link click to the default browser. Do not widen it, do not add
  a second script, and do not give the page a native API.
- Keep the page untouched: it is muse.ai in the system WebView2 runtime.

## Releases

- The version appears in three files and they must agree: `package.json`,
  `src-tauri/Cargo.toml` and `src-tauri/tauri.conf.json`.
- Every user facing change gets a `CHANGELOG.md` entry under its version.
- A release is a `v<version>` tag push. The release workflow attaches
  `Muse_<version>_x64-setup.exe` to the GitHub release. Never upload a hand built
  installer.
- Never force-push. Add commits.
- `TESTING.md` version references and the frozen regression bar stay current.

## Documentation

- `README.md` is for the reader: what it is, install, first five minutes,
  configuration, limits.
- `TESTING.md` is the acceptance script and the frozen numbers.
- Every command and path in the docs must match the code.

## Licence

Muse is MIT licensed, see `LICENSE`. By contributing you agree that your change
is released under the same licence.
