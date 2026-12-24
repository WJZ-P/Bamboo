"""Generate value-only component imports, native forwarding and typed Rust calls.

Existing hand-written adapters handle operations with borrowed views, lists and callbacks.
Refuse an unmapped type or a duplicate so new HostTable entries cannot silently drift.
"""
import re

import frozen
import pending

SCALAR = {"Handle": "u64", "u64": "u64", "u32": "u32", "u16": "u16", "u8": "u8",
          "i64": "s64", "i32": "s32", "f32": "f32", "f64": "f64", "bool": "bool"}
VIEW = {"Food": "FoodView", "Experience": "XpView", "AttributeModifier": "ModifierValue",
        "EntityBounds": "CollisionBounds",
        # 函数和记录在 WIT 的 world 里不能同名。 / A function and a record cannot share a name in a world.
        "PlayerView": "PlayerPose", "BlockInfo": "BlockFacts", "DimensionInfo": "DimensionDetails",
        "StructureInfo": "StructureDetails", "ServerMetrics": "ServerHealth", "SenderInfo": "CommandSource"}
RECORDS = ("Velocity AttackTarget EntityHit AttributeInfo AttributeModifier EntityBounds DamageInfo "
           "NavigationInfo GoalInfo ClockInfo WeatherInfo BorderInfo AccountInfo PermissionSubject").split()
BOOL_OUT = set("entity_ai is_grounded can_navigate_to is_hidden_from is_hidden_by_me "
               "plugin_enabled can_afford player_channel is_free".split())
BOOL_IN = {"json", "paused", "enabled"}
# 1.4 的记录，去掉 `size` 和 `reserved`。 / Records of 1.4, without `size` and `reserved`.
NEW_RECORDS = ("PlayerView PlayerRef SpawnPoint ParticlePoint BlockWrite DamageSpec BlockHit WindowSlot "
               "WindowEdit WindowSpec Offer DimensionInfo BlockInfo StructureInfo PlaceSpec ChunkTicket "
               "ServerMetrics AccountRow SenderInfo").split()
# 只取 0 和 1 的字段和参数。 / Fields and arguments that only hold 0 or 1.
BOOL_FIELDS = {"has_ceiling", "has_skylight", "persist"}
BOOL_ARGS = {"allowed", "flying", "forced", "reset", "required", "persist", "sees", "save"}
# 「不动」写成 `none`。 / "Leave alone" becomes `none`.
OPTIONAL_FIELDS = {("BlockWrite", "state")}
# 每次都要扫一片、解一份数据的，算进一次回调的 64 次查询里。
# Those that scan a box or decode data count towards the 64 queries of one callback.
QUERIES = set("raycast_block is_free block_entities_in capture_structure decode_structure encode_structure "
              "fill_blocks write_blocks set_biome entity_data merge_entity_data capture_player "
              "restore_player".split())
# 一整个玩家、实体或结构，比一般的参数大得多。 / Whole players, entities or structures are far larger.
LARGE = {"restore_player", "spawn_entity_data", "merge_entity_data", "decode_structure"}
# 结构模板和离线存档的句柄记在拿到它的实例名下，见 `state.rs` 的 `Held`：拿到的、用过的、放掉的。
# Handles of structures and offline saves are noted under the instance that got them, see `Held` in
# `state.rs`: those handed out, used and freed.
HELD = {"capture_structure": "structures.gained(out)", "decode_structure": "structures.gained(out)",
        "encode_structure": "structures.used(structure)", "structure_info": "structures.used(structure)",
        "free_structure": "structures.freed(structure)", "close_player": "saves.freed(data)"}
