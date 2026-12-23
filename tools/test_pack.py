"""Offline checks for tools/plugin-template/pack.py. No fixture library is ever executed."""

from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import unittest
from zipfile import ZipFile

PACK = Path(__file__).resolve().parent / "plugin-template/pack.py"
ENTRY = b"\0bamboo_plugin_v1\0"
MANIFEST = 'id = "shop"\nname = "Shop"\nversion = "1.2.0"\nabi = 1\n'
LINUX, WINDOWS, MAC = "x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc", "aarch64-apple-darwin"


def dll(machine=0x8664, flags=0x2002, entry=ENTRY):
    data = bytearray(256)
    data[:2] = b"MZ"
    struct.pack_into("<I", data, 60, 128)
    struct.pack_into("<4sH", data, 128, b"PE\0\0", machine)
    struct.pack_into("<H", data, 150, flags)
    return bytes(data) + entry


def elf(machine=62, kind=3, needs=b"GLIBC_2.35", entry=ENTRY):
    data = bytearray(64)
    data[:7] = b"\x7fELF\x02\x01\x01"
    struct.pack_into("<HH", data, 16, kind, machine)
    return bytes(data) + b"\0GLIBC_2.2.5\0" + needs + entry


def dylib(cpu=0x0100000C, kind=6, magic=0xFEEDFACF):
    return struct.pack("<IIII", magic, cpu, 0, kind) + bytes(32) + ENTRY


class PackTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.count = 0

    def package(self, files):
        self.count += 1
        path = self.root / f"in{self.count}" / "shop.zip"
        path.parent.mkdir()
        with ZipFile(path, "w") as out:
            for name, data in files.items():
                out.writestr(name, data)
        return path

    def single(self, target, data, manifest=MANIFEST):
        name = "shop.dll" if target == WINDOWS else "libshop.dylib" if target == MAC else "libshop.so"
        return self.package({"plugin.toml": manifest, f"lib/{target}/{name}": data})

    def run_pack(self, *archives, output="out", extra=()):
        command = [sys.executable, "-X", "utf8", PACK, *archives, "--output-dir", self.root / output, *extra]
        return subprocess.run(command, capture_output=True, encoding="utf-8")

    def refuses(self, text, *archives):
        result = self.run_pack(*archives)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn(text, result.stderr)
        self.assertNotIn("Traceback", result.stderr)
        self.assertFalse((self.root / "out").exists())

    def test_merges_platforms_into_the_same_bytes_every_time(self):
        readme = self.root / "README.md"
        readme.write_text("read me", encoding="utf-8")
        parts = [self.single(LINUX, elf()), self.single(WINDOWS, dll(), MANIFEST.replace("\n", "\r\n")),
                 self.single(MAC, dylib())]
        first = self.run_pack(*parts, extra=("--with", readme))
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(self.run_pack(*reversed(parts), output="again", extra=("--with", readme)).returncode, 0)
        self.assertEqual((self.root / "out/shop.zip").read_bytes(), (self.root / "again/shop.zip").read_bytes())
        with ZipFile(self.root / "out/shop.zip") as merged:
            self.assertEqual(merged.namelist(), [
                "plugin.toml", "README.md", f"lib/{MAC}/libshop.dylib", f"lib/{WINDOWS}/shop.dll",
                f"lib/{LINUX}/libshop.so"])
            self.assertEqual(merged.read("plugin.toml").decode(), MANIFEST)
            self.assertEqual(merged.read(f"lib/{WINDOWS}/shop.dll"), dll())

    def test_text_files_checked_out_on_windows_are_the_same_files(self):
        text, binary = "datapack/data/shop/function/hello.mcfunction", "datapack/data/shop/structure/a.nbt"
        extra = {text: "say hi\nsay bye\n", binary: b"\x1f\x8b\r\n\n"}
        linux = self.package({"plugin.toml": MANIFEST, f"lib/{LINUX}/libshop.so": elf(), **extra})
        extra[text] = extra[text].replace("\n", "\r\n")
        windows = self.package({"plugin.toml": MANIFEST, f"lib/{WINDOWS}/shop.dll": dll() + b"\r\n", **extra})
        for order in ([linux, windows], [windows, linux]):
            result = self.run_pack(*order)
            self.assertEqual(result.returncode, 0, result.stderr)
            with ZipFile(self.root / "out/shop.zip") as merged:
                self.assertEqual(merged.read(text), b"say hi\nsay bye\n")
                self.assertEqual(merged.read(binary), extra[binary])
                self.assertEqual(merged.read(f"lib/{WINDOWS}/shop.dll"), dll() + b"\r\n")

    def test_libraries_that_will_not_open_are_named(self):
        for target, data, text in [
            (LINUX, elf(needs=b"GLIBC_2.39"), "glibc 2.39"),
            (LINUX, elf(machine=183), "another CPU"),
            (LINUX, elf(kind=2), "not a Linux shared library"),
            (LINUX, dll(), "not a Linux shared library"),
            (LINUX, elf()[:17], "cut short"),
            (LINUX, elf(entry=b""), "BAMBOO_EXPORT"),
            (WINDOWS, dll(entry=b""), "BAMBOO_EXPORT"),
            (WINDOWS, dll(machine=0xAA64), "another CPU"),
            (WINDOWS, dll(flags=2), "not a DLL"),
            (WINDOWS, elf(), "not a Windows DLL"),
            (MAC, dylib(cpu=0x01000007), "another CPU"),
            (MAC, dylib(magic=0xBEBAFECA), "lipo"),
            ("riscv64gc-unknown-linux-gnu", elf(), "does not know"),
        ]:
            with self.subTest(target=target, text=text):
                self.refuses(text, self.single(target, data))

    def test_packages_that_do_not_belong_together_are_refused(self):
        linux = self.single(LINUX, elf())
        self.refuses("different versions", linux, self.single(WINDOWS, dll(), MANIFEST.replace("1.2.0", "1.3.0")))
        self.refuses("two different copies", linux, self.single(LINUX, elf() + b"x"))
        self.refuses("no library", self.package({"plugin.toml": MANIFEST}))
        self.refuses("should be lib/<target>/libshop.so",
                     self.package({"plugin.toml": MANIFEST, f"lib/{LINUX}/shop.so": elf()}))
        self.refuses("extra folder", self.package({"shop/plugin.toml": MANIFEST}))
        self.refuses("has no plugin.toml", self.package({"readme": "x"}))
        self.refuses("has no 'version'", self.single(LINUX, elf(), 'id = "shop"'))
        self.refuses("is not valid", self.single(LINUX, elf(), "id = ["))
        self.refuses("not allowed", self.package({"plugin.toml": MANIFEST, "../evil": "x"}))
        broken = self.root / "broken.zip"
        broken.write_bytes(b"PK")
        self.refuses("not a zip", broken)
        self.refuses("No such file", self.root / "gone.zip")

    def test_the_input_is_never_replaced(self):
        linux = self.single(LINUX, elf())
        before = linux.read_bytes()
        self.assertEqual(self.run_pack(linux, output=linux.parent.name).returncode, 1)
        self.assertEqual(linux.read_bytes(), before)


if __name__ == "__main__":
    unittest.main()
