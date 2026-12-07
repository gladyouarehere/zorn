CC ?= cc
CFLAGS ?= -O2
STRICT := -std=c17 -Wall -Wextra -Wpedantic -Werror

.PHONY: all check clean
all: build/agentlang-window build/frame-peer build/frame-test

build/agentlang-window: window.c frame.h scene.inc
	@mkdir -p $(@D)
	$(CC) $(CPPFLAGS) $(CFLAGS) $(STRICT) \
		$$(pkg-config --cflags sdl2) $< -o $@ $(LDFLAGS) $$(pkg-config --libs sdl2)

# Transport test peer and unit checks; no SDL.
build/frame-peer build/frame-test: build/%: %.c frame.h
	@mkdir -p $(@D)
	$(CC) $(CPPFLAGS) $(CFLAGS) $(STRICT) $< -o $@ $(LDFLAGS)

check: build/frame-test
	build/frame-test

clean:
	$(RM) -r build
