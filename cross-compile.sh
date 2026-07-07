#!/bin/bash
# Cross-compile BMO-ai from x86_64 dev machine to Raspberry Pi 5 (aarch64)
set -euo pipefail

TARGET="aarch64-unknown-linux-gnu"
BINARY="target/${TARGET}/release/bmo-ai"
RPI_USER="${RPI_USER:-bmo}"
RPI_HOST="${RPI_HOST:-bmo-pi}"

echo "==> Building for ${TARGET}..."
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \
    cargo build --release --target "${TARGET}"

echo "==> Copying binary to ${RPI_USER}@${RPI_HOST}:~/bmo-ai/..."
scp "${BINARY}" "${RPI_USER}@${RPI_HOST}:~/bmo-ai/"

echo "Done."
