CC ?= cc
CFLAGS ?= -O2

.PHONY: all clean
all: build/agentlang-window

build/agentlang-window: window.c scene.inc
	@mkdir -p $(@D)
	$(CC) $(CPPFLAGS) $(CFLAGS) -std=c17 -Wall -Wextra -Wpedantic -Werror \
		$$(pkg-config --cflags sdl2) $< -o $@ $(LDFLAGS) $$(pkg-config --libs sdl2)

clean:
	$(RM) -r build
