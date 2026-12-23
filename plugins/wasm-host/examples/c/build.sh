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
# 自己的世界放在外面，契约放进 deps。 / Your own world on top, the contract below it in deps.
rm -rf "$out/wit"
mkdir -p "$out/wit/deps/bamboo-plugin"
cp chat_filter.wit "$out/wit/"
cp ../../wit/1.4.0/plugin.wit "$out/wit/deps/bamboo-plugin/"
wit-bindgen c "$out/wit" --world chat-filter --out-dir "$out"
"$WASI_SDK_PATH/bin/clang" --target=wasm32-wasip2 -mexec-model=reactor -O2 -Wall \
    -I "$out" -o "$out/chat_filter.wasm" \
    chat_filter.c "$out/chat_filter.c" "$out/chat_filter_component_type.o"
echo "$out/chat_filter.wasm"
