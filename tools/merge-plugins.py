#!/usr/bin/env python3
"""Merge the two tested builds of each bundled plugin. Python 3.11+, no native code loaded.

python tools/merge-plugins.py --windows target/win-plugins --linux target/linux-plugins
"""

import argparse
from hashlib import file_digest
from pathlib import Path
import runpy
import stat
from struct import unpack_from
from tempfile import TemporaryDirectory
import tomllib
from zipfile import BadZipFile, ZIP_DEFLATED, ZIP_STORED, ZipFile, ZipInfo

TOOLS = Path(__file__).resolve().parent
WINDOWS = "x86_64-pc-windows-msvc"
LINUX = "x86_64-unknown-linux-gnu"
# Follow the build script's explicit allowlist, never directories or catalog URLs.
IDS = sorted(name.replace("-", "_") for name in runpy.run_path(str(TOOLS / "package-plugins.py"))["BUNDLED"])
MANIFEST_LIMIT = 1024 * 1024
LIBRARY_LIMIT = 64 * 1024 * 1024


def library_path(key, target):
    file = f"{key}.dll" if target == WINDOWS else f"lib{key}.so"
    return f"lib/{target}/{file}"


def check_architecture(data, target):
    # Check the file format and target, independently of the name inside the ZIP.
    if len(data) < 64:
        raise ValueError("truncated native library")
    if target == WINDOWS:
        pe = unpack_from("<I", data, 60)[0]
        if data[:2] != b"MZ" or not 64 <= pe <= len(data) - 26 or data[pe:pe + 4] != b"PE\0\0":
            raise ValueError("expected PE image")
        machine, = unpack_from("<H", data, pe + 4)
        size, flags, magic = unpack_from("<HHH", data, pe + 20)
        if (machine != 0x8664 or not flags & 0x2000 or magic != 0x20B
                or size < 112 or pe + 24 + size > len(data)):
            raise ValueError("expected x86_64 PE32+ DLL")
    elif (data[:7] != b"\x7fELF\x02\x01\x01" or data[7] not in (0, 3)
          or unpack_from("<HHI", data, 16) != (3, 62, 1)):
        raise ValueError("expected x86_64 little-endian ELF shared object")


def read_build(directory, key, target):
    archive = directory / f"{key}.zip"
    library = library_path(key, target)
    limits = {"plugin.toml": MANIFEST_LIMIT, library: LIBRARY_LIMIT}
    if archive.stat().st_size > sum(limits.values()) + 1024 * 1024:
        raise ValueError(f"{archive}: oversized ZIP")
    with ZipFile(archive) as zipped:
        entries = zipped.infolist()
        if len(entries) != len(limits) or {i.orig_filename for i in entries} != limits.keys():
            raise ValueError(f"{archive}: expected only plugin.toml and {library}, once each")
        for entry in entries:
            if (entry.flag_bits & 1 or entry.compress_type not in (ZIP_STORED, ZIP_DEFLATED)
                    or stat.S_IFMT(entry.external_attr >> 16) not in (0, stat.S_IFREG)
                    or not 0 < entry.file_size <= limits[entry.filename]):
                raise ValueError(f"{archive}: invalid entry {entry.filename}")
        manifest = zipped.read("plugin.toml").replace(b"\r\n", b"\n")
        info = tomllib.loads(manifest.decode("utf8"))
        if (info.get("id") != key or type(info.get("abi")) is not int or info["abi"] != 1
                or not all(isinstance(info.get(k), str) and info[k].strip() for k in ("name", "version"))):
            raise ValueError(f"{archive}: wrong ID, ABI or incomplete plugin.toml")
        data = zipped.read(library)
        check_architecture(data, target)
        return manifest, data


def merge(windows, linux, output):
    expected = {f"{key}.zip" for key in IDS}
    for directory in (windows, linux):
        files = list(directory.iterdir())
        if ({file.name for file in files} != expected
                or any(file.is_symlink() or not file.is_file() for file in files)):
            raise ValueError(f"{directory}: expected exactly {sorted(expected)}")
        if output.resolve() == directory.resolve():
            raise ValueError("output must be separate from both inputs")
    output.mkdir(parents=True, exist_ok=True)
    for file in output.iterdir():
        if file.name not in expected | {"SHA256SUMS"} or not file.is_file() or file.is_symlink():
            raise ValueError(f"unexpected output file: {file}")

    # Stage the whole set first; a bad final input must not replace good output.
    with TemporaryDirectory(dir=output) as temp:
        stage = Path(temp)
        sums = []
        for key in IDS:
            manifest, dll = read_build(windows, key, WINDOWS)
            other, so = read_build(linux, key, LINUX)
            if manifest != other:
                raise ValueError(f"{key}: Windows and Linux plugin.toml differ")
            dest = stage / f"{key}.zip"
            with ZipFile(dest, "w") as zipped:
                for path, data in (("plugin.toml", manifest), (library_path(key, WINDOWS), dll),
                                   (library_path(key, LINUX), so)):
                    entry = ZipInfo(path)  # Fixed timestamp for reproducible archives.
                    entry.create_system = 3
                    entry.external_attr = (stat.S_IFREG | 0o644) << 16
                    zipped.writestr(entry, data, compress_type=ZIP_DEFLATED)
            with dest.open("rb") as file:
                sums.append(f"{file_digest(file, 'sha256').hexdigest()}  {dest.name}\n")
        (stage / "SHA256SUMS").write_text("".join(sums), encoding="ascii", newline="\n")
        for file in [*sorted(expected), "SHA256SUMS"]:
            (stage / file).replace(output / file)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--windows", type=Path, required=True)
    parser.add_argument("--linux", type=Path, required=True)
    parser.add_argument("--output-dir", type=Path, default=TOOLS.parent / "target/native-plugins")
    args = parser.parse_args()
    try:
        merge(args.windows, args.linux, args.output_dir)
    except (OSError, BadZipFile, ValueError) as exc:
        parser.exit(1, f"{exc}\n")
    print(f"Merged {len(IDS)} native plugins and wrote SHA256SUMS in {args.output_dir}")


if __name__ == "__main__":
    main()
