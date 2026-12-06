#!/usr/bin/env bash
# 跑图校验：按玩家报告的配置起一个新世界的 Bamboo，让 java/ExploreVerifier.java（无头的原版
# 26.3 客户端）飞着跑图，用官方代码检查收到的每个包，同时记服务端每刻的耗时。
#
# 用法 / usage:
#   tools/mc-bamboo-vanilla/explore.sh <端口> <种子> [秒数] [格每秒] [路线] [飞法]
#     秒数     缺省 300
#     格每秒   缺省 21.6（创造疾跑飞行）；鞘翅加烟花用 30–60
#     路线     straight | turns | backforth | mixed，缺省 straight
#     飞法     creative | elytra，缺省 creative
#   例：tools/mc-bamboo-vanilla/explore.sh 36150 42 300 21.6 straight creative
#       tools/mc-bamboo-vanilla/explore.sh 36150 7777777 300 45 backforth elytra
#
# 世界是新的：服务端目录建在 target/ 下的临时目录里，跑完连同世界一起删掉（KEEP 非空时保留）。
# 配置照玩家：view-distance=8、server-ip=127.0.0.1、bamboo.toml 里 redstone_cache = true、
# entity_threads = 8，其余缺省。服务端开 BAMBOO_PROFILE=10，每 10 秒打一次刻耗时报告。
#
# 结果：客户端日志和服务端日志留在 target/explore-logs/<端口>-<种子>-*.log；最后打印
# ERROR（原版客户端会崩溃 / 断线的问题）个数、WARN 汇总、每 10 秒的刻耗时最大值和超过
# 50 ms 的刻数。退出码 0 表示没有 ERROR。
#
# 环境变量 / environment:
#   BIN          bamboo 可执行文件，缺省 target/release/bamboo（先 cargo build --release --bin bamboo）
#   JAVA         java 可执行文件，缺省 $JAVA_HOME/bin/java 或 PATH 里的 java
#   KEEP         非空时保留临时服务端目录
#   VIEW_DISTANCE  缺省 8
#
# Exploration check: start Bamboo on a fresh world with the configuration from the player
# report, fly java/ExploreVerifier.java (a headless vanilla 26.3 client) across new
# terrain, check every packet with official code and record the server tick times.
# The server directory lives in a temporary directory under target/ and is removed with
# its world afterwards unless KEEP is set. Logs go to target/explore-logs/. Exit code 0
# means no ERRORs (problems that would crash or disconnect a vanilla client).
set -uo pipefail

usage() {
    sed -n '2,32p' "$0" | sed 's/^# \{0,1\}//'
    exit 2
}

