#!/bin/bash
# Runs INSIDE the rust:*-slim-bookworm container started by deploy/cross/build.sh.
# Installs the arm64 cross toolchain and sysroot packages, then runs
# `cargo build --release --target <triple> "$@"` in /src.
set -euo pipefail

target="${BMO_TARGET:-aarch64-unknown-linux-gnu}"

if [[ "${target}" == wasm32-unknown-unknown ]]; then
    rustup target add wasm32-unknown-unknown >/dev/null
    cd /src
    exec cargo build --release --target wasm32-unknown-unknown "$@"
fi

dpkg --add-architecture arm64
apt-get update -qq
DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends \
  gcc-aarch64-linux-gnu g++-aarch64-linux-gnu libc6-dev-arm64-cross \
  pkg-config cmake make clang libclang-dev git \
  libssl-dev:arm64 libasound2-dev:arm64 libusb-1.0-0-dev:arm64 libudev-dev:arm64 \
  libgstreamer1.0-dev:arm64 libgstreamer-plugins-base1.0-dev:arm64 >/dev/null
rustup target add "${target}" >/dev/null

export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc
export CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc
export CXX_aarch64_unknown_linux_gnu=aarch64-linux-gnu-g++
export PKG_CONFIG_ALLOW_CROSS=1
export PKG_CONFIG_PATH=/usr/lib/aarch64-linux-gnu/pkgconfig
export PKG_CONFIG_LIBDIR=/usr/lib/aarch64-linux-gnu/pkgconfig:/usr/share/pkgconfig
export BINDGEN_EXTRA_CLANG_ARGS="--target=aarch64-linux-gnu -I/usr/aarch64-linux-gnu/include"

# whisper.cpp / llama.cpp (ggml): no host-CPU detection, tuned for the Pi 5's Cortex-A76.
toolchain=/tmp/aarch64.cmake
cat > "${toolchain}" <<'TC'
set(CMAKE_SYSTEM_NAME Linux)
set(CMAKE_SYSTEM_PROCESSOR aarch64)
set(CMAKE_C_COMPILER aarch64-linux-gnu-gcc)
set(CMAKE_CXX_COMPILER aarch64-linux-gnu-g++)
set(GGML_NATIVE OFF CACHE BOOL "" FORCE)
set(GGML_CPU_ARM_ARCH "armv8.2-a+dotprod+fp16" CACHE STRING "" FORCE)
TC
export CMAKE_TOOLCHAIN_FILE_aarch64_unknown_linux_gnu="${toolchain}"
export CFLAGS_aarch64_unknown_linux_gnu="-mcpu=cortex-a76"
export CXXFLAGS_aarch64_unknown_linux_gnu="-mcpu=cortex-a76"

cd /src
exec cargo build --release --target "${target}" "$@"
