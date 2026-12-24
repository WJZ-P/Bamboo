#!/usr/bin/env bash
# 跑一条命令；失败时把编译错误和失败用例打成 GitHub 注解，不用翻日志。
# Run a command; on failure, turn compile errors and failed tests into GitHub annotations.
set -uo pipefail
log=$(mktemp)
"$@" 2>&1 | tee "$log"
status=${PIPESTATUS[0]}
if [ "$status" -ne 0 ]; then
  { grep -E -A9 '^(error|warning: unused)' "$log" | head -120
    grep -E '^test .* FAILED$' "$log" | head -60
    grep -E -A4 "panicked at" "$log" | head -160
    grep -E '^test result: FAILED' "$log"
    # node --test 把失败的用例集中在最后。 / node --test lists its failures at the end.
    sed -n '/^✖ failing tests:/,$p' "$log" | grep -v -E '^ +at .*node:|^ *$' | head -200
  } | tr -d '\r' | sed 's/%/%25/g' | awk '
    function flush() { if (text != "") print "::error title=" part "::" text; text = ""; count = 0; part++ }
    BEGIN { part = 1 }
    { text = text (text == "" ? "" : "%0A") $0; if (++count == 45) flush() }
    END { flush() }' | head -10
fi
exit "$status"
