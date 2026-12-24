"""已发布的组件契约不许变，新版本里同名的东西也不许变。
Released component contracts never change, and neither do the same names in a later version.

用旧 SDK 编出来的组件按名字找导入、按结构比记录，改一个字段就装不上。
A component built with an older SDK finds imports by name and compares records by structure, so
one changed field keeps it from loading.
"""
import hashlib
import re

# 发布过的版本和 `plugin.wit` 的 SHA-256。发布新版本时加一行。
# Released versions with the SHA-256 of their `plugin.wit`. Add a line when releasing one.
RELEASED = {
    "1.3.0": "0d878ef2a0d53df7e459c7ad8a28b1cf59ad9eff3f4a0541c1f6879ae87dcdd3",
}

# 1.4 在旧事件和权限查询末尾加的字段。旧记录原样留着，新的叫 `-v2`。
# Fields 1.4 appends to older events and the permission query. The old record stays and the new one is named `-v2`.
ADDED = {
    "UseEntity": ("target",),
    "PlayerTeleport": ("cause", "reserved"),
    "PlayerDeath": ("attacker", "attacker_uuid"),
    "PlayerTrade": ("user",),
    "ContainerOpen": ("dimension", "pos", "container", "entity"),
    "ContainerClose": ("dimension", "pos", "reserved", "entity"),
    "PermissionSubject": ("dimension",),
}


def parse(text):
    text = " ".join(re.sub(r"//[^\n]*", "", text).split())
    squash = lambda s: re.sub(r"\s*,?\s*([(){}<>:,])\s*", r"\1", s)
    records = {m[1]: squash(m[2]) for m in re.finditer(r"record (%?[\w-]+) \{(.*?)\}", text)}
    calls = {(m[1], m[2]): squash(m[3])
             for m in re.finditer(r"(import|export) (%?[\w-]+): func(.*?);", text)}
    return records, calls


def check(here, current):
    records, calls = parse(current)
    problems = []
    for version, digest in RELEASED.items():
        data = (here / version / "plugin.wit").read_bytes().replace(b"\r\n", b"\n")
        if hashlib.sha256(data).hexdigest() != digest:
            problems.append(f"{version}/plugin.wit was released and must not change")
        old_records, old_calls = parse(data.decode())
        problems += [f"record {name} differs from {version}"
                     for name, body in old_records.items() if records.get(name) != body]
        for (kind, name), signature in old_calls.items():
            now = calls.get((kind, name))
            # 导出换成 `-v2` 的记录时，宿主两种都收。 / The host takes both forms of a `-v2` export.
            if now != signature and not (kind == "export" and now and now.replace("-v2,", ",") == signature):
                problems.append(f"{kind} {name} differs from {version}")
    if problems:
        raise SystemExit("\n".join(problems))
