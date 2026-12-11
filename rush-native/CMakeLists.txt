cmake_minimum_required(VERSION 3.20)
project(rush_native C)

set(CMAKE_C_STANDARD 23)
set(CMAKE_C_STANDARD_REQUIRED ON)
set(CMAKE_C_EXTENSIONS OFF)

if(CMAKE_SYSTEM_PROCESSOR MATCHES "arm64|aarch64")
  add_compile_options(-mcpu=native)
else()
  add_compile_options(-march=x86-64-v3 -mavx2 -mfma -mbmi2 -mpopcnt -mcrc32 -mlzcnt)
endif()

add_compile_options(-O3 -Wall -Wextra -Werror -fno-math-errno)
add_compile_definitions(_DARWIN_C_SOURCE _POSIX_C_SOURCE=200809L)

set(RUSH_LIB_SRCS
  src/isa.c
  src/intern.c
  src/simd_math.c
  src/value.c
  src/lexer.c
  src/parser.c
  src/bc_compile.c
  src/vm.c
  src/jit_analyze.c
  src/jit_arm64.c
  src/jit_x64.c
  src/disasm_arm64.c
  src/aot.c
  src/runtime.c
  src/engine.c
)

add_library(rush STATIC ${RUSH_LIB_SRCS})
target_include_directories(rush PUBLIC include PRIVATE src)
target_link_libraries(rush PUBLIC m pthread)

add_executable(rush_cli src/main.c)
set_target_properties(rush_cli PROPERTIES OUTPUT_NAME rush)
target_link_libraries(rush_cli PRIVATE rush)

add_executable(rush_test tests/test_main.c)
target_link_libraries(rush_test PRIVATE rush)

add_executable(rush_bench bench/bench_main.c)
target_link_libraries(rush_bench PRIVATE rush)