# 做完时交来一个要记账的句柄的。 / Those whose completion hands over a handle to note.
DONE = {"open_player": "opened"}
# 收玩家句柄、也收存档句柄的。 / Those taking a player's handle or a save's.
SAVES = {"capture_player", "restore_player"}
BYTE_RESULTS = {"item_encode", "capture_player", "entity_data", "encode_structure"}
# Interfaces whose shapes cannot be expressed by a simple out-pointer transformation.
MANUAL = {
    "permission_node": "node: string, level: u8",
    "permission_provider": "user: u64",
    "permission_tree": "scope: u8, nodes: list<command-tree-node>, names: list<string>",
    "register_channel": "channel: string",
    "run_async": "user: u64",
    "add_goal": "entity: u64, priority: u8, interval: u32, user: u64",
    "open_chest": "player: u64, title: string, slots: list<u64>, user: u64",
    "entities_in": "area: area, entity-type: s32",
    "count_items": "target: data-target, sample: u64",
    "roll_loot": "table: string, at: location, killer: u64, tool: u64, seed: u64",
    "open_window": "player: u64, spec: window-spec",
    "write_area": "area: area, states: list<option<u64>>, edit: u32",
    "place_structure": "structure: u64, spec: place-spec, user: u64",
    "acquire_chunk_ticket_at": "dim: u64, x: s32, z: s32, radius: s32, level: u8, persist: bool",
    "when_loaded": "dim: u64, x: s32, z: s32, radius: s32, timeout: u32, hold: bool, user: u64",
    "listen_in": "kind: u16, priority: u8, %flags: u8, user: u64",
    "on_islands_merged": "slot: u64, user: u64",
    "currency_top": "name: string, offset: u32, limit: u32",
    "provide_call": "name: string, version: u32, user: u64",
    "set_name_tag": "player: u64, tag: option<name-tag>",
    "run_command": "as-player: u64, level: u8, line: string, user: option<u64>",
    "permission_node_at": "index: u32",
    "override_command": "root: string",
    "last_error": "",
    "read_chunk": "dim: u64, x: s32, z: s32, %flags: u32, user: u64",
    "watch_blocks": "causes: u32",
}
SPECIAL_RESULT = {"open_chest": "s32", "entities_in": "list<entity-subject>", "count_items": "item-stock",
                  "roll_loot": "list<u64>", "open_window": "s32", "write_area": "u32",
                  "when_loaded": "u64", "acquire_chunk_ticket_at": "u64", "currency_top": "list<account-row>",
                  "permission_node_at": "permission-entry", "last_error": "string"}
COMMENTS = {
    "write_area": "`none` 是不动。 / `none` leaves a cell alone.",
    "when_loaded": "`hold` 时返回票号，用完自己放；不要就是 0。 / With `hold` the ticket is yours to "
                   "release; otherwise 0.",
    "place_structure": "带 `PLACE_NOW`（8）时当场写完，没有回调。 / With `PLACE_NOW` (8) it is done on "
                       "return and nothing calls back.",
    "listen_in": "只在 `load` 里。 / During `load` only.",
    "on_islands_merged": "只在 `load` 里，走 `on-islands-merged`。 / During `load` only; calls `on-islands-merged`.",
    "provide_call": "走 `on-service-call`。组件的实例都在忙时，调用方收到 10（BUSY）。 / Calls "
                    "`on-service-call`. The caller gets 10 (BUSY) while every instance is busy.",
    "set_name_tag": "`none` 撤掉自己这一层；字段是 `none` 的不管。 / `none` removes your layer; a field that is "
                    "`none` is left alone.",
    "chat_recipients": "发送者总收得到。 / The sender always receives it.",
    "deny_login_json": "`on-pre-login` 和 `on-login-verdict` 里。写了就是拒绝。 / In `on-pre-login` and "
                       "`on-login-verdict`; writing one denies the login.",
    "reply": "只在命令回调里，`text` 是 JSON。 / In command callbacks only; `text` is JSON.",
    "sender_info": "只在命令回调里。 / In command callbacks only.",
    "run_command": "`as-player` 是 0 时用控制台身份。给了 `user` 时做完来一次 `on-task(结果值, user)`。 / As the "
                   "console when `as-player` is 0. With `user`, `on-task(result, user)` follows once it ran.",
    "override_command": "只在 `load` 里，先登记这条命令。 / During `load` only, after registering the command.",
    "last_error": "这次回调里的，组件宿主自己拒绝的也算；没有是 4（NOT_FOUND）。 / Within this callback, refusals of "
                  "the component host included; 4 (NOT_FOUND) if none.",
    "open_player": "句柄从 `on-task` 的 `player` 来，没来过的进 `on-retired`。记着它的实例出了错，宿主替它存好关掉。 / "
                   "The handle comes as `player` of `on-task`; `on-retired` for someone unknown. If the "
                   "instance holding it fails, the host saves and closes it.",
    "read_chunk": "走 `on-chunk`。 / Answers through `on-chunk`.",
    "watch_blocks": "只在 `load` 里。 / During `load` only.",
    "world_directory": "组件打不开文件，自己的数据用 `kv-*`。 / Components cannot open files; use `kv-*`.",
}
# 组件 SDK 里手写的，见 `sdk/src/api/`。 / Written by hand in the guest SDK, see `sdk/src/api/`.
SDK_MANUAL = set("""
item_encode item_decode raycast_entity entity_target
player_view set_flight title_json set_sidebar show_experience send_resource_pack remove_resource_pack
restore_player set_entity_rotation spawn_entity_data entity_data merge_entity_data raycast_block mount
teleport particles_at sound_at capture_structure paint_map send_map write_blocks
give_item take_items drop_item event_weapon event_item_copy set_event_item_copies event_grid
set_event_result set_event_vector window_item set_window_slots close_window open_merchant
set_event_sign_lines deny_login_json reply refresh_commands open_player close_player regenerate_chunk
""".split())
# Names shared with native convenience methods.
NAMES = {"chat_replace": "replace_chat", "chat_decorate": "decorate_chat",
         "chat_decorate_inline": "decorate_chat_inline", "tab_header_footer": "set_tab_header_footer",
         "tab_display_name": "set_tab_display_name"}
