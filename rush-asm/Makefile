CC      := clang
ASFLAGS := -arch arm64 -mcpu=native -Isrc -MMD -MP
LDFLAGS := -arch arm64 -lSystem

BUILD   := build
OBJ     := $(BUILD)/obj

LIB_SRCS := \
	src/io.S \
	src/simd.S \
	src/runtime.S \
	src/lexer.S \
	src/jit_compiler.S

LIB_OBJS := $(patsubst src/%.S,$(OBJ)/%.o,$(LIB_SRCS))

.PHONY: all test bench clean dirs

all: $(BUILD)/rush-asm

dirs:
	@mkdir -p $(OBJ)

$(OBJ)/%.o: src/%.S | dirs
	$(CC) $(ASFLAGS) -c $< -o $@

$(OBJ)/main.o: src/main.S | dirs
	$(CC) $(ASFLAGS) -c $< -o $@

$(OBJ)/test_main.o: tests/test_main.S | dirs
	$(CC) $(ASFLAGS) -c $< -o $@

$(OBJ)/bench_main.o: bench/bench_main.S | dirs
	$(CC) $(ASFLAGS) -c $< -o $@

$(BUILD)/rush-asm: $(OBJ)/main.o $(LIB_OBJS)
	$(CC) $(LDFLAGS) $^ -o $@

$(BUILD)/rush-asm-test: $(OBJ)/test_main.o $(LIB_OBJS)
	$(CC) $(LDFLAGS) $^ -o $@

$(BUILD)/rush-asm-bench: $(OBJ)/bench_main.o $(LIB_OBJS)
	$(CC) $(LDFLAGS) $^ -o $@

test: $(BUILD)/rush-asm $(BUILD)/rush-asm-test
	./$(BUILD)/rush-asm-test

bench: $(BUILD)/rush-asm $(BUILD)/rush-asm-bench
	./$(BUILD)/rush-asm-bench

clean:
	rm -rf $(BUILD)

-include $(wildcard $(OBJ)/*.d)
