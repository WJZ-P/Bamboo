#!/bin/sh
# 构建 C 示例 chat_filter.wasm。
# Build the C example chat_filter.wasm.
#
# 需要 / Requires:
#   - wit-bindgen 命令行 0.64.x：`cargo install wit-bindgen-cli --version 0.64.1 --locked`
#   - wasi-sdk 25 或更新，环境变量 WASI_SDK_PATH 指向它
#     wasi-sdk 25 or newer with WASI_SDK_PATH pointing at it
set -eu
cd "$(dirname "$0")"
: "${WASI_SDK_PATH:?set WASI_SDK_PATH to a wasi-sdk installation}"

out=../../target/c-example
mkdir -p "$out"
wit-bindgen c ../../wit/1.3.0 --world plugin --out-dir "$out"
python3 stubs.py "$out/plugin.h" "$out/stubs.c"
"$WASI_SDK_PATH/bin/clang" --target=wasm32-wasip2 -mexec-model=reactor -O2 -Wall \
    -I "$out" -o "$out/chat_filter.wasm" \
    chat_filter.c "$out/stubs.c" "$out/plugin.c" "$out/plugin_component_type.o"
echo "$out/chat_filter.wasm"
