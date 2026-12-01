#!/bin/bash
# D0 真实刻负载基准：在真实的 tick 负载（红石机器 + 生物 + 飞行假玩家持续生成）下量
# 区块生成吞吐和刻延迟，`tick`（现状）与 `thread`（Director 线程）交替对比。
#
# 用法：run-genload.sh <结果目录> <场景名>
#   环境变量：
#     MODES（缺省 "tick thread"）   同一轮里各档紧挨着跑，逐轮换先后 A-B / B-A / A-B
#     ROUNDS（缺省 3）             轮数，取中位数
#     CHUNK_THREADS（缺省 8）       serve --chunk-worker-threads
#     PORT（缺省 26111）            本队员专用端口
#     ISLANDS（缺省 0）             主表单岛（BAMBOO_ISLANDS=0）；给 "default" 时不设该变量，用服务端缺省
#                                   （多岛 + 混合驱动）作确认
#     PROFILE_SECS（缺省 10）      剖析报告周期
#     DURATION / RAMP / PATTERN / LAYOUT   覆盖场景时长 / 放人 / 移动方式（校准用）
#     SKIP_BUILD（缺省 0）          1 = 不重新构建 release
#     SERVER_DEFAULTS（缺省 0）     1 = serve 加 --server-defaults（bamboo.toml 的性能缺省），
#                                   0 = 嵌入用法的精确配置（和以前的基线可比）
#
# 服务端和假玩家都用 > log 2>&1 & 后台静默启动，按自己记录的 PID 停掉。
# 每个 (场景, 轮, 档) 全新起一个进程。测量经 node heavy.js 取重任务锁（由调用方包）。
set -u

TREE=$(cd "$(dirname "$0")/../.." && pwd)
BIN="$TREE/target/release/bamboo-loadtest"
SAMPLE="$TREE/tools/mc-bamboo-loadtest/sample-load.js"
SUMMARIZE="$TREE/tools/mc-bamboo-loadtest/summarize-genload.js"

PORT=${PORT:-26111}
ROUNDS=${ROUNDS:-3}
CHUNK_THREADS=${CHUNK_THREADS:-8}
MODES=${MODES:-"tick thread"}
PROFILE_SECS=${PROFILE_SECS:-10}
RAMP=${RAMP:-5}
DURATION=${DURATION:-}
PATTERN=${PATTERN:-}
LAYOUT=${LAYOUT:-}
ISLANDS=${ISLANDS:-0}
SKIP_BUILD=${SKIP_BUILD:-0}
SERVER_DEFAULTS=${SERVER_DEFAULTS:-0}
SERVE_EXTRA=()
[ "$SERVER_DEFAULTS" = "1" ] && SERVE_EXTRA=(--server-defaults)

OUT=$1
SCENE=$2
mkdir -p "$OUT" || exit 1
OUT=$(cd "$OUT" && pwd)

if [ "$SKIP_BUILD" != "1" ]; then
    echo "building bamboo-loadtest --release in $TREE"
    (cd "$TREE" && CARGO_PROFILE_RELEASE_DEBUG=0 cargo build --release -p mc-bamboo-loadtest) || exit 1
fi

SERVER=""; CLIENT=""; WATCHDOG=""
stop_own() {
    [ -z "$WATCHDOG" ] || { kill "$WATCHDOG" 2>/dev/null || true; }
    [ -z "$CLIENT" ] || { kill "$CLIENT" 2>/dev/null || true; wait "$CLIENT" 2>/dev/null || true; }
    [ -z "$SERVER" ] || { kill "$SERVER" 2>/dev/null || true; wait "$SERVER" 2>/dev/null || true; }
    SERVER=""; CLIENT=""; WATCHDOG=""
}
trap 'stop_own; exit 130' INT
trap 'stop_own; exit 143' TERM

sample() { node "$SAMPLE" "$1" >> "$OUT/load.log" 2>&1; }

spec=$("$BIN" describe "$SCENE") || { echo "unknown scenario: $SCENE" >&2; exit 1; }
read -r bots pattern layout seconds <<< "$spec"
[ -n "$DURATION" ] && seconds=$DURATION
[ -n "$PATTERN" ] && pattern=$PATTERN
[ -n "$LAYOUT" ] && layout=$LAYOUT

