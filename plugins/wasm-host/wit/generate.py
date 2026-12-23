#!/usr/bin/env python3
"""从 C ABI 生成组件契约 1.4、事件表和宿主侧的事件转换；还没接的部分列在 pending.py。

Generate component contract 1.4, the event table and the host event conversions from the
C ABI. The additions that are not carried yet are listed in pending.py.

已发布的契约（1.3.0）不再生成，一个字都不动：用它编出来的组件要一直能装。`frozen.py` 核对它没变，
也核对 1.4 里同名的导入、导出和记录都和它一样。
Released contracts (1.3.0) are no longer generated and never change, since components built
from them must keep loading. `frozen.py` checks that, and that every import, export and record
of the same name in 1.4 is still the same.

    python3 plugins/wasm-host/wit/generate.py          # 重新生成 / regenerate
    python3 plugins/wasm-host/wit/generate.py --check  # 只核对 / verify only
"""

import re
import subprocess
import sys
from pathlib import Path

sys.dont_write_bytecode = True
import frozen
import parity
import pending

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
CONTRACT = ROOT / "crates/mc-bamboo-plugin-abi/src/contract.rs"
VERSION = "1.4.0"
# guest 看到的次版本是组件契约的，不是原生契约的。
# Guests see the minor version of the component contract, not of the native one.
MINOR = VERSION.split(".")[1]

KEYWORDS = {
    "use", "type", "func", "resource", "own", "borrow", "record", "flags", "variant", "enum",
    "bool", "string", "option", "result", "future", "stream", "list", "tuple", "char", "as",
    "from", "static", "interface", "import", "export", "world", "package", "constructor",
    "async", "include", "with", "map", "u8", "u16", "u32", "u64", "s8", "s16", "s32", "s64",
    "f32", "f64",
}

SCALARS = {
    "Handle": "u64", "u64": "u64", "u32": "u32", "u16": "u16", "u8": "u8",
    "i64": "s64", "i32": "s32", "f32": "f32", "f64": "f64",
}
SHARED = {
    "BlockPos": ("block-pos", "pos"), "Location": ("location", "location"),
    "Uuid": ("uuid", "uuid"), "EntitySubject": ("entity-subject", "subject"),
    "MobEffect": ("mob-effect", "effect"),
    "Item": ("item", "item"), "DataTarget": ("data-target", "data_target"),
}

# 借用数组在组件里写成列表。 / Borrowed arrays become lists in the component.
SPECIAL_FIELDS = {
    ("PreLogin", "reply"): None,
    ("ServerListPing", "reply"): None,
    ("LoginVerdict", "reply"): None,
    ("PistonMove", "moved"): "list<block-pos>",
    ("PistonMove", "destroyed"): "list<block-pos>",
    ("BookEdit", "pages"): "list<string>",
    ("BookEdit", "count"): None,
    ("BlockChanges", "changes"): "list<block-change>",
    ("BlockChanges", "count"): None,
}


# 1.3 的最后一个事件。 / The last event of 1.3.
LAST_1_3 = 204


def camel(name):
    return "".join(part.capitalize() for part in name.lower().split("_"))


def kebab(name):
    words = [w for w in name.split("_") if w]
    out = []
    for word in words:
        if word[0].isdigit() and out:
            out[-1] += word
        else:
            out.append(word)
    return "-".join(out)


def wit_name(name):
    label = kebab(name)
    return "%" + label if label in KEYWORDS else label


def rust_name(name):
    return kebab(name).replace("-", "_")


def parse():
    src = CONTRACT.read_text(encoding="utf-8")
    numbers = {
        m.group(1): int(m.group(2))
        for m in re.finditer(r"number!\((?:\s*///[^\n]*\n)*\s*([A-Z0-9_]+): u16 = (\d+)\)", src)
    }
    records = {}
    for m in re.finditer(
        r"record!\((?:\s*///[^\n]*\n)*\s*([A-Za-z0-9]+) \{(.*?)\n\s*\}\);", src, re.S
    ):
        records[m.group(1)] = re.findall(r"^\s*([a-z_0-9]+): ([^,\n]+),", m.group(2), re.M)
    events = []
    for constant, number in sorted(numbers.items(), key=lambda item: item[1]):
        name = camel(constant)
        fields = records.get(name)
        if not fields or fields[0][0] != "header":
            continue
        if constant in pending.EVENTS:
            continue
        fields = pending.keep(name, fields[1:])
        if number > LAST_1_3:
            fields = parity.visible(fields)
        added = frozen.ADDED.get(name, ())
        old = [field for field in fields if field[0] not in added]
        if added:
            fields = parity.visible(fields)
        events.append((number, constant, name, fields, old if added else None))
    unknown = pending.EVENTS - set(numbers)
    if unknown:
        raise SystemExit(f"pending events missing from the contract: {sorted(unknown)}")
    return events


