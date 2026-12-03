# Local tools (`.bin/`)

Binaries this repository needs but the machine may lack (Rust, and anything similar later) are
installed **into `.bin/` in the repository**, never globally. `/.bin/` is in `.gitignore`.

| Path | What |
|---|---|
| `.bin/cargo`, `.bin/rustup` | `CARGO_HOME` and `RUSTUP_HOME` of the local toolchain (stable, minimal profile, with `rustfmt` and `clippy`) |
| `.bin/env.sh` | `source .bin/env.sh` puts it first on `PATH` and sets both variables |

Use it in every shell (agents run each command in a fresh shell, so source it in the same command):

```sh
. .bin/env.sh && cargo clippy -p reissbrett-mcp --all-targets
```

If `.bin/` is missing, install it rather than asking for a global install:

```sh
mkdir -p .bin/cargo .bin/rustup
# download rustup-init for the host from https://static.rust-lang.org/rustup/dist/<host>/rustup-init
CARGO_HOME=$PWD/.bin/cargo RUSTUP_HOME=$PWD/.bin/rustup ./rustup-init -y --no-modify-path --profile minimal -c rustfmt -c clippy
```

The workspace needs Rust 1.95 or newer (`rust-version` in `Cargo.toml`). Other missing binaries
(for example `trunk` or a wasm target for `cargo xtask wasm`) go to `.bin/` the same way, with
`cargo install --root .bin/cargo` or a download into `.bin/`.
