#!/usr/bin/env python3
"""Package locally built, standalone Windows programs. Python 3.11+.

Only the three named programs, our own single-platform plugin ZIPs, licenses
and the guide are included. Never walk a build directory or a live server.
"""

import argparse
from hashlib import file_digest
from pathlib import Path
import runpy
import subprocess
from tempfile import TemporaryDirectory
from zipfile import ZIP_DEFLATED, ZIP_STORED, ZipFile

ROOT = Path(__file__).resolve().parents[2]
NAME = "bamboo-windows-x86_64"
PROGRAMS = ("bamboo", "bamboo-panel", "bamboo-desktop")
LICENSES = ("ark-pixel-OFL.txt", "cubic-11-OFL.txt", "fusion-pixel-OFL.txt", "galmuri-LICENSE.txt")


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT, text=True, encoding="utf-8").strip()


def regular(path):
    if path.is_symlink() or not path.is_file() or path.stat().st_size == 0:
        raise ValueError(f"Expected a nonempty regular file: {path}")
    return path


def inputs(binary_dir, plugins):
    files = {"README.md": ROOT / "tools/windows/README.md", "LICENSE": ROOT / "LICENSE"}
    for program in PROGRAMS:
        binary = regular(binary_dir / f"{program}.exe")
        files["Bamboo.exe" if program == "bamboo-desktop" else f"bin/{binary.name}"] = binary
    for name in LICENSES:
        files[f"licenses/{name}"] = ROOT / "apps/desktop/src/assets/fonts/licenses" / name
    # Use the same architecture, size, layout and archive checks as the CI merger.
    source_dir = runpy.run_path(str(ROOT / "tools/package-plugins.py"))["source_dir"]
    native = runpy.run_path(str(ROOT / "tools/merge-plugins.py"))
    for key in native["IDS"]:
        archive = regular(plugins / f"{key}.zip")
        manifest, _ = native["read_build"](plugins, key, native["WINDOWS"])
        expected = source_dir(key.replace("_", "-")) / "plugin.toml"
        if manifest != expected.read_bytes().replace(b"\r\n", b"\n"):
            raise ValueError(f"Out-of-date manifest in {archive.name}; rebuild bundled plugins")
        files[f"optional-plugins/{archive.name}"] = archive
    return files


def package(binary_dir, plugins, output):
    files = inputs(binary_dir, plugins)
    commit = git("rev-parse", "--verify", "HEAD^{commit}")
    source = (f"Commit: {commit}\nSource: https://github.com/WJZ-P/Bamboo/archive/{commit}.tar.gz\n"
              "Target: x86_64-pc-windows-msvc\n")
    if git("status", "--porcelain", "--", "Cargo.toml", "Cargo.lock", "crates", "apps/desktop",
           "plugins/bamboo-*", "plugins/wasm-host", "tools/windows"):
        source += "Local development build with changes on top of the commit above.\n"
    output.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=output) as scratch:
        path = Path(scratch) / f"{NAME}.zip"
        with ZipFile(path, "w", compression=ZIP_DEFLATED) as bundle:
            bundle.writestr(f"{NAME}/SOURCE", source)
            bundle.writestr(f"{NAME}/bamboo.portable", "Bamboo portable server root\n")
            for name, file in sorted(files.items()):
                method = ZIP_STORED if name.endswith(".zip") else ZIP_DEFLATED
                bundle.write(regular(file), f"{NAME}/{name}", compress_type=method)
        with ZipFile(path) as bundle:
            broken = bundle.testzip()
            if broken is not None:
                raise ValueError(f"Corrupt archive member: {broken}")
        with path.open("rb") as stream:
            digest = file_digest(stream, "sha256").hexdigest()
        checksum = path.with_suffix(".zip.sha256")
        checksum.write_bytes(f"{digest}  {path.name}\n".encode("ascii"))
        path.replace(output / path.name)
        checksum.replace(output / checksum.name)
    return output / path.name


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", type=Path, default=ROOT / "target/dist")
    parser.add_argument("--plugins", type=Path, default=ROOT / "target/plugin-packages")
    parser.add_argument("--output-dir", type=Path, default=ROOT / "target/windows")
    args = parser.parse_args()
    print(package(args.bin_dir, args.plugins, args.output_dir))