def wit_type(event, field, ty):
    if (event, field) in SPECIAL_FIELDS:
        return SPECIAL_FIELDS[(event, field)]
    if ty in SCALARS:
        return SCALARS[ty]
    if ty in SHARED:
        return SHARED[ty][0]
    if ty == "Str":
        return "string"
    if ty == "Bytes":
        return "list<u8>"
    raise SystemExit(f"unmapped field {event}.{field}: {ty}")


def convert(field, ty):
    source = f"e.{field}"
    if ty in SCALARS:
        return source
    if ty in SHARED:
        return f"{SHARED[ty][1]}({source})"
    if ty == "Str":
        return f"text({source})"
    if ty == "Bytes":
        return f"bytes({source})"
    raise SystemExit(f"unmapped conversion {field}: {ty}")


HEADER = """\
// 由 generate.py 从 crates/mc-bamboo-plugin-abi/src/contract.rs 生成，不要手改。
// Generated by generate.py from the C ABI contract. Do not edit by hand.
//
// 和 C ABI 1.4 的对应关系：
// - 每个 `on-*` 导出对应一种事件，记录的字段和 C 记录逐个同名（下划线写成连字符，
//   末尾的数字并进前一个词），去掉了事件前缀；
// - 导入和宿主函数表的入口同名、参数同序。输出指针写成 `result` 的成功值，状态码
//   是 `result` 的错误值，数值和 C ABI 的 `Status` 相同；
// - 句柄是 `u64`，借用的文本是 `string`，借用的字节和数组是 `list`，都在跨界时复制；
// - 监听器、命令和任务的函数指针由宿主提供，guest 只给出自己的 `user`；
// - C 的 `user, done, retired` 在这里只有一个 `user`：办成了来 `on-task`，办不成来 `on-retired`；
// - C 记录里的 `size` 和 `reserved` 去掉；以后要加字段就换新的记录名和函数名，发布过的不变；
// - 组件不必带齐导出，见 `base`；
// - 网络回复与命令补全各有一个辅助导入，`kv-*` 是组件自己的数据，原生接口里没有。权限检查与开发重启
//   使用专门的导出。
//
// Mapping to the C ABI 1.4:
// - every `on-*` export is one event; its record keeps the C field names (underscores
//   become hyphens, a trailing number joins the previous word) without the header;
// - imports carry the names and parameter order of the host table. Out-pointers become
//   the `result` success value and the status is the `result` error, numbered as the C
//   `Status`;
// - handles are `u64`, borrowed text is `string`, borrowed bytes and arrays are `list`,
//   all copied at the boundary;
// - the host supplies the listener, command and task function pointers; a guest only
//   passes its own `user`;
// - the C `user, done, retired` is one `user` here: `on-task` when it is done, `on-retired` when
//   it will not be;
// - `size` and `reserved` of C records are left out; growing a record later means a new record
//   and function name, never a change to a released one;
// - a component need not have every export, see `base`;
// - network replies and command suggestions use helper imports, and `kv-*` holds a component's
//   own data without a native counterpart; permission checks and development restart state use
//   dedicated exports.
"""

