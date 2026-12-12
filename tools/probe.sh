#!/usr/bin/env bash
# 用法 / usage:
#   tools/probe.sh <工作树或仓库目录> <端口>
#   tools/probe.sh <工作树或仓库目录> <端口> --loaded
#
# 在临时目录里放 probe 需要的 ops.json 和离线的 server.properties，起这棵树编出来的
# bamboo，跑官方 probe，打印结果。路径全部从脚本位置和参数推出来；Java 从 JAVA_HOME
# 或 PATH 里找，不写死本机路径。
#
# 关服（二选一里的「客户端 /stop」）：Probe.java 收尾时让管理员 Kitten 执行 /stop
# （BAMBOO_PROBE_STOP=1），服务端走关服流程自己退出并存盘；脚本等它自己退出
# （最多 60 秒），把「正常退出」作为一项检查。退出后检查 level.dat / 玩家数据 /
# 区域文件都在，再用 `mc-bamboo-vanilla world-dir` 让官方代码读一遍世界目录。
# 只有服务端没自己退出时才 kill -9，并把这次探针判为失败，不再等 30 秒的信号。
# Bamboo 也实现了官方的控制台线程：stdin 上写 `stop` 同样会正常关服（有单元测试），
# 但这台 Windows 上后台起的原生进程没有可用的 stdin，所以脚本选了更可靠的客户端
# /stop；有真实控制台/管道时直接往 stdin 写 stop 也能关服。
#
# Shutdown (client /stop, one of the two supported ways): at the end of the official
# probe the operator Kitten runs /stop (BAMBOO_PROBE_STOP=1); the server shuts down and
# saves on its own. The script waits for a natural exit (up to 60s) and treats it as a
# check, then verifies level.dat / player data / region files and lets the official
# `world-dir` codecs read the world. Only kill -9 when the server did not exit on its
# own, and fail the probe in that case; no more 30-second wait for a signal that never
# arrives. Bamboo also implements the official console thread: `stop` on stdin shuts
# down just as well (unit-tested), but a background native process on this Windows box
# has no usable stdin, so the script picks the reliable client /stop. With a real
# console or pipe, writing `stop` to stdin also works.
#
# --loaded 模式：先建档再重启，跑两遍完整 probe，共用同一个临时目录。
#   1) 用 `mc-bamboo-vanilla seed-world` 在 world/ 里写出官方格式的超平坦区块
#      （只有 region/，其它状态全是默认值），这就是「有存档的世界」。
#   2) 第一遍 probe 建档：/stop 正常关服后玩家存档、level.dat、data/ 和
#      探针改过的区块都会落盘；脚本随后检查世界目录并跑官方 world-dir。
#   3) 第二遍之前把玩家存档、level.dat、data/ 等运行时状态清掉，并用第 1 步
#      那份干净的 region/ 覆盖回去，重启后再跑一遍 probe，同样正常关服、检查存档。
#      两遍都是「盘上已有区块、全部走异步读」，区块到达顺序的判据
#      （`nearest chunk comes first`、`first batch is the three by three ...`、
#      `chunk center is the spawn chunk`）会单独打印。
#
# 为什么第 3 步要恢复干净区块、只保留「盘上有 .mca」这个事实：官方 probe 的
# 全部断言是按全新世界校准的（出生点、正午、创造模式、每格方块、物品栏）。
# 第一遍会改时间、改 random_tick_speed、放方块、走动并留下玩家位置，直接拿它
# 重启会把这些无关差异算进来，看不出区块顺序有没有回归。把变量全部复位后，
# 只剩「区块在盘上」这一项差异，两遍都应该 719/719。崩溃测试
# tools/crash-test.sh 覆盖的是「带真实改动的世界重启后官方客户端能登录」。
#
# Run the official probe against a bamboo built from the given tree. --loaded
# seeds pristine on-disk chunks, runs a baseline, then restarts on the same
# directory with the runtime state reset and runs again. The chunk-arrival-order
# checks are printed separately. The probe is calibrated for a fresh world, so
# the loaded run keeps the world content pristine and only the "chunks already
# exist on disk" variable differs. Java comes from JAVA_HOME or PATH; no absolute
# local paths.
#
# 环境变量 / environment:
#   JAVA        java 可执行文件（默认 $JAVA_HOME/bin/java 或 PATH 里的 java）
#   KEEP        非空时保留临时目录（含各次的 server.log / probe.log）
#   PORT2       --loaded 第二遍的端口（默认 <端口>+1）
#   PROBE_PLUGIN_WARP=1  装载 warp 示例并核对客户端命令树
#   SEED_RADIUS seed-world 的半径（默认 8，覆盖视距 8 的跟踪范围）
#   PROBE_ISLAND_THREADS  岛的 tick 线程数（默认 0 = 精确模式）；default = 用服务端缺省
#   PROBE_ISLANDS         多岛：默认 0（精确模式），1 打开；default = 用服务端缺省
#   PROBE_CONFIG          exact = 在 bamboo.toml 里把性能优先的生物 / 实体项显式写成官方的值；
#                         default = 不写 bamboo.toml，用服务端缺省（性能优先）。没给时跟着上面
#                         两项：两项都不是 default 就是 exact，否则 default

