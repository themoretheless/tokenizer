CC      ?= clang
AR      ?= ar
UNAME_S := $(shell uname -s)
UNAME_M := $(shell uname -m)

CSTD    := -std=c23
WARN    := -Wall -Wextra -Werror -Wstrict-prototypes -Wmissing-prototypes
INC     := -Iinclude -Isrc

ifeq ($(UNAME_M),arm64)
  ISA_FLAGS := -mcpu=native
else ifeq ($(UNAME_M),aarch64)
  ISA_FLAGS := -mcpu=native
else
  ISA_FLAGS := -march=x86-64-v3 -mavx2 -mfma -mbmi2 -mpopcnt -mcrc32 -mlzcnt
endif

CFLAGS_BASE := $(CSTD) $(WARN) $(INC) $(ISA_FLAGS) -MMD -MP -D_DARWIN_C_SOURCE -D_POSIX_C_SOURCE=200809L
CFLAGS_OPT  := $(CFLAGS_BASE) -O3 -fno-math-errno
CFLAGS_ASAN := $(CFLAGS_BASE) -O1 -g -fsanitize=address,undefined -fno-omit-frame-pointer

LDFLAGS := -lm -lpthread

BUILD   := build
OBJ     := $(BUILD)/obj
OBJ_ASAN := $(BUILD)/obj-asan

LIB_SRCS := \
	src/isa.c \
	src/intern.c \
	src/simd_math.c \
	src/value.c \
	src/lexer.c \
	src/parser.c \
	src/bc_compile.c \
	src/vm.c \
	src/jit_analyze.c \
	src/jit_arm64.c \
	src/jit_x64.c \
	src/disasm_arm64.c \
	src/aot.c \
	src/runtime.c \
	src/engine.c

LIB_OBJS      := $(patsubst src/%.c,$(OBJ)/%.o,$(LIB_SRCS))
LIB_ASAN_OBJS := $(patsubst src/%.c,$(OBJ_ASAN)/%.o,$(LIB_SRCS))

.PHONY: all test test-asan bench check-x64 build-arm32 clean dirs

all: $(BUILD)/librush.a $(BUILD)/rush

dirs:
	@mkdir -p $(OBJ) $(OBJ_ASAN)

$(OBJ)/%.o: src/%.c | dirs
	$(CC) $(CFLAGS_OPT) -c $< -o $@

$(OBJ_ASAN)/%.o: src/%.c | dirs
	$(CC) $(CFLAGS_ASAN) -c $< -o $@

$(BUILD)/librush.a: $(LIB_OBJS)
	$(AR) rcs $@ $(LIB_OBJS)

$(BUILD)/rush: $(OBJ)/main.o $(BUILD)/librush.a
	$(CC) $(CFLAGS_OPT) $< $(BUILD)/librush.a $(LDFLAGS) -o $@

$(BUILD)/rush_test: $(OBJ)/test_main.o $(BUILD)/librush.a
	$(CC) $(CFLAGS_OPT) $< $(BUILD)/librush.a $(LDFLAGS) -o $@

$(OBJ)/test_main.o: tests/test_main.c | dirs
	$(CC) $(CFLAGS_OPT) -c $< -o $@

$(BUILD)/rush_test_asan: $(OBJ_ASAN)/test_main.o $(LIB_ASAN_OBJS)
	$(CC) $(CFLAGS_ASAN) $^ $(LDFLAGS) -o $@

$(OBJ_ASAN)/test_main.o: tests/test_main.c | dirs
	$(CC) $(CFLAGS_ASAN) -c $< -o $@

$(BUILD)/rush_bench: $(OBJ)/bench_main.o $(BUILD)/librush.a
	$(CC) $(CFLAGS_OPT) $< $(BUILD)/librush.a $(LDFLAGS) -o $@

$(OBJ)/bench_main.o: bench/bench_main.c | dirs
	$(CC) $(CFLAGS_OPT) -c $< -o $@

test: $(BUILD)/rush $(BUILD)/rush_test
	./$(BUILD)/rush_test

test-asan: $(BUILD)/rush_test_asan
	ASAN_OPTIONS=detect_leaks=0 ./$(BUILD)/rush_test_asan

bench: $(BUILD)/rush_bench $(BUILD)/rush
	RUSH_BENCH_CPU_TIME=1 ./$(BUILD)/rush_bench

check-x64:
	@for f in $(LIB_SRCS) src/main.c tests/test_main.c bench/bench_main.c; do \
		$(CC) $(CSTD) $(WARN) $(INC) -target x86_64-apple-darwin -march=x86-64-v3 -mavx2 -mfma -mbmi2 -mpopcnt -mcrc32 -mlzcnt -D_DARWIN_C_SOURCE -D_POSIX_C_SOURCE=200809L -O2 -fsyntax-only $$f || exit 1; \
	done
	@echo "x86-64-v3 (AVX2+FMA3+BMI2+POPCNT+CRC32+LZCNT) syntax & intrinsic check passed for all sources."

build-arm32:
	@mkdir -p $(BUILD)
	zig cc -target arm-linux-musleabihf -mcpu=cortex_a7 -static $(CSTD) $(WARN) $(INC) -D_POSIX_C_SOURCE=200809L -O2 -fno-math-errno $(LIB_SRCS) src/main.c $(LDFLAGS) -o $(BUILD)/rush-arm32

clean:
	rm -rf $(BUILD)

-include $(wildcard $(OBJ)/*.d $(OBJ_ASAN)/*.d)