TYPES = """\
    record uuid { high: u64, low: u64 }
    record block-pos { x: s32, y: s32, z: s32 }
    record location { dimension: u64, x: f64, y: f64, z: f64 }
    record entity-subject { entity: u64, uuid: uuid, entity-type: s32, location: location }
    record mob-effect { id: s32, duration: s32, amplifier: u8, ambient: u8, particles: u8, icon: u8 }
    record item { id: s32, count: s32 }
    record player-details { uuid: uuid, dimension: u64, x: f64, y: f64, z: f64, game-mode: u8 }
    record world-counts { players: u64, entities: u64, chunks: u64 }
    record task-plan {
        kind: u8, delay: u32, period: u32, dimension: u64, chunk-x: s32, chunk-z: s32, id: uuid,
    }
    record area { dimension: u64, min: block-pos, max: block-pos }
    record slot-edit { slot: s32, expected: u64, replacement: u64 }
    record food-view { level: s32, saturation: f32 }
    record xp-view { level: s32, total: s32, progress: f32 }
    record data-target { owner: u64, pos: block-pos, kind: u8 }
    /// `parent` 是父节点下标，根节点用 4294967295。`execute`、`suggest` 是回调的 `user`。
    /// `parent` is the parent index, 4294967295 for the root; `execute` and `suggest`
    /// carry the callback `user`.
    record command-tree-node {
        parent: u32, name: string, kind: u8, level: u8, %flags: u8, min: s64, max: s64,
        execute: option<u64>, suggest: option<u64>,
    }
    /// 215 里的一格，按发生的先后。 / One cell of 215, in the order it happened.
    record block-change {
        pos: block-pos, cause: u8, before: u64, after: u64, actor: u64, actor-uuid: uuid,
        actor-type: s32,
    }
    /// 一段 4096 格的状态。`bits` 是 0 时整段都是 `palette` 的第一个；否则每格 `bits` 位，装进 `data`，
    /// 不跨两个数，格子按 y、z、x 排。
    /// States of 4096 cells. With 0 `bits` all are the first of `palette`; otherwise `data` holds
    /// `bits` bits per cell in y, z, x order, never split over two numbers.
    record section-copy { palette: list<u64>, bits: u32, data: list<u64> }
    /// `nbt` 是一个无名的网络格式标签。一块里的加起来超过 4 MiB 时，放不下的是 `none`。
    /// `nbt` is one nameless network tag. Those that would take a chunk's total over 4 MiB are `none`.
    record block-entity-copy { pos: block-pos, kind: s32, nbt: option<list<u8>> }
    /// `heightmaps` 是四张连着放，按 `HEIGHT_*` 的顺序，每张 z、x 共 256 项。
    /// `heightmaps` holds four maps in `HEIGHT_*` order with 256 z, x entries each.
    record chunk-copy {
        x: s32, z: s32, min-section: s32, sections: list<section-copy>, heightmaps: list<s32>,
        block-entities: list<block-entity-copy>, entity-count: u32,
    }
    record command-target { handle: u64, dimension: u64, %flags: u8 }
    record command-argument {
        name: string, kind: u8, integer: s64, number: f64, text: string, location: location,
        targets: list<command-target>,
    }
    record suggestion-request {
        player: string, uuid: uuid, level: u8, input: string, cursor: u32, remaining: string,
        arguments: list<command-argument>,
    }
"""

