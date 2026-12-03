# vt100 provenance

This is the crates.io source for `vt100` 0.18.1 (MIT; see [LICENSE](LICENSE)).
Upstream: https://github.com/doy/vt100-rust, tag `v0.18.1`, commit
`fb0f54ec7222f4805f33cd3ca530229e0a0fe6ad`. The unmodified crate archive
has SHA-256 `eb05cdd19ae8707bf6a0a269972c07e6358103a7079faec749dec318a5b3dc23`.

The local patch retains OSC 8 payloads in sparse per-row metadata so
unlinked history does not grow a pointer per cell. Grid operations carry
the metadata with the cell; overwrite and erasure drop it. Link text is
shared and freed with the last reference. The engine does not open a link
or emit it from the existing ANSI formatters.
The patch also exposes indexed retained rows without moving the viewport,
and stores intact horizontal tab spans alongside links for copy-mode reads.
The checkpoint patch adds a callback-free parser fork and a checked codec for
both grids, cells, retained rows and the pinned vte continuation.
Forked grids share cell backing until the first row edit. Each row stores
its cells and reference counts in one allocation; row metadata remains
independent.
The vendored crate does not include the optional embedded I/O adapter or
dependencies for unpublished upstream integration tests.

Run the vendored engine tests with `cargo test --manifest-path vendor/vt100/Cargo.toml`.
The OSC 8 tests live in `src/perform.rs`; the tab metadata test is in `src/row.rs`.
