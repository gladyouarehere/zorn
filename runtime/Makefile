.DEFAULT_GOAL := all
.DELETE_ON_ERROR:

BUILD ?= build
CFLAGS ?= -O2

# Under -std=c17, each .c file must define any needed feature-test macro first:
# _XOPEN_SOURCE 700 for sigaltstack, SA_ONSTACK and clock_gettime;
# _GNU_SOURCE only where unavoidable (for example, SO_PEERCRED).
strict_cflags := -std=c17 -Wall -Wextra -Wpedantic -Werror
fixture_cflags := -O2 -fPIC -fvisibility=hidden -fno-strict-aliasing -ffp-contract=off
san_flags := -fsanitize=address,undefined -fno-omit-frame-pointer -g -O1
runtime_libs := -pthread -ldl -lm

rt_sources := $(filter-out src/main.c,$(wildcard src/*.c))
provider := $(BUILD)/providers/event/event.o
host_provider := $(BUILD)/host/providers/event/event.o
rt_objects := $(patsubst %.c,$(BUILD)/%.o,$(rt_sources)) $(provider)
archive := $(BUILD)/libagentlang_rt.a
host := $(if $(wildcard src/main.c),$(BUILD)/agentlang-host)
fixture_host := $(BUILD)/tests/fixture-host
tool_sources := $(wildcard tools/*.c)
tools := $(patsubst %.c,$(BUILD)/%,$(tool_sources))
test_sources := $(wildcard tests/test_*.c)
tests := $(patsubst %.c,$(BUILD)/%,$(test_sources))
# test_abi again, against the portable overflow fallback of agentlang_rt.h.
tests += $(if $(filter tests/test_abi.c,$(test_sources)),$(BUILD)/tests/test_abi_portable)
fixtures := $(patsubst %.c,$(BUILD)/%.so,$(wildcard tests/fixtures/*.c))
objects := $(rt_objects) $(host:$(BUILD)/agentlang-host=$(BUILD)/src/main.o) \
           $(patsubst %.c,$(BUILD)/%.o,$(tool_sources) $(test_sources))
objects += $(addsuffix .o,$(filter %/test_abi_portable,$(tests)))
objects += $(BUILD)/qualification/profile.o $(BUILD)/qualification/services.o $(BUILD)/tests/fixture-main.o

# The production host defines and exports the compiler services that bundles
# bind to (qualification/services.c), uninstrumented in every build. Its
# admission record comes from check.py.
loop_patterns := $(shell $(CC) -Werror -fno-tree-loop-distribute-patterns -x c -c -o /dev/null /dev/null \
                   2>/dev/null && echo -fno-tree-loop-distribute-patterns)
$(BUILD)/qualification/services.o: object_cflags := -ffreestanding -fno-builtin -fno-stack-protector $(loop_patterns) \
                                                    $(if $(SANITIZE),-fno-sanitize=all -DAL_SANITIZED_SERVICES)
host_services := $(BUILD)/qualification/services.o
host_exports := -Wl,--dynamic-list=qualification/exports.list
profile := $(if $(host),$(BUILD)/agentlang-host.profile)

# A sanitizer host links its own copy of the runtime, compiled with
# AL_SANITIZED_SERVICES: the native-service closure stays uninstrumented and does
# not enter the sanitizer runtime (include/agentlang_native.h), so check.py can
# bound it. Everything else in it is instrumented, and the tests keep linking
# the fully instrumented archive. A release host links the archive itself.
host_rt := $(if $(SANITIZE),$(patsubst %.c,$(BUILD)/host/%.o,$(rt_sources)) $(host_provider),$(archive))
objects += $(if $(SANITIZE),$(patsubst %.c,$(BUILD)/host/%.o,$(rt_sources)) $(host_provider))

# Fuzzing (fuzz/README.md): libFuzzer harnesses fuzz/fuzz_<target>.c with seed
# corpora fuzz/corpus/<target>/. The test path replays the corpus through
# fuzz/driver.c against this build's archive (instrumented under asan), after
# checking the generated corpora against fuzz/gen_corpus.c.
fuzz_targets := $(patsubst fuzz/fuzz_%.c,%,$(wildcard fuzz/fuzz_*.c))
fuzz_replay := $(addprefix $(BUILD)/fuzz/replay-,$(fuzz_targets))
fuzz_libfuzzer := $(addprefix $(BUILD)/fuzz/libfuzzer-,$(fuzz_targets))
fuzz_gen := $(if $(wildcard fuzz/gen_corpus.c),$(BUILD)/fuzz/gen_corpus)
fuzz_generated := alstate reflect
objects += $(patsubst %.c,$(BUILD)/%.o,$(wildcard fuzz/*.c)) $(BUILD)/fuzz/fuzz_rpc-strict.o
FUZZ_CC ?= clang
FUZZ_SECONDS ?= 60
# FUZZ_STRICT=1 also fails on the known issues the harnesses tolerate (fuzz/README.md).
FUZZ_STRICT ?=
fuzz_strict := $(filter 1,$(FUZZ_STRICT))
fuzz_suffix := $(if $(fuzz_strict),-strict)
fuzz_known := fuzz/crashes/rpc-method-embedded-nul
fuzz_san := $(san_flags) -fno-sanitize-recover=all
fuzz_libfuzzer_san := -fsanitize=fuzzer-no-link,address,undefined -fno-sanitize-recover=all \
                      -fno-omit-frame-pointer -g -O1
fuzz_check_corpus = set -e; out='$(BUILD)/fuzz/corpus-check'; rm -rf "$$out"; "$(fuzz_gen)" "$$out"; \
	for d in $(fuzz_generated); do \
		diff -r "fuzz/corpus/$$d" "$$out/$$d" || { echo "fuzz/corpus/$$d is stale: run make fuzz-corpus" >&2; exit 1; }; \
	done
fuzz_replay_corpus = set -e; for t in $(fuzz_targets); do \
		UBSAN_OPTIONS=halt_on_error=1:print_stacktrace=1 "$(BUILD)/fuzz/replay-$$t" "fuzz/corpus/$$t"; \
	done

.PHONY: all test asan check-compilers clean FORCE fuzz-replay fuzz-replay-run fuzz-smoke fuzz-smoke-run fuzz-corpus
all: $(archive) $(host) $(tools) $(profile)

test: all $(tests) $(fixtures) $(fixture_host) $(fuzz_replay) $(fuzz_gen)
	@awk 'sub(/^[[:space:]]*#[[:space:]]*include[[:space:]]*/, "") { sub(/>.*/, ">"); if ($$0 !~ /^<(float|stdatomic|stdbool|stddef|stdint)\.h>$$/) { print "abi_header_includes: unexpected " $$0; exit 1 } if (!seen[$$0]++) n++ } END { if (n != 5) { print "abi_header_includes: expected five headers"; exit 1 } }' include/agentlang_rt.h
	@echo "standalone agentlang_rt.h ($(CC))"; \
	printf '#include "agentlang_rt.h"\n' | $(CC) $(CPPFLAGS) -Iinclude $(CFLAGS) $(strict_cflags) -x c -c -o /dev/null -
	@set -e; \
	export AGENTLANG_BUILD_DIR='$(abspath $(BUILD))' AGENTLANG_HOST='$(abspath $(host))'; \
	export AGENTLANG_HOST_QUALIFIED='$(if $(wildcard $(profile)),1,0)'; \
	echo "production host profile: $(if $(wildcard $(profile)),qualified ($(profile)),NOT qualified: the production host refuses cells)"; \
	for test in $(tests); do echo "$$test"; "$$test"; done
	@set -e; \
	actual=$$(mktemp); \
	trap 'rm -f "$$actual"' EXIT; \
	"$(BUILD)/tools/print_platform" > "$$actual"; \
	cmp platform/base.alplatform.json "$$actual"
	@if command -v python3 >/dev/null 2>&1; then cd qualification && python3 -m unittest -q test_check; fi
	@$(fuzz_check_corpus)
	@$(fuzz_replay_corpus)
	@echo "repeated build of $(BUILD) by its absolute path"; \
	$(MAKE) --no-print-directory BUILD='$(abspath $(BUILD))' all > /dev/null

asan:
	$(MAKE) BUILD=build/asan SANITIZE='$(san_flags)' test

check-compilers:
	@set -e; for cc in gcc clang; do \
		if command -v "$$cc" >/dev/null 2>&1; then \
			$(MAKE) BUILD="build/$$cc" CC="$$cc" test; \
		fi; \
	done

# Corpus replay in a dedicated ASan+UBSan build that stops at the first report.
# The reproducer of the known issue tk-54fc62 must still fail the strict build
# and pass the tolerant one; once it is fixed, the tolerance in fuzz/fuzz_rpc.c
# goes and the reproducer moves into fuzz/corpus/rpc/.
fuzz-replay:
	$(MAKE) BUILD='build/fuzz/replay-$(notdir $(CC))$(fuzz_suffix)' SANITIZE='$(fuzz_san)' fuzz-replay-run

fuzz-replay-run: $(fuzz_replay) $(fuzz_gen) $(BUILD)/fuzz/replay-rpc-strict
	@$(fuzz_check_corpus)
	@$(fuzz_replay_corpus)
	@set -e; log='$(BUILD)/fuzz/known-issue.log'; export UBSAN_OPTIONS=halt_on_error=1; \
	if "$(BUILD)/fuzz/replay-rpc-strict" $(fuzz_known) > "$$log" 2>&1; then \
		echo "fuzz-replay: the strict build passes $(fuzz_known): if tk-54fc62 is fixed, remove its tolerance in fuzz/fuzz_rpc.c and move the reproducer into fuzz/corpus/rpc/" >&2; \
		exit 1; \
	fi; \
	if "$(BUILD)/fuzz/replay-rpc" $(fuzz_known) >> "$$log" 2>&1; then known=pass; else known=fail; fi; \
	if [ "$$known" != "$(if $(fuzz_strict),fail,pass)" ]; then \
		cat "$$log" >&2; echo "fuzz-replay: replay-rpc should $(if $(fuzz_strict),fail,pass) on $(fuzz_known)" >&2; exit 1; \
	fi; \
	echo "known issue tk-54fc62 ($(fuzz_known)): fails the strict build, $(if $(fuzz_strict),fails,tolerated by) this build"

# libFuzzer for FUZZ_SECONDS per target, from a scratch copy of the corpus;
# crashes, leaks and timeouts land in build/fuzz/artifacts/ and fail the target.
fuzz-smoke:
	@mkdir -p build/fuzz; \
	printf 'int LLVMFuzzerTestOneInput(const unsigned char *d, unsigned long n) { (void)d; (void)n; return 0; }\n' \
		> build/fuzz/probe.c; \
	if ! $(FUZZ_CC) -fsanitize=fuzzer -o build/fuzz/probe build/fuzz/probe.c > build/fuzz/probe.log 2>&1; then \
		cat build/fuzz/probe.log >&2; \
		echo "fuzz-smoke: $(FUZZ_CC) cannot link libFuzzer targets (-fsanitize=fuzzer); set FUZZ_CC to a clang with compiler-rt" >&2; \
		exit 1; \
	fi
	$(MAKE) BUILD=build/fuzz/smoke$(fuzz_suffix) CC='$(FUZZ_CC)' SANITIZE='$(fuzz_libfuzzer_san)' fuzz-smoke-run

fuzz-smoke-run: $(fuzz_libfuzzer)
	@set -e; mkdir -p build/fuzz/artifacts; \
	for t in $(fuzz_targets); do \
		corpus="build/fuzz/corpus/$$t"; log="build/fuzz/smoke-$$t.log"; \
		rm -rf "$$corpus"; mkdir -p "$$corpus"; cp "fuzz/corpus/$$t"/* "$$corpus"/; \
		case "$$t" in json|rpc) dict=-dict=fuzz/json.dict ;; *) dict= ;; esac; \
		echo "fuzz-smoke $$t: $(FUZZ_SECONDS)s, log $$log"; \
		if ! "$(BUILD)/fuzz/libfuzzer-$$t" -max_total_time=$(FUZZ_SECONDS) -timeout=10 -rss_limit_mb=2048 \
			-print_final_stats=1 -artifact_prefix="build/fuzz/artifacts/$$t-" $$dict "$$corpus" > "$$log" 2>&1; then \
			tail -n 60 "$$log" >&2; echo "fuzz-smoke: $$t failed; see build/fuzz/artifacts/" >&2; exit 1; \
		fi; \
		grep -E '^(stat::number_of_executed_units|stat::average_exec_per_sec|stat::peak_rss_mb)|^Done ' "$$log"; \
	done

# Regenerates the binary seed corpora (never touched by the fuzzers).
fuzz-corpus: $(fuzz_gen)
	rm -rf $(addprefix fuzz/corpus/,$(fuzz_generated))
	"$(fuzz_gen)" fuzz/corpus

# The source directory also invalidates the archive when a source is removed.
$(archive): $(rt_objects) $(wildcard src) Makefile
	@mkdir -p $(@D)
	$(RM) $@
	$(AR) rcs $@ $(rt_objects)

# Cell-reachable providers: sqrt must compile to an instruction, not a libm call.
$(BUILD)/src/platform.o $(BUILD)/host/src/platform.o: object_cflags := -fno-math-errno
# The sanitizer host's allocator is cell-reachable as a whole, including the
# inline helpers of agentlang_rt.h it instantiates.
$(BUILD)/host/src/arena.o $(BUILD)/host/src/bytes.o $(BUILD)/host/src/domain.o: object_cflags := -fno-sanitize=all
# The provider's own Makefile tracks its sources and the runtime headers they
# include, so it is consulted on every build; its dependency files name paths
# relative to providers/event and are never included here. A change to this
# Makefile, which sets the provider's flags, rebuilds it.
$(provider) $(host_provider): FORCE
$(provider): Makefile
	$(MAKE) -C ../providers/event BUILD="$(abspath $(BUILD))/providers/event" CC="$(CC)" AR="$(AR)" \
		CFLAGS="$(CFLAGS)" CPPFLAGS="$(CPPFLAGS)" SANITIZE="$(SANITIZE)" $(if $(filter Makefile,$?),-B)
$(host_provider): Makefile
	$(MAKE) -C ../providers/event BUILD="$(abspath $(BUILD))/host/providers/event" CC="$(CC)" AR="$(AR)" \
		CFLAGS="$(CFLAGS)" CPPFLAGS="$(CPPFLAGS) -DAL_SANITIZED_SERVICES" SANITIZE="$(SANITIZE)" \
		$(if $(filter Makefile,$?),-B)
FORCE:
$(BUILD)/host/%.o: %.c Makefile
	@mkdir -p $(@D)
	$(CC) $(CPPFLAGS) -Iinclude $(CFLAGS) $(strict_cflags) -pthread $(SANITIZE) -DAL_SANITIZED_SERVICES $(object_cflags) \
		-MMD -MP -c $< -o $@
$(BUILD)/tests/test_abi_portable.o: tests/test_abi.c Makefile
	@mkdir -p $(@D)
	$(CC) $(CPPFLAGS) -Iinclude $(CFLAGS) $(strict_cflags) -pthread $(SANITIZE) -DAL_FORCE_PORTABLE_OVERFLOW \
		-MMD -MP -c $< -o $@
$(BUILD)/%.o: %.c Makefile
	@mkdir -p $(@D)
	$(CC) $(CPPFLAGS) -Iinclude $(CFLAGS) $(strict_cflags) -pthread $(SANITIZE) $(object_cflags) -MMD -MP -c $< -o $@

ifneq ($(host),)
$(host): $(BUILD)/src/main.o $(host_rt) $(BUILD)/qualification/profile.o $(host_services) qualification/exports.list
	$(CC) $(LDFLAGS) $(SANITIZE) -Wl,-z,now -Wl,--build-id=sha1 $(host_exports) -o $@ $(filter %.o %.a,$^) $(LDLIBS) $(runtime_libs)

# The record pins the qualified bounds to this executable and the objects it
# loads. Without one (check.py found no finite bound within H, or python3 or
# binutils are missing) the host refuses every cell; the build itself succeeds.
ifneq ($(profile),)
$(profile): $(host) qualification/check.py
	@$(RM) "$@"
	@if python3 qualification/check.py --host $(host) --record $@ > $(BUILD)/agentlang-host.evidence.json; then \
		echo "qualified $(host): $(BUILD)/agentlang-host.evidence.json"; \
	else \
		echo "warning: $(host) is NOT qualified; see $(BUILD)/agentlang-host.evidence.json" >&2; \
	fi
endif

# Native fixture integration tests are not evidence for a shipped profile.
$(BUILD)/tests/fixture-main.o: src/main.c Makefile
	@mkdir -p $(@D)
	$(CC) $(CPPFLAGS) -Iinclude $(CFLAGS) $(strict_cflags) -pthread $(SANITIZE) -DAL_NATIVE_FIXTURE_HOST -MMD -MP -c $< -o $@

$(fixture_host): $(BUILD)/tests/fixture-main.o $(archive)
	$(CC) $(LDFLAGS) $(SANITIZE) -Wl,-z,now -o $@ $^ $(LDLIBS) $(runtime_libs)
endif

$(BUILD)/tests/test_guard: private override LDFLAGS += -Wl,--wrap=pthread_mutex_lock
$(BUILD)/tests/test_host $(BUILD)/tests/test_store: private override LDFLAGS += -Wl,--wrap=realloc -Wl,--wrap=strdup
$(BUILD)/tests/test_host: private override LDFLAGS += -Wl,--wrap=al_domain_alloc

ifneq ($(strip $(tools) $(tests)),)
$(tools) $(tests): %: %.o $(archive)
	$(CC) $(LDFLAGS) $(SANITIZE) -o $@ $^ $(LDLIBS) $(runtime_libs)
endif

# fuzz_rpc compiles src/rpc.c in and replaces the host (fuzz/fuzz_rpc.c).
$(BUILD)/fuzz/replay-rpc $(BUILD)/fuzz/replay-rpc-strict $(BUILD)/fuzz/libfuzzer-rpc: private override LDFLAGS += \
	-Wl,--wrap=al_host_request -Wl,--wrap=al_host_cell_name -Wl,--wrap=al_host_step_started_ns \
	-Wl,--wrap=al_host_guard -Wl,--wrap=al_guard_request
$(BUILD)/fuzz/replay-%: $(BUILD)/fuzz/fuzz_%.o $(BUILD)/fuzz/driver.o $(archive)
	$(CC) $(LDFLAGS) $(SANITIZE) -o $@ $^ $(LDLIBS) $(runtime_libs)
$(BUILD)/fuzz/libfuzzer-%: $(BUILD)/fuzz/fuzz_%.o $(archive)
	$(CC) $(LDFLAGS) $(SANITIZE) -fsanitize=fuzzer -o $@ $^ $(LDLIBS) $(runtime_libs)
# Keep the harness objects that only the pattern rules above name.
.SECONDARY: $(patsubst %.c,$(BUILD)/%.o,$(wildcard fuzz/fuzz_*.c)) $(BUILD)/fuzz/fuzz_rpc-strict.o
$(BUILD)/fuzz/%.o: object_cflags := $(if $(fuzz_strict),-DAL_FUZZ_STRICT)
$(BUILD)/fuzz/fuzz_rpc-strict.o: fuzz/fuzz_rpc.c Makefile
	@mkdir -p $(@D)
	$(CC) $(CPPFLAGS) -Iinclude $(CFLAGS) $(strict_cflags) -pthread $(SANITIZE) -DAL_FUZZ_STRICT \
		-MMD -MP -c $< -o $@
ifneq ($(fuzz_gen),)
$(fuzz_gen): $(BUILD)/fuzz/gen_corpus.o $(archive)
	$(CC) $(LDFLAGS) $(SANITIZE) -o $@ $^ $(LDLIBS) $(runtime_libs)
endif

$(BUILD)/tests/fixtures/%.so: tests/fixtures/%.c Makefile
	@mkdir -p $(@D)
	$(CC) $(CPPFLAGS) -Iinclude $(strict_cflags) $(fixture_cflags) $(SANITIZE) \
		$(LDFLAGS) -shared -MMD -MP -MF $@.d -MT $@ $< -o $@

-include $(patsubst %.o,%.d,$(filter-out $(provider) $(host_provider),$(objects))) $(addsuffix .d,$(fixtures))

clean:
	$(RM) -r build