set -u

usage() {
    sed -n '2,60p' "$0" | sed 's/^# \{0,1\}//'
    exit 2
}

[ $# -ge 2 ] || usage
TREE=$(cd "$1" && pwd) || exit 1
PORT=$2
MODE=${3:-}
[ "$MODE" = "" ] || [ "$MODE" = "--loaded" ] || usage
PORT2=${PORT2:-$((PORT + 1))}
SEED_RADIUS=${SEED_RADIUS:-8}

ROOT=$(cd "$(dirname "$0")/.." && pwd)
if [ -n "${JAVA:-}" ]; then
    :
elif [ -n "${JAVA_HOME:-}" ] && [ -x "$JAVA_HOME/bin/java" ]; then
    JAVA="$JAVA_HOME/bin/java"
else
    JAVA=java
fi
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_PROFILE_DEV_DEBUG="${CARGO_PROFILE_DEV_DEBUG:-line-tables-only}" CARGO_PROFILE_TEST_DEBUG="${CARGO_PROFILE_TEST_DEBUG:-line-tables-only}"
# Probe.java 收尾时执行 /stop；崩溃测试不设这个变量，要留一个还在跑的服务端给 kill -9。
# Probe.java runs /stop at wrap-up; the crash test leaves this unset so kill -9
# still hits a running server.
export BAMBOO_PROBE_STOP=1
export BAMBOO_PROBE_REQUIRED_PACK=1
# 探针按精确模式校准：缺省显式选齐步（island_threads = 0），不靠缺省值（岛的实施计划
# 第 9 节第 7 条）；多岛也显式关掉（BAMBOO_ISLANDS=0）。PROBE_ISLAND_THREADS=<n>
# 换成别的线程数；PROBE_ISLANDS=1 打开多岛；=default 不设，走服务端的缺省配置，
# 用来验「缺省配置下探针也全过」。
# The probe is calibrated for exact mode: lockstep (island_threads = 0) and one
# island (islands = false) are chosen explicitly, not by default (island plan,
# section 9, item 7). PROBE_ISLAND_THREADS=<n> picks another thread count;
# PROBE_ISLANDS=1 turns multi-island mode on; =default leaves either unset so
# the server runs its default configuration.
PROBE_ISLAND_THREADS=${PROBE_ISLAND_THREADS:-0}
if [ "$PROBE_ISLAND_THREADS" = "default" ]; then
    unset BAMBOO_ISLAND_THREADS
else
    export BAMBOO_ISLAND_THREADS="$PROBE_ISLAND_THREADS"
fi
PROBE_ISLANDS=${PROBE_ISLANDS:-0}
if [ "$PROBE_ISLANDS" = "default" ]; then
    unset BAMBOO_ISLANDS
else
    export BAMBOO_ISLANDS="$PROBE_ISLANDS"
fi

# bamboo.toml 的缺省是性能优先（实体并行、推挤上限、降频 / 休眠、寻路阶段、村民降频），
# 探针却是按官方逐位一致校准的：精确那一遍把这几项显式写成官方的值，不靠缺省值；
# 缺省配置那一遍不写 bamboo.toml，验「新缺省下探针也全过」。
# bamboo.toml defaults to performance (entity threads, push cap, throttle and
# sleep tiers, the pathfinding phase, villager throttling) while the probe is
# calibrated bit for bit against vanilla: the exact run pins those keys to the
# vanilla values explicitly; the default run writes no bamboo.toml.
PROBE_CONFIG=${PROBE_CONFIG:-}
if [ -z "$PROBE_CONFIG" ]; then
    if [ "$PROBE_ISLAND_THREADS" = "default" ] || [ "$PROBE_ISLANDS" = "default" ]; then
        PROBE_CONFIG=default
    else
        PROBE_CONFIG=exact
    fi
fi

mkdir -p "$TREE/target" || exit 1
TMP=$(mktemp -d "$TREE/target/bamboo-probe.XXXXXX") || exit 1
WORLD="$TMP/world"
REGION="$WORLD/dimensions/minecraft/overworld/region"
PRISTINE="$TMP/pristine-region"
cat > "$TMP/ops.json" <<'JSON'
[{"uuid":"db80816f-ce8f-3340-b6e5-6defcb8c28ef","name":"Kitten","level":4,"bypassesPlayerLimit":false},{"uuid":"01bd0752-b5a4-34ce-9f9e-97b135904fcb","name":"Mochi","level":4,"bypassesPlayerLimit":false},{"uuid":"fc9b2232-d709-326b-b086-3b57b7ed6a68","name":"Latecomer","level":4,"bypassesPlayerLimit":false}]
JSON
# 读配置文件的 bamboo 会读这个目录里的 server.properties。这里写的值和
# ServerConfig::default() 一致（离线、视距 8、Bamboo 的 motd）；probe 的检查按这些值写。
# 探针是按超平坦校准的，而新世界默认已经是 normal，所以必须显式切回 flat 并固定种子：
# level-type=minecraft:flat、level-seed=0，否则客户端收到的是噪声地形、断言会失败。
# The probe is calibrated for superflat while a new world now defaults to
# normal, so pin flat + a fixed seed here or the client gets noise terrain.
# 探针也是按创造模式校准的，而 `gamemode` 的官方缺省是生存，所以显式写 creative。
# The probe is also calibrated for creative mode while the official `gamemode`
# default is survival, so pin creative here.
# 出生点保护的官方缺省半径是 16。旁观者那一段用的「Spectator」不在 ops.json 里，原版
# `DedicatedServer.isUnderSpawnProtection` 会挡住它在出生点右键工作台（只发
# `build.spawn_protection`），探针是按没有出生点保护校准的，所以写 0。
# Spawn protection defaults to a radius of 16. The spectator section's "Spectator" is not in
# ops.json, so vanilla `DedicatedServer.isUnderSpawnProtection` would refuse its right click
# on the crafting table at spawn (only `build.spawn_protection`). The probe is calibrated
# without spawn protection, so pin 0.
mkdir "$TMP/codeofconduct" || exit 1
printf 'Play fair.\nRespect others.\n' > "$TMP/codeofconduct/en_us.txt"
export BAMBOO_PROBE_PROPERTIES="$TMP/server.properties"
# 管理监听只绑定本机，避开两次游戏监听。 / Keep management on loopback and off both game ports.
MANAGEMENT_PORT=$((PORT + 2))
if [ "$MANAGEMENT_PORT" -gt 65535 ]; then MANAGEMENT_PORT=$((PORT - 2)); fi
cat > "$TMP/server.properties" <<PROPS
enable-code-of-conduct=true
management-server-enabled=true
management-server-host=127.0.0.1
management-server-port=$MANAGEMENT_PORT
management-server-tls-enabled=false
online-mode=false
motd=A Bamboo Server
bug-report-link=https://example.invalid/bugs
resource-pack=https://example.invalid/probe.zip
resource-pack-sha1=0123456789abcdef0123456789abcdef01234567
require-resource-pack=true
view-distance=8
max-players=20
network-compression-threshold=256
enforce-secure-profile=true
prevent-proxy-connections=false
level-type=minecraft:flat
level-seed=0
generate-structures=false
gamemode=creative
spawn-protection=0
PROPS

if [ "$PROBE_CONFIG" = "exact" ]; then
    cat > "$TMP/bamboo.toml" <<'TOML'
entity_threads = 1
max_entity_collisions = 0
mob_throttle_distance = 0
mob_sleep_distance = 0
mob_pathfinding_phase = false
mob_pathfinding_fail_cooldown = false
villager_lobotomize = false
villager_sleep_brain_interval = 0
TOML
fi
echo "probe config: $PROBE_CONFIG (island threads: ${BAMBOO_ISLAND_THREADS:-default}, islands: ${BAMBOO_ISLANDS:-default})"

(cd "$TREE" && cargo build -q --bin bamboo) || exit 1

if [ "${PROBE_PLUGIN_WARP:-0}" = 1 ]; then
    (cd "$TREE" && cargo build -q -p mc-bamboo-plugin-example --example warp) || exit 1
    plugin_target=$(rustc -vV | sed -n 's/^host: //p')
    case "$plugin_target" in
        *apple*) plugin_library=libwarp.dylib ;;
        *windows*) plugin_library=warp.dll ;;
        *) plugin_library=libwarp.so ;;
    esac
    plugin_dir="$TMP/plugins/warp"
    mkdir -p "$plugin_dir/lib/$plugin_target"
    cp "$TREE/tools/mc-bamboo-plugin-example/examples/warp/plugin.toml" "$plugin_dir/" || exit 1
    cp "$TREE/target/debug/examples/$plugin_library" "$plugin_dir/lib/$plugin_target/" || exit 1
    export BAMBOO_PROBE_WARP=1
