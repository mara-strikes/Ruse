# Conventions

## Guards (added after a mistake repeated)
- Report a test, build or fix as passing only after running it in the same task; quote the command and its result, and write "Not verified:" otherwise.
- Never download Rust, a toolchain, crate sources or crate archives into this project folder. GitHub Actions is the only build machine; fetch artifacts through the Actions API. The owner deleted `.mlai/tsrc` and `w62` for this reason and they stay gone.
