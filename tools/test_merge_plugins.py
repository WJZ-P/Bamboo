"""Offline checks for merge-plugins.py. No fixture library is ever executed."""

import hashlib
from pathlib import Path
import runpy
import struct
import tempfile
import unittest
import warnings
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]
merge = runpy.run_path(str(ROOT / "tools/merge-plugins.py"))["merge"]
IDS = ("bamboo_essentials", "bamboo_lands", "bamboo_menus", "bamboo_welcome", "wasm_host")
WIN_BUILD = ROOT / "target/win-plugins"
LINUX_BUILD = ROOT / "target/linux-build/linux-plugins"


def dll(machine=0x8664, flags=0x2002):
    content = bytearray(512)
    content[:2] = b"MZ"
    struct.pack_into("<I", content, 60, 128)
    struct.pack_into("<4sH", content, 128, b"PE\0\0", machine)
    struct.pack_into("<HHH", content, 148, 240, flags, 0x20B)
    return content


def elf(machine=62, kind=3):
    content = bytearray(512)
    content[:7] = b"\x7fELF\x02\x01\x01"
    struct.pack_into("<HHI", content, 16, kind, machine, 1)
    return content


def fixture(directory, key, windows=False, *, binary=None, path=None, extra=None, manifest=None):
    if manifest is None:
        manifest = f'id = "{key}"\nname = "Fixture"\nversion = "1.0.0"\nabi = 1\n'
    if windows:
        manifest = manifest.replace("\n", "\r\n")
        library = f"lib/x86_64-pc-windows-msvc/{key}.dll"
    else:
        library = f"lib/x86_64-unknown-linux-gnu/lib{key}.so"
    with ZipFile(directory / f"{key}.zip", "w") as z:
        z.writestr("plugin.toml", manifest)
        z.writestr(path or library, binary if binary is not None else dll() if windows else elf())
        if extra:
            with warnings.catch_warnings():
                warnings.simplefilter("ignore", UserWarning)  # deliberate duplicate entry
                z.writestr(extra, manifest)


class MergeTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.win, self.linux, self.out = [Path(temp.name) / part for part in ("win", "linux", "merged")]
        self.win.mkdir()
        self.linux.mkdir()
        for key in IDS:
            fixture(self.win, key, True)
            fixture(self.linux, key)

    def verify(self, win, linux):
        merge(win, linux, self.out)
        self.assertEqual({p.name for p in self.out.iterdir()}, {"SHA256SUMS", *(f"{key}.zip" for key in IDS)})
        sums = []
        for key in IDS:
            name = key + ".zip"
            dest = self.out / name
            sums.append(f"{hashlib.sha256(dest.read_bytes()).hexdigest()}  {name}\n")
            dll_name = f"lib/x86_64-pc-windows-msvc/{key}.dll"
            so_name = f"lib/x86_64-unknown-linux-gnu/lib{key}.so"
            with ZipFile(dest) as z, ZipFile(win / name) as w, ZipFile(linux / name) as l:
                self.assertEqual(z.namelist(), ["plugin.toml", dll_name, so_name])
                self.assertEqual(z.read("plugin.toml"), l.read("plugin.toml").replace(b"\r\n", b"\n"))
                self.assertEqual(z.read(dll_name), w.read(dll_name))
                self.assertEqual(z.read(so_name), l.read(so_name))
        self.assertEqual((self.out / "SHA256SUMS").read_bytes(), "".join(sums).encode())

    def test_deterministic_and_preserves_the_two_libraries(self):
        self.verify(self.win, self.linux)
        first = (self.out / "SHA256SUMS").read_bytes()
        self.verify(self.win, self.linux)
        self.assertEqual(first, (self.out / "SHA256SUMS").read_bytes())

    def test_wrong_architecture_or_file_type(self):
        for data in (dll(machine=0xaa64), dll(flags=2), elf(), b"MZ"):
            fixture(self.win, IDS[0], True, binary=data)
            with self.assertRaises(ValueError):
                merge(self.win, self.linux, self.out)
        fixture(self.win, IDS[0], True)
        for data in (elf(machine=183), elf(kind=2), dll()):
            fixture(self.linux, IDS[0], binary=data)
            with self.assertRaises(ValueError):
                merge(self.win, self.linux, self.out)

    def test_manifest_mismatch_oversize_names_and_duplicate_entries(self):
        self.verify(self.win, self.linux)
        before = {p.name: p.read_bytes() for p in self.out.iterdir()}
        for bad in (
            {"manifest": 'id="other"\nname="Other"\nversion="1.0.0"\nabi=1'},
            {"manifest": 'id="bamboo_welcome"\nname="Fixture"\nversion="1.1.0"\nabi=1'},
            {"manifest": "#" * (1024 * 1024 + 1)},
            {"path": "lib/x86_64-unknown-linux-gnu/bamboo_welcome.so"},
            {"extra": "plugin.toml"}, {"extra": "second/plugin.toml"}, {"extra": "../notes"},
        ):
            fixture(self.linux, "bamboo_welcome", **bad)
            with self.assertRaises(ValueError):
                merge(self.win, self.linux, self.out)
            self.assertEqual(before, {p.name: p.read_bytes() for p in self.out.iterdir()})

    def test_only_bundled_plugins(self):
        with self.assertRaises(ValueError):
            merge(self.win, self.linux, self.win)
        fixture(self.win, "other", True)
        with self.assertRaises(ValueError):
            merge(self.win, self.linux, self.out)
        (self.win / "other.zip").unlink()
        (self.linux / "bamboo_lands.zip").unlink()
        with self.assertRaises(ValueError):
            merge(self.win, self.linux, self.out)

    @unittest.skipUnless(WIN_BUILD.is_dir() and LINUX_BUILD.is_dir(), "both runner outputs required")
    def test_runner_outputs(self):
        self.verify(WIN_BUILD, LINUX_BUILD)


if __name__ == "__main__":
    unittest.main()
