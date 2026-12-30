NAME       := tm

# Builds use Forge when it is on PATH (the buildlib forge tool installs it),
# and plain cargo otherwise.
CARGO ?= $(if $(shell command -v forge 2>/dev/null),forge,cargo)
HOST       := $(shell rustc -vV | awk '/^host:/ {print $$2}')
TARGET     ?= $(subst -unknown-linux-gnu,-unknown-linux-musl,$(HOST))
TARGET_ENV := $(shell printf '%s' "$(TARGET)" | tr '[:lower:]-' '[:upper:]_')
ifeq (,$(findstring -linux-musl,$(TARGET)))
export CARGO_TARGET_$(TARGET_ENV)_LINKER := clang
endif

.PHONY: build test lint parity release qualify install perf

build:
	$(CARGO) build

test:
	tests/support/install-tmux-ref.sh
	$(CARGO) test --quiet -- --test-threads=4

lint:
	CARGO_BUILD_WARNINGS=deny $(CARGO) check --all-targets --all-features

parity:
	tests/support/install-tmux-ref.sh
	$(CARGO) test --features parity --test tmux_parity --test tmux_histories --test tmux_unicode_history --test tmux_bindings --test tmux_option_rows --test tmux_mode_rows --test tmux_lifecycle_rows

# Builds a release. On Linux it links the pinned Crabc libc.
release:
	bootstrap/buildlib-tasks tasks/build.xsh $(TARGET)

# Builds a release, then runs the full suite and the parity suites against it.
qualify:
	bootstrap/buildlib-tasks tasks/build.xsh $(TARGET) --test

install: release
	cp target/$(TARGET)/dist/$(NAME) ~/.local/bin/$(NAME)
	@if test "$$(uname -s)" = Darwin; then \
		codesign -fs - ~/.local/bin/$(NAME); \
	fi

perf:
	cargo bench --features render-bench --bench tm_performance -- --sample-count 20 --sample-size 10 --format terse

.PHONY: clean
clean:
	@if test -L ./target || { test -e ./target && ! test -d ./target; }; then \
	  printf '%s\n' 'make clean: ./target must be a local build directory' >&2; exit 1; \
	fi
	rm -rf -- ./target
