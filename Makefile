.DEFAULT_GOAL := all

CARGO ?= cargo

.PHONY: all build-compiler build-runtime test test-compiler test-runtime test-e2e asan bench clean
.PHONY: install install-build uninstall
all: build-compiler

build-compiler: build-runtime
	cd compiler && $(CARGO) build --workspace --locked

build-runtime:
	$(MAKE) -C runtime all

test: test-runtime
	$(MAKE) test-compiler
	$(MAKE) test-e2e
	@if [ -f tests/model/patch_queue.py ]; then python3 tests/model/patch_queue.py; fi
	python3 -B -m unittest discover -s bench -p test_report.py
	python3 -B -m unittest discover -s bench -p test_history.py
	python3 -B -m unittest discover -s bench -p test_linux_application.py
	python3 -IB bench/harness/tests/run.py
	python3 -B -m unittest discover -s bench -p test_managed_latency.py
	$(MAKE) bench BENCH_ARGS=--quick

test-runtime:
	$(MAKE) -C runtime test

test-compiler: build-runtime
	cd compiler && $(CARGO) test --workspace --locked

test-e2e:
ifneq ($(wildcard tests/e2e/run.sh),)
test-e2e: all
	./tests/e2e/run.sh
endif

# The multi-file project suite alone (tests/e2e/projects).
.PHONY: test-projects
test-projects: all
	sh ./tests/e2e/projects/run.sh

# Standalone v0.4 fixed-array extents proof (tests/e2e/array_extents/README.md). The frozen
# v0.3.0 tools are built offline into AGENTLANG_COMPAT_OLD on first use.
AGENTLANG_COMPAT_OLD ?= $(CURDIR)/build/compat-v0.3.0
.PHONY: test-array-extents
test-array-extents: all
	@test -f '$(AGENTLANG_COMPAT_OLD)/provenance.json' || python3 -B tests/projects/work_queue/compat/run.py prepare --old '$(AGENTLANG_COMPAT_OLD)'
	AGENTLANG_COMPAT_OLD='$(AGENTLANG_COMPAT_OLD)' python3 -B tests/e2e/array_extents/run.py

# Bounded smoke fuzzing (compiler/crates/al-fuzz, runtime/fuzz): FUZZ_SECONDS per target.
# Needs clang with libFuzzer for the runtime targets. Findings make the target fail.
FUZZ_SECONDS ?= 60
.PHONY: fuzz-smoke fuzz-smoke-compiler fuzz-smoke-runtime
fuzz-smoke: fuzz-smoke-compiler fuzz-smoke-runtime

fuzz-smoke-compiler:
	cd compiler && $(CARGO) run --release --locked -p al-fuzz -- all --seconds $(FUZZ_SECONDS)

fuzz-smoke-runtime:
	$(MAKE) -C runtime fuzz-smoke FUZZ_SECONDS=$(FUZZ_SECONDS)

.PHONY: test-managed
test-managed:
	@command -v python3 >/dev/null || { echo '{"ok":false,"error":"python3 required"}'; exit 1; }
	@python3 -IB tests/e2e/managed/qualify.py

asan:
	$(MAKE) -C runtime asan
ifneq ($(wildcard tests/e2e/run.sh),)
	$(MAKE) build-compiler
	AGENTLANG_E2E_SANITIZE=1 AGENTLANG_HOST=runtime/build/asan/agentlang-host AGENTLANG_PROCESS_BROKER=$(CURDIR)/runtime/build/asan/tools/agentlang_process ./tests/e2e/run.sh
endif
	python3 -IB bench/harness/tests/run.py --asan

bench:
ifneq ($(wildcard bench/run.sh),)
bench: all
	./bench/run.sh $(BENCH_ARGS)
endif

# Local installation (packaging/linux/install.sh). PREFIX defaults to the user-owned ~/.local;
# DESTDIR stages a package. SKILLS_DIR (opt-in, e.g. $(HOME)/.claude/skills) registers the
# installed agent skill as SKILLS_DIR/agentlang. Uninstall removes only the files the install
# wrote, while unchanged, and the skill link while it still points at this prefix.
PREFIX ?= $(HOME)/.local
DESTDIR ?=
SKILLS_DIR ?=

install-build: build-runtime
	cd compiler && $(CARGO) build --release --locked -p al-cli --bin agentlang

install: install-build
	DESTDIR='$(DESTDIR)' SKILLS_DIR='$(SKILLS_DIR)' sh packaging/linux/install.sh install '$(PREFIX)'

uninstall:
	DESTDIR='$(DESTDIR)' sh packaging/linux/install.sh uninstall '$(PREFIX)'

clean:
	$(MAKE) -C runtime clean
	cd compiler && $(CARGO) clean
