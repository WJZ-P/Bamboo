"""原生契约里已经有、组件契约还没接的入口、事件和字段。
What the native contract has and the component contract does not carry yet.

接上一项就把它从名单里删掉，再重新生成。名单里有而契约里没有的名字直接报错；契约里新增了却没
列进来的，生成时不是接上就是报错，`generate.py --check` 会报生成文件过期。
Remove a name here when it is carried, then regenerate. A name the contract does not have is an
error; an addition that is not listed gets carried or fails to generate, and `generate.py
--check` reports the stale files.
"""

# 离线存档、区块副本、重新生成和 `BlockChanges`（连同 `watch_blocks`）：等 abi14-last。
# Offline saves, chunk copies, regeneration and `BlockChanges` with `watch_blocks` wait for
# abi14-last.
FUNCTIONS = set("""
open_player close_player read_chunk regenerate_chunk watch_blocks
""".split())

# 不会接的。`remote*` 是给插件自己起的线程回到世界用的：那条线程不在任何回调里，凭句柄排任务、写日志。
# 组件起不了线程（`wasm32-wasip2` 没有，宿主也不给），它的代码只在宿主叫它时跑，那时 `schedule`、
# `run-*`、`log` 都能直接用，`run-async` 的回调里也一样。
#
# Never carried. `remote*` lets a thread the plugin started itself, outside every callback, schedule
# tasks and write to the log through a handle. A component cannot start threads (`wasm32-wasip2` has
# none and the host offers none): its code only runs when the host calls it, and then `schedule`,
# `run-*` and `log` work directly, in `run-async` callbacks too.
NEVER = set("""
remote remote_schedule remote_log
""".split())

EVENTS = set("""
BLOCK_CHANGES
""".split())

# 旧记录末尾补的、还没接的字段。 / Fields appended to older records that are not carried yet.
FIELDS = set()


def keep(record, fields):
    """去掉待接字段。 / Drop the fields that are not carried yet."""
    names = {name for name, _ in fields}
    missing = {field for owner, field in FIELDS if owner == record} - names
    if missing:
        raise SystemExit(f"pending fields missing from {record}: {sorted(missing)}")
    return [(name, ty) for name, ty in fields if (record, name) not in FIELDS]
