RUSH_DIR ?= /Users/themoretheless/Documents/Sources/rush
RUSH_ASM ?= $(RUSH_DIR)/build/rush
AOT_MAIN ?= $(RUSH_DIR)/build/obj/aot_main.o
LIBRUSH  ?= $(RUSH_DIR)/build/librush_asm.a

CC      := clang
LDFLAGS := -arch arm64

BUILD   := build
SRCS    := src/base.r src/model.r src/config.r src/defects.r src/parsers.r src/attrs.r src/containers.r src/engines.r src/bench.r src/otel.r src/hub.r src/reporters.r src/main.r

.PHONY: all test clean install-std

all: $(BUILD)/tests

$(BUILD)/airbug_rush.r: $(SRCS) Makefile
	@mkdir -p $(BUILD)
	cat $(SRCS) > $@.tmp
	@mv $@.tmp $@

$(BUILD)/airbug_rush.s: $(BUILD)/airbug_rush.r $(RUSH_ASM)
	$(RUSH_ASM) --io --status --check $<
	$(RUSH_ASM) --io --status --emit-asm $< > $@.tmp
	@mv $@.tmp $@

$(BUILD)/tests: $(BUILD)/airbug_rush.s $(AOT_MAIN) $(LIBRUSH)
	$(CC) $(LDFLAGS) -Wl,-dead_strip $^ -o $@

test: all
	$(RUSH_ASM) --io --check lib/airbug.r
	python3 -B tests/test_engines.py

install-std: all
	ln -sf $(CURDIR)/lib/airbug.r $(RUSH_DIR)/std/airbug.r
	rm -f $(RUSH_DIR)/build/airbug-rush
	cp $(BUILD)/tests $(RUSH_DIR)/build/tests

clean:
	rm -rf $(BUILD) .airbug
