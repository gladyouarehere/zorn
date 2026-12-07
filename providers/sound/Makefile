CC ?= cc
CFLAGS ?= -O2
BUILD ?= build
san_flags := -fsanitize=address,undefined -fno-omit-frame-pointer -g -O1

.PHONY: all asan clean
all: $(BUILD)/agentlang-sound

$(BUILD)/agentlang-sound: sound.c Makefile
	@mkdir -p $(@D)
	$(CC) $(CPPFLAGS) $(CFLAGS) $(SANITIZE) -std=c17 -Wall -Wextra -Wpedantic -Werror \
		$$(pkg-config --cflags libpulse-simple) $< -o $@ $(LDFLAGS) $$(pkg-config --libs libpulse-simple)

asan:
	$(MAKE) BUILD='$(BUILD)/asan' SANITIZE='$(san_flags)' all

clean:
	$(RM) -r build
