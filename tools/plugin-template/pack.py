#!/usr/bin/env python3
"""把几台机器各自打的单平台包并成一个，并检查每个平台的库。Python 3.11 以上，只用标准库。
Merge packages built on several machines into one and check the library of each platform.

    python3 pack.py single/*/my_plugin.zip --output-dir release --with README.md --with LICENSE

只看文件头，不加载库，所以在哪台机器上都能检查别的平台的。同样的输入打出同样的包。
Only file headers are read and nothing is loaded, so any machine can check any platform. The same
inputs give the same package, byte for byte.
"""

import sys

if sys.version_info < (3, 11):
    sys.exit("需要 Python 3.11 以上 / Python 3.11 or newer is required")

import argparse
from hashlib import sha256
from pathlib import Path
import re
import stat
from struct import error as Truncated, unpack_from
import tomllib
from zipfile import BadZipFile, ZIP_DEFLATED, ZipFile, ZipInfo
import zlib

ENTRY = b"bamboo_plugin_v1"
# 官方 Linux 服务端按 Ubuntu 22.04（glibc 2.35）编；库要更新的，服主那边就打不开。
# The official Linux server is built on Ubuntu 22.04; a library needing a newer glibc will not open.
GLIBC = (2, 35)
# CPU 在 ELF、PE、Mach-O 里的编号。 / A CPU's number in ELF, PE and Mach-O.
MACHINES = {"x86_64": (62, 0x8664, 0x01000007), "aarch64": (183, 0xAA64, 0x0100000C)}
MANIFEST_LIMIT = 1024 * 1024
LIBRARY_LIMIT = 256 * 1024 * 1024


class Problem(Exception):
    def __init__(self, zh, en):
        super().__init__(f"{zh}\n  {en}")


def library_name(key, target):
    if "windows" in target:
        return f"{key}.dll"
    return f"lib{key}.{'dylib' if 'apple' in target else 'so'}"


def header(data, target):
    """文件格式和 CPU 对不对。返回毛病，没有就是 None。 / What is wrong with the format or CPU, if anything."""
    elf, pe, macho = MACHINES[target.split("-")[0]]
    if "windows" in target:
        at, = unpack_from("<I", data, 60)
        if data[:2] != b"MZ" or data[at:at + 4] != b"PE\0\0":
            return "不是 Windows 的 DLL", "is not a Windows DLL"
        machine, = unpack_from("<H", data, at + 4)
        flags, = unpack_from("<H", data, at + 22)
        if not flags & 0x2000:
            return "是 Windows 程序，不是 DLL", "is a Windows program, not a DLL"
        same = machine == pe
    elif "apple" in target:
        magic, cpu, _, kind = unpack_from("<IIII", data)
        if magic != 0xFEEDFACF or kind not in (6, 8):
            return ("不是单个 CPU 的 macOS 动态库（通用二进制请用 lipo 拆成两份）",
                    "is not a macOS library for one CPU (split universal binaries with lipo)")
        same = cpu == macho
    else:
        if data[:6] != b"\x7fELF\x02\x01" or unpack_from("<H", data, 16)[0] != 3:
            return "不是 Linux 的动态库", "is not a Linux shared library"
        same = unpack_from("<H", data, 18)[0] == elf
    return None if same else ("是给别的 CPU 编的", "was built for another CPU")


def check(data, target):
    """一个库的全部毛病。 / Everything wrong with one library."""
    if target.split("-")[0] not in MACHINES or not re.search("windows|apple|linux", target):
        return [("不认识这个平台，没法检查", "is for a platform this tool does not know")]
    try:
        wrong = header(data, target)
    except Truncated:
        wrong = "文件不完整", "is cut short"
    if wrong:
        return [wrong]
    problems = []
    if "linux-gnu" in target:
        versions = (tuple(map(int, m.groups())) for m in re.finditer(rb"GLIBC_(\d+)\.(\d+)", data))
        needs = max(versions, default=(0, 0))
        if needs > GLIBC:
            problems.append((
                f"要 glibc {needs[0]}.{needs[1]}，比官方服务端的 {GLIBC[0]}.{GLIBC[1]} 新，很多服主打不开。"
                "在 ubuntu-22.04 上编，不要用 ubuntu-latest",
                f"needs glibc {needs[0]}.{needs[1]}, newer than the {GLIBC[0]}.{GLIBC[1]} of the official "
                "server. Build it on ubuntu-22.04, not ubuntu-latest"))
    if ENTRY not in data:
        problems.append((
            "没有导出 bamboo_plugin_v1。Rust 要用 plugin! 或 export_plugin!，C 要在函数前写 BAMBOO_EXPORT",
            "does not export bamboo_plugin_v1. Rust needs plugin! or export_plugin!, C needs "
            "BAMBOO_EXPORT before the function"))
    return problems