IMPORTS = """\
    // 只在 `load` 里可用。 / Available during `load` only.
    import listen: func(kind: u16, priority: u8, %flags: u8, user: u64) -> result<_, s32>;
    import command: func(name: string, level: u8, user: u64) -> result<_, s32>;
    import command-tree: func(scope: u8, nodes: list<command-tree-node>) -> result<_, s32>;

    import log: func(level: u8, text: string) -> result<_, s32>;
    import player-info: func(player: u64) -> result<player-details, s32>;
    import player-name: func(player: u64) -> result<string, s32>;
    import message: func(player: u64, text: string, json: bool) -> result<_, s32>;
    import title: func(player: u64, title: string, subtitle: string) -> result<_, s32>;
    import action-bar: func(player: u64, text: string) -> result<_, s32>;
    import health: func(player: u64) -> result<f32, s32>;
    import inventory-slot: func(player: u64, slot: s32) -> result<item, s32>;
    import set-inventory-slot: func(player: u64, slot: s32, value: item) -> result<_, s32>;
    import read-block: func(dimension: u64, pos: block-pos) -> result<u64, s32>;
    import write-block: func(dimension: u64, pos: block-pos, state: u64) -> result<_, s32>;
    import find-block: func(name: string) -> result<u64, s32>;
    import block-name: func(state: u64) -> result<string, s32>;
    import context-kind: func() -> result<u8, s32>;
    import owns-chunk: func(dim: u64, x: s32, z: s32) -> result<bool, s32>;
    import players-in: func(bounds: area) -> result<list<u64>, s32>;
    import registry-id: func(kind: u8, key: string) -> result<s32, s32>;
    import registry-key: func(kind: u8, id: s32) -> result<string, s32>;
    import in-tag: func(kind: u8, id: s32, tag: string) -> result<bool, s32>;
    import parse-state: func(input: string) -> result<u64, s32>;
    import format-state: func(state: u64) -> result<string, s32>;
    import snapshot-blocks: func(bounds: area) -> result<list<option<u64>>, s32>;
    import item-matches: func(a: u64, b: u64, ignore-count: bool) -> result<bool, s32>;
    import commit-slots: func(target: data-target, edits: list<slot-edit>) -> result<option<s32>, s32>;
    import food: func(player: u64) -> result<food-view, s32>;
    import experience: func(player: u64) -> result<xp-view, s32>;
    import entity-by-uuid: func(id: uuid) -> result<u64, s32>;
    import entity-subject-of: func(entity: u64) -> result<entity-subject, s32>;
    import biome: func(dim: u64, pos: block-pos) -> result<u32, s32>;
    import heightmap: func(dim: u64, x: s32, z: s32, kind: u8) -> result<s32, s32>;
    import persistent-keys: func(target: data-target) -> result<list<string>, s32>;
    import has-permission: func(player: u64, node: string) -> result<bool, s32>;
    import game-tick: func() -> result<s64, s32>;
    import schedule: func(plan: task-plan, user: u64) -> result<u64, s32>;
    import cancel-task: func(id: u64) -> result<bool, s32>;
    import run-global: func(delay: u32, user: u64) -> result<_, s32>;
    import run-at: func(dimension: u64, chunk-x: s32, chunk-z: s32, delay: u32, user: u64) -> result<_, s32>;
    import run-on-player: func(uuid: uuid, delay: u32, user: u64) -> result<_, s32>;
    import run-on-entity: func(uuid: uuid, delay: u32, user: u64) -> result<_, s32>;
    import run-exclusive: func(delay: u32, user: u64) -> result<_, s32>;
    import request-teleport: func(player: u64, location: location, yaw: f32, pitch: f32, user: u64) -> result<_, s32>;
    import world-stats: func() -> result<world-counts, s32>;
    import acquire-chunk-ticket: func(dimension: u64, chunk-x: s32, chunk-z: s32) -> result<u64, s32>;
    import release-chunk-ticket: func(ticket: u64) -> result<_, s32>;
    import island-value: func(slot: u64) -> result<string, s32>;
    import set-island-value: func(slot: u64, value: string) -> result<_, s32>;
    import item-from-slot: func(target: data-target, slot: s32) -> result<u64, s32>;
    import item-to-slot: func(target: data-target, slot: s32, item: u64) -> result<_, s32>;
    import item-new: func(value: item) -> result<u64, s32>;
    import item-info: func(item: u64) -> result<item, s32>;
    import item-count: func(item: u64, count: s32) -> result<_, s32>;
    import item-component: func(item: u64, name: string) -> result<list<u8>, s32>;
    import set-item-component: func(item: u64, name: string, data: list<u8>) -> result<_, s32>;
    // 值是一个无名的网络格式 NBT 标签：类型编号一字节，后面是大端的内容。`kind` 是同一个
    // 类型编号：1 字节、3 整数、4 长整数、6 双精度、7 字节数组、8 文本、10 复合。
    // A value is one nameless network NBT tag: the type id byte, then the big-endian
    // payload. `kind` repeats that id: 1 byte, 3 int, 4 long, 6 double, 7 byte array,
    // 8 string, 10 compound.
    import persistent-get: func(target: data-target, key: string, kind: u8) -> result<list<u8>, s32>;
    import persistent-set: func(target: data-target, key: string, kind: u8, data: list<u8>) -> result<_, s32>;
    import persistent-remove: func(target: data-target, key: string) -> result<_, s32>;
    import persistent-has: func(target: data-target, key: string) -> result<bool, s32>;
    import event-blocks: func() -> result<list<block-pos>, s32>;
    import set-event-blocks: func(blocks: list<block-pos>) -> result<_, s32>;
    import event-amount: func() -> result<s32, s32>;
    import set-event-amount: func(value: s32) -> result<_, s32>;
    import event-items: func() -> result<list<item>, s32>;
    import set-event-items: func(items: list<item>) -> result<_, s32>;
    // 组件自己的数据，最多 16 MiB。`keep` 时存进世界的 `data/bamboo_plugins/wasm.<id>/`，不带就只在
    // 内存里，关服就没。同一个组件的所有实例看到同一份，任何回调里都能用，`load` 里只能读。键 1–128
    // 字节，值最多 256 KiB。
    // A component's own data, up to 16 MiB. With `keep` it is saved in the world under
    // `data/bamboo_plugins/wasm.<id>/`, without it lives in memory until the server stops. Every
    // instance of the component sees the same data in any callback, `load` can only read it. Keys
    // take 1-128 bytes and values up to 256 KiB.
    import kv-get: func(key: string) -> result<option<list<u8>>, s32>;
    import kv-set: func(key: string, value: list<u8>, keep: bool) -> result<_, s32>;
    /// 返回原来有没有。 / Tells whether it existed.
    import kv-remove: func(key: string) -> result<bool, s32>;
    /// 加一个数，返回新值；没有的从 0 算起。值是 8 个字节的小端整数，不是的返回 5（INVALID）。
    /// Adds and returns the new number, starting from 0. The value is 8 little-endian bytes;
    /// anything else is 5 (INVALID).
    import kv-add: func(key: string, delta: s64, keep: bool) -> result<s64, s32>;
    /// 现在的值还是 `old` 才写，返回写了没有。 / Writes only while the value is still `old`; tells whether it did.
    import kv-swap: func(key: string, old: option<list<u8>>, new: list<u8>, keep: bool) -> result<bool, s32>;
    /// 按键排序，从 `after` 后面起，最多 1024 项、1 MiB。
    /// In key order after `after`, at most 1024 entries and 1 MiB.
    import kv-list: func(prefix: string, after: string, limit: u32) -> result<list<kv-entry>, s32>;
    // 只在 `on-suggestion` 里可用。 / Available during `on-suggestion` only.
    import add-suggestion: func(text: string) -> result<_, s32>;
    // 只在能改的登录前、登录结论和服务器列表事件里可用。`login-verdict` 的原因是 JSON，另外两种见各自
    // 的字段。
    // Only callable while handling a writable pre-login, login-verdict or server-list event. The
    // reason of `login-verdict` is JSON; the other two write what their field holds.
    import network-reply: func(text: string) -> result<_, s32>;
"""

