#!/usr/bin/env python3

import argparse
import json
from pathlib import Path
import re
import subprocess
import tempfile
from zipfile import ZIP_DEFLATED, ZipFile


def host_target():
    version = subprocess.check_output(["rustc", "-vV"], text=True)
    return next(line.removeprefix("host: ") for line in version.splitlines() if line.startswith("host: "))


def build_library(manifest, target, *, offline=True):
    build = subprocess.run(
        [
            "cargo", "build", "--locked", *(["--offline"] if offline else []), "--release",
            "--manifest-path", str(manifest), "--target", target,
            "--message-format=json-render-diagnostics",
        ],
        stdout=subprocess.PIPE,
        text=True,
        check=True,
    )
    for line in build.stdout.splitlines():
        message = json.loads(line)
        if (
            message["reason"] != "compiler-artifact"
            or Path(message["manifest_path"]).resolve() != manifest
            or "cdylib" not in message["target"]["crate_types"]
        ):
            continue
        plugin_id = message["target"]["name"]
        for filename in map(Path, message["filenames"]):
            suffix = filename.suffix
            if suffix in (".dylib", ".so", ".dll"):
                prefix = "" if suffix == ".dll" else "lib"
                if filename.name == f"{prefix}{plugin_id}{suffix}":
                    return plugin_id, filename
    raise ValueError(f"Cargo did not produce a native plugin library for {target}")


def package(source, targets, output_dir, *, offline=True):
    manifest = source / "Cargo.toml"
    libraries = {}
    plugin_id = None
    for target in targets:
        if not re.fullmatch(r"[a-z0-9_]+(?:-[a-z0-9_]+)+", target):
            raise ValueError(f"invalid Rust target triple: {target}")
        built_id, libraries[target] = build_library(manifest, target, offline=offline)
        if plugin_id is not None and built_id != plugin_id:
            raise ValueError(f"library name changed for {target}: {built_id}")
        if not re.fullmatch(r"[a-z0-9_]+", built_id):
            raise ValueError(f"invalid plugin id: {built_id}")
        plugin_id = built_id

    output_dir.mkdir(parents=True, exist_ok=True)
    archive = output_dir / f"{plugin_id}.zip"
    with tempfile.TemporaryDirectory(dir=output_dir) as staging:
        temporary = Path(staging) / archive.name
        with ZipFile(temporary, "w", compression=ZIP_DEFLATED) as zipped:
            zipped.write(source / "plugin.toml", "plugin.toml")
            datapack = source / "datapack"
            for item in sorted(datapack.rglob("*")):
                if item.is_symlink():
                    raise ValueError(f"symbolic link in data pack: {item}")
                if item.is_file():
                    zipped.write(item, item.relative_to(source).as_posix())
            for target, library in libraries.items():
                zipped.write(library, f"lib/{target}/{library.name}")
        temporary.replace(archive)
    return archive


def main():
    parser = argparse.ArgumentParser(description="Build a native plugin and package it as a zip.")
    parser.add_argument("--target", action="append", help="Rust target triple, repeat for multiple platforms")
    parser.add_argument("--output-dir", type=Path, default=Path("target/plugin-packages"))
    args = parser.parse_args()
    try:
        targets = list(dict.fromkeys(args.target or [host_target()]))
        print(package(Path(__file__).resolve().parent, targets, args.output_dir))
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