IN_CAST = {"Uuid": "uuid", "DataTarget": "target", "BlockPos": "pos", "Location": "location", "Area": "area"}
OUT_CAST = {"Uuid": "convert::uuid", "Location": "convert::location", "EntitySubject": "convert::subject",
            "BlockPos": "convert::pos", "Item": "convert::item", "MobEffect": "convert::effect",
            "DataTarget": "convert::data_target"}
# 回调用的和组件自己的数据，原生接口里没有。 / Callback helpers and a component's own data; not native.
HELPERS = {"add-suggestion", "network-reply", "kv-get", "kv-set", "kv-remove", "kv-add", "kv-swap", "kv-list"}
# 1.3 的最后一个函数。 / The last function of 1.3.
LAST_1_3 = "currency_supply"
GENERATED = "// Generated by wit/generate.py from HostTable. Do not edit.\n"


def visible(fields):
    """不给组件看的字段去掉。 / Drop the fields a component has no use for."""
    return [(name, ty) for name, ty in fields if not re.fullmatch(r"size|reserved\d*", name)]


def record(name):
    return re.sub(r"(?<!^)(?=[A-Z])", "-", VIEW.get(name, name)).lower()


def rust(ty, sdk=False):
    """宿主导入的参数和结果，或组件 SDK 的。 / Types of a host import or of the guest SDK."""
    kind = ty[0] if isinstance(ty, tuple) else None
    if kind == "list":
        inner = rust(ty[1], sdk)
        return f"&[{inner}]" if sdk else f"Vec<{inner}>"
    if kind == "rows":
        return f"Vec<{rust(ty[1], sdk)}>"
    if kind == "option":
        return f"Option<{rust(ty[1], sdk)}>"
    if ty == "Handle":
        return "u64"
    if ty in SCALAR:
        return ty
    if ty == "Str":
        return "&str" if sdk else "String"
    if ty == "Bytes":
        return "&[u8]" if sdk else "Vec<u8>"
    return ("bindings::" if sdk else "wit::") + VIEW.get(ty, ty)


def fields(src, name):
    body = src.split(" " + name + " {", 1)[1].split("});", 1)[0]
    found = pending.keep(name, re.findall(r"^\s*(\w+): ([^,\n]+),", body, re.M))
    if name not in NEW_RECORDS:
        return found
    return [(k, "bool" if k in BOOL_FIELDS else ("option", ty) if (name, k) in OPTIONAL_FIELDS else ty)
            for k, ty in visible(found)]


