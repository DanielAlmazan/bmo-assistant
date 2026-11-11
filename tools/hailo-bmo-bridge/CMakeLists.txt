cmake_minimum_required(VERSION 3.14)
project(hailo_bmo_bridge CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

if(NOT CMAKE_BUILD_TYPE)
    set(CMAKE_BUILD_TYPE Release)
endif()

# Locate HailoRT. The Debian package installs headers under
# /usr/include and the shared library under
# /usr/lib/aarch64-linux-gnu. On x86 hosts (cross-compile) the
# caller is expected to pass CMAKE_PREFIX_PATH so Hailo's CMake
# config can be picked up.
find_path(HAILO_INCLUDE_DIR
    NAMES hailo/genai/llm/llm.hpp
    PATHS /usr/include
)
find_library(HAILORT_LIB
    NAMES hailort
    PATHS /usr/lib /usr/lib/aarch64-linux-gnu /usr/lib/x86_64-linux-gnu
)

if(NOT HAILO_INCLUDE_DIR OR NOT HAILORT_LIB)
    message(FATAL_ERROR
        "HailoRT not found. Headers: ${HAILO_INCLUDE_DIR}  Lib: ${HAILORT_LIB}")
endif()

include_directories(${HAILO_INCLUDE_DIR})

add_executable(hailo_bmo_bridge hailo_bmo_bridge.cpp)
target_link_libraries(hailo_bmo_bridge PRIVATE ${HAILORT_LIB} pthread)

# Strict warnings: this binary is the boundary between Rust and the
# Hailo C++ ABI, so anything subtle here shows up as flaky bot
# behaviour on the Telegram side. Errors are non-negotiable.
target_compile_options(hailo_bmo_bridge PRIVATE
    -Wall -Wextra -Wpedantic -Werror -Wshadow -Wnon-virtual-dtor)

# Install location: alongside the BMO binary in target/release/, so
# the Rust side can find it via a path resolved at runtime.
install(TARGETS hailo_bmo_bridge RUNTIME DESTINATION bin)