fi

start_server() {
    local port=$1 name=$2
    # 后台起的原生进程在这台 Windows 上没有可用 stdin，直接给 /dev/null：
    # 控制台线程读到 EOF 自行退出，关服走客户端 /stop，不依赖 stdin。
    # A background native process has no usable stdin on this Windows box, so
    # give it /dev/null: the console thread sees EOF and exits, and shutdown
    # goes through the client /stop instead of stdin.
    (cd "$TMP" && exec "$TREE/target/debug/bamboo" "127.0.0.1:$port") \
        < /dev/null > "$TMP/server-$name.log" 2>&1 &
    SERVER_PID=$!
    # 等服务端说它在监听了再连，不睡固定的几秒：机器很忙时进程起得慢。最多等 60 秒，
    # 到时还没监听（或者进程已经没了）就照常往下走，探针连不上会报出来。
    # Wait until the server says it is listening instead of sleeping a fixed time: on a
    # busy machine the process starts slowly. Up to 60 seconds; if it still is not
    # listening (or the process is gone), carry on and let the probe report it.
    local i
    for i in $(seq 1 600); do
        if grep -q "Bamboo is listening" "$TMP/server-$name.log" 2>/dev/null; then
            return 0
        fi
        kill -0 "$SERVER_PID" >/dev/null 2>&1 || break
        sleep 0.1
    done
    echo "server $name is not listening yet; see $TMP/server-$name.log" >&2
}

