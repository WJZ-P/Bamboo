#!/bin/sh
# 组件插件宿主的全部检查。任何一步失败都以非零退出码结束。
# Every check of the component plugin host. Any failing step ends with a nonzero exit code.
#
# 需要：wasm32-wasip2 目标（`rustup target add wasm32-wasip2`）、python3 和 rustfmt。
# Requires the wasm32-wasip2 target (`rustup target add wasm32-wasip2`), python3 and rustfmt.
set -eu
cd "$(dirname "$0")"

GUEST="--target wasm32-wasip2 -p bamboo-wasm -p bamboo-wasm-examples --lib --examples"

step() {
    printf '\n== %s\n' "$*"
    "$@"
}

# 生成的 WIT、事件表和转换代码与冻结的契约一致。
# The generated WIT, event table and conversions match the frozen contract.
step python3 wit/generate.py --check
step cargo fmt --all -- --check
# 宿主目标：宿主、SDK 的宿主侧单元测试和端到端测试。
# Host target: the host, the SDK's host-side unit tests and the end-to-end tests.
step cargo clippy --workspace --all-targets --locked -- -D warnings
# guest 目标：SDK 和全部示例、测试用 guest。
# Guest target: the SDK with every example and fixture guest.
# shellcheck disable=SC2086
step cargo clippy $GUEST --locked -- -D warnings
# shellcheck disable=SC2086
step cargo build --release $GUEST --locked
step cargo build --release -p bamboo-wasm-host --locked
# 端到端测试自己会构建发行版的宿主库和 guest；一次只开一个测试世界。
# The end-to-end tests build the release host library and guests themselves and open one
# test world at a time.
step cargo test --workspace --locked

printf '\nwasm-host: every check passed\n'
