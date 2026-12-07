CC ?= cc
CFLAGS ?= -O2
BUILD ?= build
STRICT := -std=c17 -Wall -Wextra -Wpedantic -Werror
san_flags := -fsanitize=address,undefined -fno-omit-frame-pointer -g -O1

.PHONY: all asan check clean
all: $(BUILD)/agentlang-window $(BUILD)/frame-peer $(BUILD)/frame-test

$(BUILD)/agentlang-window: window.c frame.h scene.inc Makefile
	@mkdir -p $(@D)
	$(CC) $(CPPFLAGS) $(CFLAGS) $(SANITIZE) $(STRICT) \
		$$(pkg-config --cflags sdl2) $< -o $@ $(LDFLAGS) $$(pkg-config --libs sdl2)

# Transport test peer and unit checks; no SDL.
$(BUILD)/frame-peer $(BUILD)/frame-test: $(BUILD)/%: %.c frame.h Makefile
	@mkdir -p $(@D)
	$(CC) $(CPPFLAGS) $(CFLAGS) $(SANITIZE) $(STRICT) $< -o $@ $(LDFLAGS)

check: $(BUILD)/frame-test
	$(BUILD)/frame-test

asan:
	$(MAKE) BUILD='$(BUILD)/asan' SANITIZE='$(san_flags)' all

clean:
	$(RM) -r build