[ $# -ge 2 ] || usage
PORT=$1
SEED=$2
SECONDS_TO_RUN=${3:-300}
SPEED=${4:-21.6}
ROUTE=${5:-straight}
MODE=${6:-creative}
VIEW_DISTANCE=${VIEW_DISTANCE:-8}
PLAYER=Explorer
# `UUIDUtil.createOfflinePlayerUUID("Explorer")`。
PLAYER_UUID=26a5de93-8ad9-35a3-b58a-2760d78971e3

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
BIN=${BIN:-"$ROOT/target/release/bamboo"}
JAVA=${JAVA:-"${JAVA_HOME:+$JAVA_HOME/bin/java}"}
JAVA=${JAVA:-java}
VANILLA="$ROOT/target/vanilla"

if [ ! -x "$BIN" ]; then
    echo "缺少 $BIN，先跑 cargo build --release --bin bamboo" >&2
    exit 1
fi
if [ ! -d "$VANILLA/libraries" ]; then
    echo "缺少 $VANILLA，先跑 cargo run -p mc-bamboo-vanilla -- generate <server.jar>" >&2
    exit 1
fi

LOGS="$ROOT/target/explore-logs"
mkdir -p "$LOGS"
NAME="$PORT-$SEED-$ROUTE-$MODE-$SPEED"
SERVER_LOG="$LOGS/$NAME-server.log"
CLIENT_LOG="$LOGS/$NAME-client.log"
DIR=$(mktemp -d "$ROOT/target/explore.XXXXXX")

SERVER_PID=""
cleanup() {
    if [ -n "$SERVER_PID" ] && kill -0 "$SERVER_PID" 2>/dev/null; then
        kill -9 "$SERVER_PID" 2>/dev/null
        wait "$SERVER_PID" 2>/dev/null
    fi
    if [ -z "${KEEP:-}" ]; then
        rm -rf "$DIR"
    else
        echo "保留服务端目录 $DIR"
    fi
}
trap cleanup EXIT

cat > "$DIR/ops.json" <<JSON
[{"uuid":"$PLAYER_UUID","name":"$PLAYER","level":4,"bypassesPlayerLimit":false}]
JSON
cat > "$DIR/server.properties" <<PROPS
online-mode=false
server-ip=127.0.0.1
server-port=$PORT
view-distance=$VIEW_DISTANCE
level-seed=$SEED
PROPS
cat > "$DIR/bamboo.toml" <<'TOML'
redstone_cache = true
entity_threads = 8
TOML

BAMBOO_PROFILE=10 "$BIN" --server-dir "$DIR" "127.0.0.1:$PORT" < /dev/null > "$SERVER_LOG" 2>&1 &
SERVER_PID=$!

listening=""
for _ in $(seq 1 600); do
    if grep -q "Bamboo is listening" "$SERVER_LOG" 2>/dev/null; then
        listening=1
        break
    fi
    if ! kill -0 "$SERVER_PID" 2>/dev/null; then
        break
    fi
    sleep 0.1
done
if [ -z "$listening" ]; then
    echo "服务端没起来：" >&2
    tail -20 "$SERVER_LOG" >&2
    exit 1
fi

CLASSPATH=$(find "$VANILLA/libraries" "$VANILLA/versions" -name '*.jar' | tr '\n' ':')
(cd "$VANILLA" && "$JAVA" -Xmx2g -cp "$CLASSPATH" "$ROOT/tools/mc-bamboo-vanilla/java/ExploreVerifier.java" \
    127.0.0.1 "$PORT" "$SECONDS_TO_RUN" "$SPEED" "$ROUTE" "$MODE" "$PLAYER" "$VIEW_DISTANCE") \
    > "$CLIENT_LOG" 2>&1
CLIENT_STATUS=$?

kill -INT "$SERVER_PID" 2>/dev/null
for _ in $(seq 1 100); do
    kill -0 "$SERVER_PID" 2>/dev/null || break
    sleep 0.1
done

echo "=== explore seed=$SEED route=$ROUTE mode=$MODE speed=$SPEED b/s ${SECONDS_TO_RUN}s (client exit $CLIENT_STATUS) ==="
grep -E "^(Elapsed|Chunks|Entities|Frames|Anomalies):|Biomes seen|Warnings summary|TOTAL ERRORS" "$CLIENT_LOG" \
    | sed 's/^.*\[STDOUT\]: //'
grep -E "ERROR #" "$CLIENT_LOG" | sed 's/^.*\[STDOUT\]: //' | head -20
# 刻耗时：BAMBOO_PROFILE 每 10 秒一段，取 tick_total 的最大值和超过 50 ms 的刻数。
# Tick times: one BAMBOO_PROFILE report per 10 s; the tick_total maximum and the count over 50 ms.
awk '
    /tick profile:/ { window += 1 }
    /^ *tick_total / {
        for (i = 1; i <= NF; i++) if ($i ~ /^max=/) { split($i, kv, "="); max = kv[2] + 0 }
        if ($0 ~ /max=/) {
            for (i = 1; i <= NF; i++) if ($i ~ /^max=$/) max = $(i + 1) + 0
        }
        maxes[window] = max
        if (max > worst) { worst = max; worst_window = window }
    }
    /^ *ticks_over_50ms / {
        for (i = 1; i <= NF; i++) if ($i ~ /^total=/) { split($i, kv, "="); over[window] = kv[2] + 0; total_over += kv[2] }
    }
    END {
        printf "tick profile: %d windows of 10 s, worst tick %.1f ms (window %d, ~%d s in), %d ticks over 50 ms\n",
            window, worst, worst_window, worst_window * 10, total_over
        for (w = 1; w <= window; w++) if (over[w] > 0) printf "  window %d (~%d s): %d ticks over 50 ms, max %.1f ms\n", w, w * 10, over[w], maxes[w]
    }
' "$SERVER_LOG"
echo "Can't keep up: $(grep -c "Can't keep up" "$SERVER_LOG")"
grep -E "panic|ERROR" "$SERVER_LOG" | head -5
echo "logs: $CLIENT_LOG $SERVER_LOG"
exit "$CLIENT_STATUS"