# 等进程自己退出，返回 0 = 已退出，1 = 到时还在跑。
# Wait for a natural exit: 0 = gone, 1 = still running when the time is up.
wait_for_exit() {
    local pid=$1 seconds=$2 i
    for i in $(seq 1 $((seconds * 10))); do
        if ! kill -0 "$pid" >/dev/null 2>&1; then
            return 0
        fi
        sleep 0.1
    done
    return 1
}

# 正常关服并存盘：等服务端自己退出（Probe.java 已经让 Kitten 执行 /stop）。
# 只有 60 秒后还没退才 kill -9，并把这次探针判为失败。
# Normal shutdown and save: wait for the server to exit on its own (the probe's
# /stop). Only kill -9 and fail the probe if it is still up after 60s.
stop_server() {
    local pid=$1 name=$2
    if wait_for_exit "$pid" 60; then
        echo "shutdown: $name server exited normally"
        wait "$pid" 2>/dev/null
        return 0
    fi
    echo "shutdown: $name server did not stop normally; killing it" >&2
    kill -9 "$pid" 2>/dev/null
    wait "$pid" 2>/dev/null
    return 1
}

# 关服之后检查世界目录：level.dat、玩家数据、区域文件都在，并用官方代码读一遍。
# Verify the saved world: level.dat, player data and region files exist, and the
# official world-dir codecs can read every item.
check_world_dir() {
    local name=$1 ok=0
    if [ -f "$WORLD/level.dat" ]; then
        echo "world: level.dat is present"
    else
        echo "world: level.dat is missing" >&2
        ok=1
    fi
    if ls "$WORLD/players/data/"*.dat >/dev/null 2>&1; then
        echo "world: player data is present ($(find "$WORLD/players/data" -name '*.dat' | wc -l | tr -d ' ') files)"
    else
        echo "world: player data is missing" >&2
        ok=1
    fi
    if ls "$REGION/"*.mca >/dev/null 2>&1; then
        echo "world: region files are present ($(find "$REGION" -name '*.mca' | wc -l | tr -d ' ') files)"
    else
        echo "world: region files are missing" >&2
        ok=1
    fi
    if (cd "$TREE" && cargo run -q -p mc-bamboo-vanilla -- \
        world-dir "$WORLD" "$JAVA") > "$TMP/world-dir-$name.log" 2>&1; then
        grep "WORLD-DIR RESULT" "$TMP/world-dir-$name.log"
    else
        echo "world: official world-dir verification FAILED" >&2
        tail -20 "$TMP/world-dir-$name.log" >&2
        ok=1
    fi
    return "$ok"
}