# `base` 只要求这两个导出，别的写了才有。 / `base` requires these two; the rest are optional.
REQUIRED = """\
    /// 清单，TOML 文本：`id`、`version`、`abi = "1.4"`，可选 `instances = "single"`。
    /// The manifest as TOML: `id`, `version`, `abi = "1.4"` and optionally
    /// `instances = "single"`.
    export manifest: func() -> string;
    /// 读配置并登记。返回 0 是成功，别的值就不装它。每个实例跑一次，登记的内容必须每次相同。
    /// Reads the configuration and registers. 0 is success and anything else means it is not
    /// installed. Runs once per instance and must register the same things every time.
    export load: func(config: string) -> s32;
"""

EXPORTS = """\
    /// 0 不允许，1 允许，2 没有意见（按登记的缺省等级算），负数是取负的状态码，也按缺省等级算。
    /// 0 denies, 1 allows, 2 abstains and leaves it to the registered default level. A negated
    /// status also falls back to the default level.
    export permission-check: func(subject: permission-subject-v2, node: string, user: u64) -> s32;

    /// 下面返回 s32 的回调报告状态码，0 是成功。命令、任务返回别的值只算那一次没做成；`enable`
    /// 返回错误、返回 1（PANICKED）才停用这个组件。trap 或超时丢掉那一个实例，下次换新的，一分钟内
    /// 超过五次才停用。
    /// The callbacks below returning s32 report a status; 0 is success. Any other value from a
    /// command or task fails that call only. An error from `enable` or a result of 1 (PANICKED)
    /// disables the component. A trap or a timeout discards that instance and the next call gets a
    /// new one; more than five within a minute disable it.
    export enable: func() -> s32;
    export disable: func() -> s32;
    // A development restart carries a bounded byte string, once per component.
    export save-dev-state: func() -> list<u8>;
    export restore-dev-state: func(data: list<u8>) -> s32;
    export on-command: func(sender: u64, arguments: string, user: u64) -> s32;
    export on-parsed-command: func(sender: u64, arguments: list<command-argument>, user: u64) -> s32;
    export on-suggestion: func(request: suggestion-request, user: u64) -> s32;
    export on-task: func(player: u64, user: u64) -> s32;
    /// 等不到了。`retire-reason` 说为什么。 / It will not happen; `retire-reason` says why.
    export on-retired: func(user: u64) -> s32;
    /// `read-chunk` 要的那一块，没有就是 `none`。在后台线程上，不能读写世界。
    /// The chunk `read-chunk` asked for, `none` when there is none. Runs on a background thread
    /// without access to the world.
    export on-chunk: func(chunk: option<chunk-copy>, user: u64) -> s32;
    /// 两座岛合并，把一个槽两边的值并成一个；`kept` 是接收岛的。返回错误就留 `kept`。
    /// Two islands merge: combine both values of a slot. `kept` is the receiving island's and
    /// stays when this fails.
    export on-islands-merged: func(slot: u64, kept: string, dropped: string, user: u64) -> result<string, s32>;
    /// 别的插件用 `call-service` 直接调过来，在它的线程上、借着它的岛执行。
    /// Another plugin used `call-service`; runs on its thread with its island.
    export on-service-call: func(caller: string, request: string, user: u64) -> result<string, s32>;

    // 事件导出返回新的事件标志（只有第 0 位「已取消」有定义）。出错时返回负数：取负后低 8 位是
    // 状态码，第 8 位表示出错之前已经取消了事件；不带第 8 位时，前面的监听器设好的取消照旧。
    // 出错和未定义的位只算这一次没做成。
    // Event exports return the new event flags (only bit 0, cancelled, is defined), or a
    // negative value on error: once negated, the low byte is the status and bit 8 tells that
    // the event had been cancelled first; without it a veto of an earlier listener stands.
    // Errors and undefined bits fail that call only.
"""


def record_name(name):
    return kebab(snake(name))


def snake(name):
    return re.sub(r"(?<!^)(?=[A-Z])", "_", name).lower()


def event_record(name, fields, label=None):
    parts = []
    for field, ty in fields:
        mapped = wit_type(name, field, ty)
        if mapped is not None:
            parts.append(f"{wit_name(field)}: {mapped}")
    return f"    record {label or record_name(name)} {{ {', '.join(parts)} }}"