def read(archive):
    """一个包里的全部文件。 / Every file of one package."""
    try:
        opened = ZipFile(archive)
    except BadZipFile:
        raise Problem(f"{archive}：不是 zip，或者没下载完", f"{archive}: not a zip, or cut short") from None
    files = {}
    with opened:
        entries = [entry for entry in opened.infolist() if not entry.is_dir()]
        names = [entry.filename for entry in entries]
        if "plugin.toml" not in names:
            if any(name.endswith("/plugin.toml") for name in names):
                raise Problem(f"{archive}：多包了一层文件夹，plugin.toml 要在最外层",
                              f"{archive}: everything sits in an extra folder; plugin.toml must be at the top")
            raise Problem(f"{archive}：里面没有 plugin.toml", f"{archive}: has no plugin.toml")
        for entry in entries:
            name = entry.filename
            parts = name.split("/")
            if ("\\" in name or ":" in name or name in files or any(p in ("", ".", "..") for p in parts)
                    or stat.S_ISLNK(entry.external_attr >> 16)):
                raise Problem(f"{archive}：不能有这样的文件：{name}", f"{archive}: this entry is not allowed: {name}")
            limit = MANIFEST_LIMIT if name == "plugin.toml" else LIBRARY_LIMIT
            if entry.file_size > limit:
                raise Problem(f"{archive}：{name} 太大", f"{archive}: {name} is too large")
            try:
                data = opened.read(entry)
            except (BadZipFile, RuntimeError, zlib.error) as error:
                raise Problem(f"{archive}：{name} 读不出来：{error}", f"{archive}: cannot read {name}: {error}") from None
            files[name] = data if name.startswith("lib/") else unix_lines(data)
    return files


def unix_lines(data):
    """Git 在 Windows 上取出的文字文件是 CRLF，和别的平台的要算一样。
    Git checks text files out with CRLF on Windows; they must equal those from other platforms."""
    try:
        data.decode("utf-8")
    except UnicodeDecodeError:
        return data
    return data if b"\0" in data else data.replace(b"\r\n", b"\n")


def merge(archives):
    """并成一份文件表。返回清单、文件、每个平台的库多大。 / The manifest, files and library sizes by target."""
    files, origin = {}, {}
    for archive in archives:
        for name, data in read(archive).items():
            if files.setdefault(name, data) != data:
                other = origin[name]
                if name.startswith("lib/"):
                    raise Problem(f"{name} 给了两份不一样的：{other}、{archive}",
                                  f"two different copies of {name}: {other} and {archive}")
                raise Problem(f"{name} 在 {other} 和 {archive} 里不一样，两份是不是不同版本编的",
                              f"{name} differs between {other} and {archive}; were they built from different versions?")
            origin.setdefault(name, archive)
    try:
        info = tomllib.loads(files["plugin.toml"].decode("utf-8"))
        key, _ = info["id"], info["version"]
    except (UnicodeDecodeError, tomllib.TOMLDecodeError) as error:
        raise Problem(f"plugin.toml 写错了：{error}", f"plugin.toml is not valid: {error}") from None
    except KeyError as error:
        raise Problem(f"plugin.toml 里少了 {error}", f"plugin.toml has no {error}") from None
    if not isinstance(key, str) or not re.fullmatch(r"[a-z0-9_]+", key):
        raise Problem(f"id 只能有小写字母、数字、下划线：{key}", f"id may hold a-z, 0-9 and underscores only: {key}")
    targets, problems = {}, []
    for name in sorted(files):
        if not name.startswith("lib/"):
            continue
        parts = name.split("/")
        want = library_name(key, parts[1])
        if len(parts) != 3 or parts[2] != want:
            problems.append((name, f"应该叫 lib/<平台>/{want}", f"should be lib/<target>/{want}"))
            continue
        problems += [(name, *problem) for problem in check(files[name], parts[1])]
        targets[parts[1]] = len(files[name])
    if problems:
        raise Problem("\n".join(f"{name}：{zh}" for name, zh, _ in problems),
                      "\n  ".join(f"{name}: {en}" for name, _, en in problems))
    if not targets:
        raise Problem("一个平台的库都没有", "there is no library for any platform")
    return info, files, targets


def write(files, archive):
    archive.parent.mkdir(parents=True, exist_ok=True)
    staged = archive.with_suffix(".new")
    with ZipFile(staged, "w", ZIP_DEFLATED) as out:
        for name in sorted(files, key=lambda name: (name != "plugin.toml", name)):
            entry = ZipInfo(name)  # 时间固定。 / A fixed timestamp.
            entry.create_system = 3
            entry.external_attr = (stat.S_IFREG | 0o644) << 16
            out.writestr(entry, files[name], compress_type=ZIP_DEFLATED)
    staged.replace(archive)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("archives", nargs="+", type=Path, metavar="ZIP")
    parser.add_argument("--output-dir", type=Path, default=Path("release"))
    parser.add_argument("--with", dest="extra", action="append", type=Path, default=[], metavar="FILE",
                        help="一起放进包里的文件，例如 README.md / another file to put into the package")
    args = parser.parse_args()
    try:
        info, files, targets = merge(args.archives)
        for extra in args.extra:
            files.setdefault(extra.name, extra.read_bytes())
        archive = args.output_dir / f"{info['id']}.zip"
        if archive.resolve() in {source.resolve() for source in args.archives}:
            raise Problem(f"输出会盖掉输入：{archive}。换一个 --output-dir",
                          f"the output would replace an input: {archive}. Choose another --output-dir")
        write(files, archive)
    except (OSError, BadZipFile, Problem) as error:
        parser.exit(1, f"{error}\n")
    print(f"{archive}  {info['id']} {info['version']}  {archive.stat().st_size:,} B")
    for target, size in sorted(targets.items()):
        print(f"  {target}  {size:,} B")
    print(f"  sha256 {sha256(archive.read_bytes()).hexdigest()}")


if __name__ == "__main__":
    main()
