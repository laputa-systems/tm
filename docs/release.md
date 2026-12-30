# Release

The pinned toolchain is in [`rust-toolchain.toml`](../rust-toolchain.toml).
The manually triggered GitHub Actions release workflow builds these targets:

- `aarch64-apple-darwin`
- `x86_64-unknown-linux-musl`
- `aarch64-unknown-linux-musl`

Linux executables must have no ELF interpreter or shared-library dependency.
When run through `workflow_dispatch`, the workflow zips all three
executables and creates a prerelease named `release-<sha>`, where `<sha>` is
the full 40-character commit SHA. Linux
builds link the static Crabc libc pinned in
[`tasks/crabc.lock.json`](../tasks/crabc.lock.json).

`make release TARGET=<target>` builds the release. On Linux, Buildlib checks
what was linked and writes a receipt beside the program; this needs `mold`,
Python 3 and a C compiler. `make install` builds the release, copies it to
`~/.local/bin/tm`, and on macOS applies an ad hoc code signature.

`make qualify TARGET=<target>` builds the release, then runs the full test
suite and `make parity` against it through `TM_BIN`. It needs a host of the
target's architecture and the tmux build dependencies. Pull requests run it for
both Linux targets, and the release workflow runs it for all three. See
[testing](testing.md).

Run build and qualification commands through the isolation prefix in
[testing](testing.md#isolation).

## Cargo registry mirror

[`.cargo/config.toml`](../.cargo/config.toml) replaces crates.io with the
mirror `sparse+https://crates.17166969.xyz/current/crates-io/`. Every build
that fetches crates needs that mirror reachable, and fetches fail when it is
not. `Cargo.lock` checksums still pin the crates.io content.