def label(name, old):
    """记录现在的名字：1.4 加过字段的换了名字，原来的名字还是原来的样子。
    The record's current name; one that grew in 1.4 has a new name and the old name keeps its shape."""
    return record_name(name) + ("-v2" if old is not None else "")


def wrapped(names):
    lines, line = [], "       "
    for name in names:
        if len(line) + len(name) > 96:
            lines.append(line)
            line = "       "
        line += f" {name},"
    return "\n".join([*lines, line])


def render_wit(events, records, imports):
    kept, current = [], []
    for _, _, name, fields, old in events:
        if old is not None:
            kept.append(event_record(name, old))
        current.append(event_record(name, fields, label(name, old)))
    types = [TYPES.rstrip("\n"), records, "",
             "    // 1.3 的样子。1.4 给这几种事件加了字段，新的记录叫 `-v2`；导出收哪一种都行。",
             "    // As in 1.3. These events gained fields in 1.4, in records named `-v2`; an export may",
             "    // take either.",
             *kept, "", *current]
    names = [m for m in re.findall(r"record (%?[\w-]+) \{", "\n".join(types))]
    replaced = {record_name(name) for _, _, name, _, old in events if old is not None}
    replaced.add("permission-subject")
    calls = IMPORTS + imports
    signatures = "\n".join(re.findall(r"import [\w-]+: func(.*)", calls))
    used = [n for n in names if re.search(r"(?<![\w%-])" + re.escape(n) + r"(?![\w:-])", signatures)]
    rest = [n for n in names if n not in used and n not in replaced]
    lines = [HEADER, f"package bamboo:plugin@{VERSION};", "",
             "/// 全部记录。 / Every record.", "interface types {", "\n".join(types), "}", "",
             "/// 最小的组件：全部导入，两个导出。在自己的 world 里 `include base`，再写要用的导出，名字和",
             "/// 签名照 `plugin` 里的；没写的事件不能监听（`TOO_OLD`），别的都照常。",
             "/// The smallest component: every import and two exports. `include base` in your own world and",
             "/// add the exports you use, named and typed as in `plugin`. Events without an export cannot be",
             "/// listened to (`TOO_OLD`); everything else works.",
             "world base {", "    use types.{", wrapped(used), "    };", "",
             IMPORTS.rstrip("\n"), imports, "", REQUIRED.rstrip("\n"), "}", "",
             "/// 全部导出。 / Every export.",
             "world plugin {", "    include base;", "    use types.{", wrapped(rest), "    };", "",
             EXPORTS.rstrip("\n"), ""]
    for number, _, name, _, old in events:
        lines.append(
            f"    /// {number}\n    export on-{record_name(name)}: "
            f"func(event: {label(name, old)}, %flags: u16, user: u64) -> s32;"
        )
    lines.append("}")
    return "\n".join(lines) + "\n"


def render_table(events):
    lines = [
        "// 由 generate.py 生成，不要手改。列：编号、常量、事件、guest 方法、玩家字段、记录。",
        "// Generated by generate.py. Columns: number, constant, event, guest method, player field,",
        "// record.",
        "events! {",
    ]
    for number, constant, name, fields, old in events:
        owner = "player" if ("player", "Handle") in fields else "none"
        record = camel(label(name, old).replace("-", "_"))
        lines.append(f"    {number}, {constant}, {name}, on_{snake(name)}, {owner}, {record};")
    lines.append("}")
    return "\n".join(lines) + "\n"


SPECIAL_CONVERT = {
    ("PreLogin", "reply"): None,
    ("ServerListPing", "reply"): None,
    ("LoginVerdict", "reply"): None,
    ("PistonMove", "moved"): "cells(e.moved)",
    ("PistonMove", "destroyed"): "cells(e.destroyed)",
    ("BookEdit", "pages"): "texts(e.pages, e.count)",
    ("BookEdit", "count"): None,
    ("BlockChanges", "changes"): "changes(e.changes, e.count)",
    ("BlockChanges", "count"): None,
}