def wit_type(ty):
    if isinstance(ty, tuple):
        return f"{'option' if ty[0] == 'option' else 'list'}<{wit_type(ty[1])}>"
    return {"Str": "string", "Bytes": "list<u8>"}.get(ty, SCALAR.get(ty, record(ty)))


def forward_in(src, var, ty):
    if ty == "bool":
        return f"u8::from({var})"
    if ty in SCALAR or ty == "Str":
        return var
    if ty == "Bytes":
        return f"abi::Bytes::borrowed(&{var})"
    if ty in IN_CAST:
        return f"self::{IN_CAST[ty]}({var})"
    if isinstance(ty, tuple) and ty[0] == "option" and ty[1] == "Handle":
        return f"{var}.unwrap_or(abi::BLOCK_UNCHANGED)"
    known = fields(src, ty)
    raw = re.findall(r"^\s*(\w+): ", src.split(" " + ty + " {", 1)[1].split("});", 1)[0], re.M)
    parts = [f"{k}:{forward_in(src, f'{var}.{k}', t)}" for k, t in known]
    if "size" in raw:
        parts.append(f"size: size_of::<abi::{ty}>() as u32")
    if len(parts) < len(raw):
        parts.append("..Default::default()")
    return "abi::" + ty + "{" + ",".join(parts) + "}"


def forward_out(src, var, ty):
    if ty == "bool":
        return f"{var}!=0"
    if ty in SCALAR:
        return var
    if ty in OUT_CAST:
        return f"{OUT_CAST[ty]}({var})"
    if ty not in RECORDS and ty not in NEW_RECORDS:
        raise ValueError(f"cannot return {ty}")
    parts = [f"{k}:" + forward_out(src, f"{var}.{k}", t) for k, t in fields(src, ty)]
    return rust(ty) + "{" + ",".join(parts) + "}"


def closure(var, cast, prefix, body):
    return prefix + cast if cast else f"|{var}|{body}"


def shape(name, proto, new):
    """把 C 的参数分成输入、输出和怎么写回。
    Split the C arguments into inputs, the output and how it is written.

    输入是 (参数名, 类型)，写法里记下每个 C 参数怎么来。 / Inputs are (name, type); the plan says
    where each C argument comes from.
    """
    raw = [arg.strip().split(": ") for arg in proto.split(",") if arg.strip()]
    args, plan, out, mode = [], [], None, None
    at = 0
    while at < len(raw):
        key, ty = raw[at]
        follow = raw[at + 1][0] if at + 1 < len(raw) else ""
        if ty.startswith("*mut "):
            if out:
                raise ValueError(f"multiple outputs: {name}")
            out = ty[5:]
            mode = "sized" if follow == "size" else "rows" if follow == "capacity" else "one"
            plan.append((mode, key, out))
            at += {"sized": 2, "rows": 3, "one": 1}[mode]
        elif ty.startswith("*const ") and (follow == "count" or follow.endswith("_count")):
            args.append((key, ("list", ty[7:])))
            plan.append(("list", key, ty[7:]))
            at += 2
        elif ty.startswith("*const "):
            spec = ty[7:]
            sized = spec in NEW_RECORDS and spec.endswith("Spec")
            args.append((key, spec if sized else ("option", spec)))
            plan.append(("record" if sized else "option", key, spec))
            at += 1
        elif key == "user" and at + 2 < len(raw) and "TaskFn" in raw[at + 1][1]:
            args.append((key, ty))
            plan.append(("receipt", key, ty))
            at += 3
        else:
            flag = ty == "u8" and (key in BOOL_IN or new and key in BOOL_ARGS)
            ty = "bool" if flag else ty
            args.append((key, ty))
            plan.append(("value", key, ty))
            at += 1
    return args, plan, out, mode


