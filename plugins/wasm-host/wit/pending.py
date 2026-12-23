"""原生契约里已经有、组件契约还没接的入口、事件和字段。
What the native contract has and the component contract does not carry yet.

接上一项就把它从名单里删掉，再重新生成。名单里有而契约里没有的名字直接报错；契约里新增了却没
列进来的，生成时不是接上就是报错，`generate.py --check` 会报生成文件过期。
Remove a name here when it is carried, then regenerate. A name the contract does not have is an
error; an addition that is not listed gets carried or fails to generate, and `generate.py
--check` reports the stale files.
"""

# 名牌、隐身、聊天、公告、登录结论、命令和权限：等 abi14-server 接好游戏那一侧。
# `last_error` 也归它。`remote*` 是给插件自己的线程用的，组件没有线程，接好了也用不上。
#
# Name tags, hiding, chat, announcements, login verdicts, commands and permissions wait for
# abi14-server to connect the game side, and so does `last_error`. `remote*` serves a plugin's
# own threads, which components do not have.
#
# 离线存档、区块副本、重新生成和 `BlockChanges`（连同 `watch_blocks`）：等 abi14-last。
# Offline saves, chunk copies, regeneration and `BlockChanges` with `watch_blocks` wait for
# abi14-last.
FUNCTIONS = set("""
set_hidden set_sees_hidden set_name_tag set_tab_order chat_recipients chat_content
set_event_text set_event_sign_lines deny_login_json reply sender_info run_command
permission_node_at refresh_commands override_command remote remote_schedule remote_log last_error
open_player close_player read_chunk regenerate_chunk watch_blocks
""".split())

EVENTS = set("""
CUSTOM_CLICK ANNOUNCEMENT LOGIN_VERDICT
BLOCK_CHANGES
""".split())

# 旧记录末尾补的字段。 / Fields appended to records that components already receive.
FIELDS = {
    ("PermissionSubject", "dimension"),
}


def keep(record, fields):
    """去掉待接字段。 / Drop the fields that are not carried yet."""
    names = {name for name, _ in fields}
    missing = {field for owner, field in FIELDS if owner == record} - names
    if missing:
        raise SystemExit(f"pending fields missing from {record}: {sorted(missing)}")
    return [(name, ty) for name, ty in fields if (record, name) not in FIELDS]