PRELUDE = """\
// 由 ../../wit/generate.py 生成，不要手改。 / Generated by ../../wit/generate.py.
//! 把 C 事件记录转成组件记录，再调用对应的导出。
//! Convert C event records into component records and call the matching export.
use crate::{
    exports::{Exports, either, typed},
    wit,
};
use mc_bamboo_plugin_abi as abi;
use wasmtime::{Store, component::Func};

pub(crate) fn pos(p: abi::BlockPos) -> wit::BlockPos {
    wit::BlockPos {
        x: p.x,
        y: p.y,
        z: p.z,
    }
}
pub(crate) fn uuid(u: abi::Uuid) -> wit::Uuid {
    wit::Uuid {
        high: u.high,
        low: u.low,
    }
}
pub(crate) fn location(l: abi::Location) -> wit::Location {
    wit::Location {
        dimension: l.dimension,
        x: l.x,
        y: l.y,
        z: l.z,
    }
}
pub(crate) fn subject(s: abi::EntitySubject) -> wit::EntitySubject {
    wit::EntitySubject {
        entity: s.entity,
        uuid: uuid(s.uuid),
        entity_type: s.entity_type,
        location: location(s.location),
    }
}
pub(crate) fn effect(e: abi::MobEffect) -> wit::MobEffect {
    wit::MobEffect {
        id: e.id,
        duration: e.duration,
        amplifier: e.amplifier,
        ambient: e.ambient,
        particles: e.particles,
        icon: e.icon,
    }
}
pub(crate) fn data_target(t: abi::DataTarget) -> wit::DataTarget {
    wit::DataTarget { owner: t.owner, pos: pos(t.pos), kind: t.kind }
}
pub(crate) fn item(i: abi::Item) -> wit::Item {
    wit::Item { id: i.id, count: i.count }
}
// 下面的视图都由宿主在本次回调内借出。 / The host lends these views for this callback.
fn text(s: abi::Str) -> String {
    unsafe { s.as_str() }.unwrap_or_default().to_owned()
}
fn bytes(b: abi::Bytes) -> Vec<u8> {
    unsafe { b.as_slice() }.unwrap_or_default().to_vec()
}
fn cells(b: abi::Bytes) -> Vec<wit::BlockPos> {
    let (cells, _) = unsafe { b.as_slice() }.unwrap_or_default().as_chunks::<12>();
    let int = |cell: &[u8; 12], at: usize| {
        i32::from_ne_bytes([cell[at], cell[at + 1], cell[at + 2], cell[at + 3]])
    };
    cells
        .iter()
        .map(|cell| wit::BlockPos {
            x: int(cell, 0),
            y: int(cell, 4),
            z: int(cell, 8),
        })
        .collect()
}
fn changes(list: *const abi::BlockChange, count: u32) -> Vec<wit::BlockChange> {
    if list.is_null() {
        return Vec::new();
    }
    unsafe { core::slice::from_raw_parts(list, count as usize) }
        .iter()
        .map(|change| wit::BlockChange {
            pos: pos(change.pos),
            cause: change.cause,
            before: change.before,
            after: change.after,
            actor: change.actor,
            actor_uuid: uuid(change.actor_uuid),
            actor_type: change.actor_type,
        })
        .collect()
}
fn texts(pages: *const abi::Str, count: usize) -> Vec<String> {
    if pages.is_null() || count > 100 {
        return Vec::new();
    }
    unsafe { core::slice::from_raw_parts(pages, count) }
        .iter()
        .map(|page| text(*page))
        .collect()
}

/// 调用事件对应的导出。契约里没有的事件和尺寸不足的记录返回 `None`。
/// Call the export of this event; `None` for events outside the contract and for
/// truncated records.
///
/// # Safety
/// `header` 必须是宿主分发的事件记录，在本次调用内有效。
/// `header` must be an event record dispatched by the host, valid for this call.
pub(crate) unsafe fn call<T: 'static>(
    exports: &Exports,
    store: &mut Store<T>,
    header: *const abi::EventHeader,
    user: u64,
) -> Option<wasmtime::Result<i32>> {
    let (size, kind, flags) = unsafe { ((*header).size, (*header).kind, (*header).flags) };
    macro_rules! record {
        ($ty:ty) => {{
            if (size as usize) < size_of::<$ty>() {
                return None;
            }
            unsafe { &*header.cast::<$ty>() }
        }};
    }
    Some(match kind {
"""


def built(record, name, fields):
    lines = [f"{record} {{"]
    for field, ty in fields:
        if (name, field) in SPECIAL_CONVERT:
            value = SPECIAL_CONVERT[(name, field)]
            if value is None:
                continue
        else:
            value = convert(field, ty)
        lines.append(f"{rust_name(field)}: {value},")
    return "\n".join([*lines, "}"])


def current(name, old):
    return "wit::" + camel(label(name, old).replace("-", "_"))