def generate(src, static, wit_name):
    types = []
    for name in RECORDS:
        whole = fields(src, name)
        added = frozen.ADDED.get(name, ())
        for label, shown in [("", [f for f in whole if f[0] not in added])] + [("-v2", whole)] * bool(added):
            fields_wit = [f"{wit_name(k)}: {wit_type(t)}" for k, t in shown]
            types.append(f"    record {record(name)}{label} {{ {', '.join(fields_wit)} }}")
    types += ["", "    // 1.4"]
    for name in NEW_RECORDS:
        if name == "WindowSpec":
            types.append("    record window-spec { title: string, kind: u8, %flags: u8, "
                         "slots: list<window-slot>, user: u64 }")
            continue
        fields_wit = [f"{wit_name(k)}: {wit_type(t)}" for k, t in fields(src, name)]
        types.append(f"    record {record(name)} {{ {', '.join(fields_wit)} }}")
    types.append("    record item-stock { count: s32, room: s32 }")
    types.append("    record name-tag { prefix: option<string>, suffix: option<string>, color: option<u8>, "
                 "visibility: option<u8>, collision: option<u8>, see-invisible: option<bool> }")
    types.append("    record permission-entry { name: string, level: u8 }")
    types.append("    record kv-entry { key: string, value: list<u8> }")
    native = [GENERATED]
    sdk = [GENERATED]
    imports = []
    table = src.split("HostTable {", 1)[1].split("});", 1)[0]
    existing = set(re.findall(r"import ([\w-]+):", static)) - HELPERS
    waiting = pending.FUNCTIONS | pending.NEVER
    passed_1_3 = False
    for doc, name, callback in re.findall(r"/// ([^\n]+)\n\s+(\w+): Option<(\w+)>", table):
        if name in waiting:
            waiting.remove(name)
            continue
        wire = "entity-subject-of" if name == "entity_subject" else name.replace("_", "-")
        if wire in existing:
            existing.remove(wire)
            continue
        new = passed_1_3
        passed_1_3 |= name == LAST_1_3
        if new:
            note = COMMENTS.get(name)
            imports.append(f"    /// {doc}" + (f"\n    /// {note}" if note else ""))
        if name in MANUAL:
            args = MANUAL[name]
            result = SPECIAL_RESULT.get(name, "_")
            imports.append(f"    import {wire}: func({args}) -> result<{result}, s32>;")
            continue

        proto = re.search(r"\b" + callback + r"\((.*?)\) -> Status", src, re.S)[1]
        args, plan, out, mode = shape(name, proto, new)
        if name in BOOL_OUT:
            assert out == "u8"
            out = "bool"
        byte_result = out == "ByteBuffer" or name in BYTE_RESULTS
        text_result = out == "TextBuffer" and not byte_result
        result = ("list<u8>" if byte_result else "string" if text_result else
                  wit_type(("rows", out)) if mode == "rows" else wit_type(out) if out else "_")
        signature = ", ".join(f"{wit_name(k)}: {wit_type(t)}" for k, t in args)
        imports.append(f"    import {wire}: func({signature}) -> result<{result}, s32>;")

        def result_ty(sdk=False):
            return ("Vec<u8>" if byte_result else "String" if text_result else
                    rust(("rows", out), sdk) if mode == "rows" else rust(out, sdk) if out else "()")

        params = ", ".join(f"{k}: {rust(t)}" for k, t in args)
        native.append(f"fn {name}(&mut self,{params})->Done<{result_ty()}>{{")
        # `load` 里也能问的只有这一个。 / The only one that also answers during `load`.
        phase = "self.tables(false)?" if name == "world_directory" else "self.run()?"
        native.append(f"let f=entry!({phase}, {name});")
        if name in SAVES:
            native.append("self.save(player)?;")
        if name in QUERIES or name in {"can_navigate_to", "navigate_to", "return_home", "raycast_entity",
                                       "read_block_entity", "write_block_entity", "open_currency"}:
            native.append("self.charge_query()?;")
        call = []
        for how, k, t in plan:
            if how == "value":
                if t == "Str":
                    native.append(f"let {k}=self.text(&{k})?;")
                if t == "Bytes":
                    native.append(f"self.{'large' if name in LARGE else 'short'}({k}.len())?;")
                if t == "DataTarget":
                    native.append(f"let {k}=self.target({k})?;")
                    call.append(k)
                else:
                    call.append(forward_in(src, k, t))
            elif how == "list":
                if t == "Str":
                    native.append(f"let {k}=self.texts(&{k})?;")
                else:
                    native.append(f"let {k}=self.rows({k})?;")
                    if t != "Handle":
                        native.append(f"let {k}:Vec<_>={k}.into_iter().map(|v|{forward_in(src, 'v', t)}).collect();")
                call += [f"list_ptr(&{k})", f"{k}.len() as u32"]
            elif how == "option":
                native.append(f"let {k}={k}.map({closure('v', IN_CAST.get(t), 'self::', forward_in(src, 'v', t))});")
                call.append(f"{k}.as_ref().map_or(std::ptr::null(),std::ptr::from_ref)")
            elif how == "record":
                native.append(f"let {k}={forward_in(src, k, t)};")
                call.append(f"&{k}")
            elif how == "receipt":
                call += ["user", f"Some(host::{DONE.get(name, 'task')})", "Some(host::retired)"]
            elif byte_result or text_result:
                call.append("out")
            elif how == "rows":
                call += ["out", "capacity", "count"]
            else:
                call.append("&mut out")
                if how == "sized":
                    call.append(f"size_of::<abi::{t}>() as u32")
        native_call = f"f({','.join(call)})"
        note = f"self.shared.{HELD[name].replace('(', '(self.id,', 1)};" if name in HELD else ""
        if byte_result or text_result:
            helper = "block_buffer" if out == "ByteBuffer" else "buffer"
            native.append(f"let bytes=self.native(|| {helper}(|out|unsafe{{{native_call}}}))?;")
            native.append(note)
            native.append("String::from_utf8(bytes).map_err(|_|INVALID)" if text_result else "Ok(bytes)")
        elif mode == "rows":
            native.append(f"let out=self.native(||list(|out,capacity,count|unsafe{{{native_call}}}))?;")
            native.append("Ok(out)" if out == "Handle" else
                          "Ok(out.into_iter()"
                          f".map({closure('out', OUT_CAST.get(out), '', forward_out(src, 'out', out))}).collect())")
        elif any(how == "receipt" for how, _, _ in plan):
            native.append(f"self.receipt(user,|user|unsafe{{{native_call}}})")
        elif out:
            # 1.4 的结果写明类型，字段多的记录靠 `Default` 推不出来。
            # Spell the type of 1.4 results out where inference has nothing to go by.
            native.append("let mut out=Default::default();")
            native.append(f"done(self.native(||unsafe{{{native_call}}}))?;")
            native.append(note)
            native.append("Ok(" + forward_out(src, "out", out) + ")")
        else:
            native.append(f"done(self.native(||unsafe{{{native_call}}}))" + (f"?;{note}Ok(())" if note else ""))
        native.append("}")

        if name in SDK_MANUAL:
            continue
        params = ", ".join(f"{k}: {rust(t, True)}" for k, t in args)
        call = []
        for k, t in args:
            if t == ("list", "Str"):
                raise ValueError(f"write {name} by hand in the guest SDK")
            call.append(k)
        sdk.append(f"/// {doc}\npub fn {NAMES.get(name, name)}({params})->Result<{result_ty(True)},Status>{{"
                   f"ok(bindings::{name}({', '.join(call)}))}}")
    if waiting:
        raise ValueError(f"pending functions missing from HostTable: {sorted(waiting)}")
    carried = table.count("Option<") - len(pending.FUNCTIONS | pending.NEVER)
    written = sum(line.startswith("    import ") for line in "\n".join(imports).split("\n"))
    if existing or written + len(re.findall(r"import [\w-]+:", static)) - len(HELPERS) != carried:
        raise ValueError(f"unmatched host imports: {existing}")
    return "\n".join(types), "\n".join(imports), "\n".join(native), "\n".join(sdk)
