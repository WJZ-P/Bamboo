"""Offline Windows bundle checks. All executables and native libraries are inert fixtures."""

import hashlib
from pathlib import Path
import runpy
import tempfile
import tomllib
import unittest
from unittest.mock import patch
from zipfile import ZIP_STORED, ZipFile

ROOT = Path(__file__).resolve().parents[2]
package = runpy.run_path(str(ROOT / "tools/windows/package.py"))["package"]
fixture = runpy.run_path(str(ROOT / "tools/test_merge_plugins.py"))["fixture"]

# Keep the release allowlist independent of the packager's discovery logic.
NAME = "bamboo-windows-x86_64"
PROGRAMS = ("bamboo.exe", "bamboo-panel.exe", "bamboo-desktop.exe")
PLUGINS = ("bamboo_essentials", "bamboo_lands", "bamboo_menus", "bamboo_welcome", "wasm_host")
LICENSES = ("ark-pixel-OFL.txt", "cubic-11-OFL.txt", "fusion-pixel-OFL.txt", "galmuri-LICENSE.txt")
COMMIT = "0123456789" * 4


class WindowsPackageTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.bin, self.plugins, self.out = [Path(temp.name) / name for name in ("bin", "plugins", "out")]
        self.bin.mkdir()
        self.plugins.mkdir()
        for name in PROGRAMS:
            (self.bin / name).write_bytes(f"not an executable: {name}".encode())
        for key in PLUGINS:
            fixture(self.plugins, key, windows=True, manifest=self.manifest(key))

    @staticmethod
    def manifest(key):
        folder = "wasm-host/host" if key == "wasm_host" else key.replace("_", "-")
        path = ROOT / "plugins" / folder / "plugin.toml"
        return path.read_text(encoding="utf-8")

    def build(self, dirty=False):
        # No Git checkout or external process is needed, including on Linux.
        def git(command, *args):
            return {"rev-parse": COMMIT, "status": " M Cargo.lock" if dirty else ""}[command]

        with patch.dict(package.__globals__, git=git):
            return package(self.bin, self.plugins, self.out)

    def snapshot(self):
        return {p.name: p.read_bytes() for p in self.out.iterdir()}

    def test_exact_allowlist_and_sha256(self):
        for relative in ("world/level.dat", "server.properties", "bamboo.toml", "logs/latest.log",
                         "other.exe", "other.zip", "plugins/private/config.toml"):
            path = self.bin / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(b"private server data")
        fixture(self.plugins, "other", windows=True)
        (self.plugins / "config.toml").write_bytes(b"private settings")

        expected = {
            "README.md": ROOT / "tools/windows/README.md",
            "LICENSE": ROOT / "LICENSE",
            "Bamboo.exe": self.bin / "bamboo-desktop.exe",
            **{f"bin/{name}": self.bin / name for name in ("bamboo.exe", "bamboo-panel.exe")},
            **{f"licenses/{name}": ROOT / "apps/desktop/src/assets/fonts/licenses" / name
               for name in LICENSES},
            **{f"optional-plugins/{key}.zip": self.plugins / f"{key}.zip" for key in PLUGINS},
        }
        archive = self.build()
        self.assertEqual(archive, self.out / f"{NAME}.zip")
        with ZipFile(archive) as bundle:
            self.assertIsNone(bundle.testzip())
            self.assertCountEqual(bundle.namelist(), [f"{NAME}/{p}" for p in [*expected, "SOURCE", "bamboo.portable"]])
            for name, path in expected.items():
                entry = bundle.getinfo(f"{NAME}/{name}")
                self.assertEqual(bundle.read(entry), path.read_bytes(), name)
                if name.endswith(".zip"):
                    self.assertEqual(entry.compress_type, ZIP_STORED)
            source = bundle.read(f"{NAME}/SOURCE").decode()
            self.assertIn(f"Commit: {COMMIT}", source)
            self.assertIn(f"/archive/{COMMIT}.tar.gz", source)
            self.assertIn("Target: x86_64-pc-windows-msvc", source)
            self.assertNotIn("Local development build", source)
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        checksum = archive.with_suffix(".zip.sha256")
        self.assertEqual(checksum.read_bytes(), f"{digest}  {archive.name}\n".encode("ascii"))
        self.assertEqual(set(self.out.iterdir()), {archive, checksum})

    def test_missing_or_empty_program_keeps_previous_bundle_and_checksum(self):
        self.build()
        before = self.snapshot()
        for name in PROGRAMS:
            program = self.bin / name
            original = program.read_bytes()
            for state in ("missing", "empty"):
                with self.subTest(program=name, state=state):
                    if state == "missing":
                        program.unlink()
                    else:
                        program.write_bytes(b"")
                    with self.assertRaisesRegex(ValueError, name):
                        self.build()
                    self.assertEqual(self.snapshot(), before)
            program.write_bytes(original)

    def test_stale_manifest_keeps_previous_bundle_and_checksum(self):
        self.build()
        before = self.snapshot()
        key = PLUGINS[-1]
        manifest = self.manifest(key)
        version = tomllib.loads(manifest)["version"]
        fixture(self.plugins, key, windows=True, manifest=manifest.replace(version, "0.0.0"))
        with self.assertRaisesRegex(ValueError, "Out-of-date manifest"):
            self.build()
        self.assertEqual(self.snapshot(), before)

    def test_failed_archive_verification_never_publishes_the_staged_build(self):
        with ZipFile(self.build(dirty=True)) as bundle:
            self.assertIn(b"Local development build", bundle.read(f"{NAME}/SOURCE"))
        before = self.snapshot()
        with patch.object(ZipFile, "testzip", return_value=f"{NAME}/LICENSE"):
            with self.assertRaisesRegex(ValueError, "Corrupt archive member"):
                self.build()
        self.assertEqual(self.snapshot(), before)


if __name__ == "__main__":
    unittest.main()