def render_convert(events):
    lines = [PRELUDE.rstrip("\n")]
    for _, constant, name, fields, old in events:
        lines.append(f"abi::{constant} => {{")
        lines.append(f"let e = record!(abi::{name});")
        if old is not None:
            lines.append(f"if exports.old(kind) {{ let event = {built(name + 'V1', name, old)};")
            lines.append("exports.event(store, kind, &event, flags, user) } else {")
        lines.append(f"let event = {built(current(name, old), name, fields)};")
        lines.append("exports.event(store, kind, &event, flags, user)" + ("}" if old is not None else ""))
        lines.append("}")
    lines += ["_ => return None,", "})", "}", ""]
    for _, _, name, _, old in events:
        if old is None:
            continue
        lines += [f"/// 1.3 的 `{record_name(name)}`。 / `{record_name(name)}` as of 1.3.",
                  "#[derive(Clone, wasmtime::component::ComponentType, wasmtime::component::Lower)]",
                  "#[component(record)]", f"struct {name}V1 {{"]
        for field, ty in old:
            if kebab(field) != rust_name(field):
                lines.append(f'#[component(name = "{kebab(field)}")]')
            lines.append(f"{rust_name(field)}: {rust_type(ty)},")
        lines += ["}", ""]
    lines += [
        "/// 核对一个事件导出的签名。返回它收的是不是 1.3 的记录。",
        "/// Check the signature of an event export; tells whether it takes the record of 1.3.",
        "pub(crate) fn form<T>(kind: u16, func: &Func, store: &Store<T>) -> wasmtime::Result<bool> {",
        "    match kind {",
    ]
    for _, constant, name, _, old in events:
        check = (f"typed::<{current(name, old)}, T>(func, store)" if old is None
                 else f"either::<{current(name, old)}, {name}V1, T>(func, store)")
        lines.append(f"abi::{constant} => {check},")
    lines += ['_ => Err(wasmtime::Error::msg("unknown event")),', "}", "}", "",
              "/// 契约里的事件和它们的导出。 / The events of the contract with their exports.",
              "pub(crate) const EVENTS: &[(u16, &str)] = &["]
    lines += [f'(abi::{constant}, "on-{record_name(name)}"),' for _, constant, name, _, _ in events]
    lines += ["];"]
    return "\n".join(lines) + "\n"


def rust_type(ty):
    if ty in SCALARS:
        return {"s32": "i32", "s64": "i64"}.get(SCALARS[ty], SCALARS[ty])
    if ty in SHARED:
        return "wit::" + camel(SHARED[ty][0].replace("-", "_"))
    raise SystemExit(f"unmapped 1.3 field type {ty}")


def render_constants():
    lines = ["// Generated by wit/generate.py. Use kind:: for event IDs.",
             "pub type Handle = u64;",
             "pub use crate::{AccountInfo, Area, AttackTarget, AttributeInfo, AttributeModifier,",
             "    BlockPos, BorderInfo, ClockInfo, DamageInfo, DataTarget, EntityBounds, EntityHit,",
             "    EntitySubject, FoodView as Food, GoalInfo, Item, Location, MobEffect, NavigationInfo,",
             "    PermissionSubject, Uuid, Velocity, WeatherInfo, XpView as Experience};",
             "pub use crate::{" + ", ".join(parity.NEW_RECORDS) + "};"]
    for name, ty, value in re.findall(
        r"number!\((?:\s*///[^\n]*\n)*\s*([A-Z0-9_]+): (\w+) = ([^)]*)\);",
        CONTRACT.read_text(encoding="utf-8"),
    ):
        if ty != "u16" or name in ("ABI_MAJOR", "ABI_MINOR", "CANCELLED"):
            lines.append(f"pub const {name}: {ty} = {MINOR if name == 'ABI_MINOR' else value};")
    return "\n".join(lines)


def main():
    events = parse()
    records, imports, forwards, sdk = parity.generate(
        CONTRACT.read_text(encoding="utf-8"), IMPORTS, wit_name)
    wit = render_wit(events, records, imports)
    frozen.check(HERE, wit)
    outputs = {
        HERE.parent / "sdk/src/abi.rs": render_constants(),
        HERE.parent / "host/src/forward.rs": forwards,
        HERE.parent / "sdk/src/extended.rs": sdk,
        HERE / VERSION / "plugin.wit": wit,
        HERE / VERSION / "events.rs": render_table(events),
        HERE.parent / "host/src/convert.rs": render_convert(events),
    }
    for path in list(outputs):
        if path.suffix == ".rs":
            outputs[path] = subprocess.run(
                ["rustfmt", "--edition", "2024", "--emit", "stdout"],
                input=outputs[path],
                capture_output=True,
                text=True,
                check=True,
            ).stdout
    # Rust include! cannot expand associated items directly. Wrap formatted methods
    # in one macro so the hand-written adapters stay in the same trait impl.
    methods = HERE.parent / "host/src/forward.rs"
    header, body = outputs[methods].split("\n", 1)
    outputs[methods] = header + "\nmacro_rules! forward_imports { () => {\n" + body + "} }\n"
    check = "--check" in sys.argv[1:]
    stale = []
    for path, text in outputs.items():
        if check:
            if not path.exists() or path.read_text(encoding="utf-8") != text:
                stale.append(str(path.relative_to(ROOT)))
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8")
    if stale:
        raise SystemExit("stale generated files: " + ", ".join(stale))
    print(f"{len(events)} events")


if __name__ == "__main__":
    main()
