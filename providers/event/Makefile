.DEFAULT_GOAL := all
.DELETE_ON_ERROR:

BUILD ?= build
CFLAGS ?= -O2

.PHONY: all clean
all: $(BUILD)/libzorn-event.a

$(BUILD)/event.o: event.c event.h Makefile
	@mkdir -p $(@D)
	$(CC) $(CPPFLAGS) -I../../runtime/include $(CFLAGS) -std=c17 -Wall -Wextra -Wpedantic -Werror \
		$(SANITIZE) -MMD -MP -c $< -o $@

$(BUILD)/libzorn-event.a: $(BUILD)/event.o
	$(AR) rcs $@ $^

-include $(BUILD)/event.d

clean:
	$(RM) -r build