probe_once() {
    local name=$1 port=$2
    (cd "$TREE" && cargo run -q -p mc-bamboo-vanilla -- \
        probe 127.0.0.1 "$port" "$JAVA") > "$TMP/probe-$name.log" 2>&1
    local status=$?
    echo "== probe $name =="
    grep "PROBE FAIL" "$TMP/probe-$name.log" | head -20
    # 有失败时把探针打的现场（scene / note / stopped 等行）一起打出来：临时目录随后就删，
    # 只留 FAIL 行的话偶发失败没法查。
    # With a failure also print the scene lines of the probe (scene, note, stopped and so
    # on): the temporary directory is removed right after, and FAIL lines alone leave an
    # occasional failure impossible to look into.
    if grep -q "PROBE FAIL" "$TMP/probe-$name.log"; then
        grep "PROBE " "$TMP/probe-$name.log" | grep -vE "PROBE (ok|FAIL|RESULT)" | head -40
    fi
    grep "PROBE RESULT" "$TMP/probe-$name.log" || {
        echo "probe 没有给出结果，日志尾部：";
        tail -20 "$TMP/probe-$name.log";
        return 1;
    }
    return "$status"
}

order_checks() {
    local name=$1
    echo "-- $name 的区块到达顺序检查 / chunk arrival order --"
    grep -E "PROBE (ok|FAIL)   play: (nearest chunk comes first|first batch is the three by three around the spawn|chunk center is the spawn chunk)" \
        "$TMP/probe-$name.log"
}

# 把 world/ 复位成「盘上有干净的模板区块、其它状态全新」。
reset_to_pristine_saved_world() {
    rm -rf "$WORLD/players" "$WORLD/data" \
        "$WORLD/dimensions/minecraft/overworld/data" \
        "$WORLD/dimensions/minecraft/overworld/entities" "$REGION"
    rm -f "$WORLD/level.dat" "$WORLD/level.dat_old"
    mkdir -p "$REGION"
    cp -R "$PRISTINE"/. "$REGION"/
    # seed-world 写的 data/minecraft/game_rules.dat 也要复位。
    # Restore the game_rules.dat written by seed-world.
    (cd "$TREE" && cargo run -q -p mc-bamboo-vanilla -- \
        seed-world "$WORLD" 0 >/dev/null) || return 1
}

status=0
if [ "$MODE" = "--loaded" ]; then
    rm -rf "$WORLD" "$PRISTINE"
    (cd "$TREE" && cargo run -q -p mc-bamboo-vanilla -- \
        seed-world "$WORLD" "$SEED_RADIUS") || exit 1
    mkdir -p "$PRISTINE"
    cp -R "$REGION"/. "$PRISTINE"/
    echo "== seed: $(find "$PRISTINE" -name '*.mca' | wc -l | tr -d ' ') 个区域文件已写入 =="

    # 第一遍：建档。/stop 关服会写出 level.dat / data/ / players/ 和改过的区块。
    start_server "$PORT" fresh
    probe_once fresh "$PORT" || status=1
    stop_server "$SERVER_PID" fresh || status=1
    check_world_dir fresh || status=1
    order_checks fresh

    # 第二遍：同一个 world/ 重启，只保留「区块在盘上」这一项差异。
    reset_to_pristine_saved_world
    start_server "$PORT2" loaded
    probe_once loaded "$PORT2" || status=1
    stop_server "$SERVER_PID" loaded || status=1
    check_world_dir loaded || status=1
    order_checks loaded
else
    # 同上：全新世界也带一份官方格式的 game_rules.dat（探针按固定出生点校准）。
    # Same for a fresh world: an official-format game_rules.dat keeps the
    # probe's fixed-spawn calibration.
    (cd "$TREE" && cargo run -q -p mc-bamboo-vanilla -- \
        seed-world "$WORLD" 0 >/dev/null) || exit 1
    start_server "$PORT" fresh
    probe_once fresh "$PORT" || status=1
    stop_server "$SERVER_PID" fresh || status=1
    check_world_dir fresh || status=1
fi

if [ -n "${KEEP:-}" ]; then
    echo "日志和世界目录保留在 $TMP"
else
    rm -rf "$TMP"
fi
exit "$status"
