##! Build one tm release target, and with --test run the full suite and the parity suites against it. Run it with bootstrap/buildlib-tasks.
const RELEASE = ["build", "--locked", "--profile", "dist", "--bin", "tm", "-Z", "build-std=std", "-Z", "build-std-features="]
const RELEASE_FLAGS = "-Zlocation-detail=none -Zunstable-options -Cpanic=immediate-abort"
const TEST = ["--locked", "--quiet", "--no-fail-fast", "--", "--test-threads=4"]

proc run_program(program: Str, arguments: List[Str]) -> Result[Unit, Error] {
  let status = process.run(process.command_argv(program, arguments))?
  exit status.shell_code()? unless status.ok
}

# Cargo for a Linux target that links the Crabc libc pinned in crabc.lock.json.
proc crabc_cargo(target: Str, options: List[Str], arguments: List[Str]) -> Result[Unit, Error] {
  let entry = f"{env.get("XSH_MODULE_PATH")?}/crabc_cargo.xsh"
  let xsh = p"/proc/self/exe".readlink()?.display()
  let pins = ["--lock", "tasks/crabc.lock.json", "--target", target, "--cache", ".work/crabc"]
  run_program(xsh, ["xsh", entry, "--", "--"] + pins + options + ["--"] + arguments)
}

# The tests run on this machine, so a Linux target must have its architecture.
proc linux_release(target: Str, test: Bool) -> Result[Unit, Error] {
  let binary = f"target/{target}/dist/tm"
  env ({[f"CARGO_TARGET_{target.upper().replace("-", with: "_")}_RUSTFLAGS"]: RELEASE_FLAGS}) {
    crabc_cargo(target, ["--binary", binary], RELEASE)?
  }
  print fp"{binary}.crabc-link.json".read_text()?
  if test {
    # The dev profile aborts on panic, which a test build of std cannot link.
    env ({CARGO_PROFILE_DEV_PANIC: "unwind"}) {
      crabc_cargo(target, [], ["test", "-Z", "build-std=std"] + TEST)?
    }
  }
  fp"{binary}".copy(to: fp"tm-{target}-static", overwrite: true)?
}

proc macos_release(target: Str, test: Bool) -> Result[Unit, Error] {
  let binary = f"target/{target}/dist/tm"
  env ({CARGO_TARGET_AARCH64_APPLE_DARWIN_LINKER: "clang"}) {
    # RUSTFLAGS replaces the flags in .cargo/config.toml, so the one for macOS is repeated.
    env ({RUSTFLAGS: f"{RELEASE_FLAGS} -Clink-arg=-Wl,-dead_strip_dylibs"}) {
      run_program("cargo", ["cargo", "clean", "-p", "tm", "--profile", "dist", "--target", target])?
      run_program("cargo", ["cargo"] + RELEASE + ["--target", target])?
    }
    if test { run_program("cargo", ["cargo", "test", "--release"] + TEST)? }
  }
  fp"{binary}".copy(to: fp"tm-{target}", overwrite: true)?
}

cli main(target: Str, test: Bool = false) {
  let scratch = fs.cwd()? / ".work/tmp"
  scratch.mkdir(parents: true)?
  let binary = fs.cwd()? / f"target/{target}/dist/tm"
  env ({TMPDIR: scratch.display(), TM_BIN: binary.display()}) {
    if test { run_program("tests/support/install-tmux-ref.sh", ["install-tmux-ref.sh"])? }
    if target.ends_with("-linux-musl") {
      linux_release(target, test)?
    } else if target == "aarch64-apple-darwin" {
      macos_release(target, test)?
    } else {
      fail f"unsupported release target: {target}"
    }
    if test { run_program("make", ["make", "parity"])? }
  }
}
