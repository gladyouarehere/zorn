CC ?= cc
CFLAGS ?= -O2
BUILD ?= build
san_flags := -fsanitize=address,undefined -fno-omit-frame-pointer -g -O1

.PHONY: all asan clean
all: $(BUILD)/agentlang-window

$(BUILD)/agentlang-window: window.c scene.inc Makefile
	@mkdir -p $(@D)
	$(CC) $(CPPFLAGS) $(CFLAGS) $(SANITIZE) -std=c17 -Wall -Wextra -Wpedantic -Werror \
		$$(pkg-config --cflags sdl2) $< -o $@ $(LDFLAGS) $$(pkg-config --libs sdl2)

asan:
	$(MAKE) BUILD='$(BUILD)/asan' SANITIZE='$(san_flags)' all

clean:
	$(RM) -r build