run_one() {
    local mode=$1 round=$2
    local dir="$OUT/$SCENE/round-$round/$mode"
    mkdir -p "$dir"
    echo "=== $SCENE round $round mode $mode: $bots bots $pattern/$layout ${seconds}s, threads=$CHUNK_THREADS, islands=$ISLANDS ==="
    (
        cd "$dir" || exit 1
        export BAMBOO_PROFILE="$PROFILE_SECS"
        if [ "$ISLANDS" != "default" ]; then export BAMBOO_ISLANDS="$ISLANDS"; fi
        exec "$BIN" serve --addr "127.0.0.1:$PORT" --max-players 500 --view-distance 8 \
            --scenario "$SCENE" --chunk-worker-threads "$CHUNK_THREADS" \
            --director-mode "$mode" ${SERVE_EXTRA[@]+"${SERVE_EXTRA[@]}"} > server.log 2>&1
    ) &
    SERVER=$!
    local ready=0
    for _ in $(seq 1 150); do
        if grep -q "loadtest server is listening" "$dir/server.log" 2>/dev/null; then ready=1; break; fi
        if ! kill -0 "$SERVER" 2>/dev/null; then
            echo "server exited before it was ready:" >&2; tail -20 "$dir/server.log" >&2; stop_own; return 1
        fi
        sleep 0.2
    done
    if [ "$ready" -ne 1 ]; then echo "server did not become ready" >&2; stop_own; return 1; fi
    # 等场景搭好：21×21 真实地形区块全部交付、平台 / 机器 / 生物放好。
    local staged=0
    for _ in $(seq 1 600); do
        if grep -q "bench scenario ready" "$dir/server.log" 2>/dev/null; then staged=1; break; fi
        if ! kill -0 "$SERVER" 2>/dev/null; then
            echo "server exited before the scenario was built:" >&2; tail -20 "$dir/server.log" >&2; stop_own; return 1
        fi
        sleep 0.5
    done
    if [ "$staged" -ne 1 ]; then echo "scenario did not become ready in 300s" >&2; stop_own; return 1; fi

    # 假玩家也后台静默启动，按 PID 收；watchdog 防止意外挂住。
    "$BIN" --addr "127.0.0.1:$PORT" --bots "$bots" --pattern "$pattern" \
        --layout "$layout" --duration "$seconds" --ramp "$RAMP" \
        --json "$dir/client.json" > "$dir/client.log" 2>&1 &
    CLIENT=$!
    ( sleep "$(( ${seconds%.*} + 90 ))"; kill "$CLIENT" 2>/dev/null ) > /dev/null 2>&1 &
    WATCHDOG=$!
    wait "$CLIENT"; local client_status=$?
    kill "$WATCHDOG" 2>/dev/null || true; wait "$WATCHDOG" 2>/dev/null || true
    WATCHDOG=""
    CLIENT=""
    if [ "$client_status" -ne 0 ]; then
        echo "loadtest client exited $client_status:" >&2; tail -20 "$dir/client.log" >&2
    fi
    sleep 2
    stop_own
    return "$client_status"
}

# 逐轮换先后：奇数轮用 MODES 原序，偶数轮反序（A-B / B-A / A-B）。
read -r -a modes <<< "$MODES"
sample "start"
failed=0
for round in $(seq 1 "$ROUNDS"); do
    order=("${modes[@]}")
    if [ $(( round % 2 )) -eq 0 ]; then
        order=()
        for (( i=${#modes[@]}-1; i>=0; i-- )); do order+=("${modes[i]}"); done
    fi
    for mode in "${order[@]}"; do
        if ! run_one "$mode" "$round"; then failed=1; break 2; fi
    done
    sample "round-$round-end"
done
sample "end"

echo "=== summary ==="
node "$SUMMARIZE" "$OUT" > "$OUT/genload-summary.md" 2> "$OUT/summary.err" || {
    echo "summarizer failed:" >&2; cat "$OUT/summary.err" >&2; failed=1;
}
cat "$OUT/genload-summary.md"
echo "raw results: $OUT"
exit "$failed"
