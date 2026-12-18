#!/usr/bin/env python3
"""Build a source ZIP with the native and WASM SDKs, examples and test harness.

Run from a Git checkout with Rust installed. Only tracked source files are
included. The in-process test harness needs the game crates, but building a
normal plugin does not compile the harness.
"""
import argparse
import json
from pathlib import Path
import re
import subprocess
import tempfile
from zipfile import ZIP_DEFLATED, ZipFile

ROOT = Path(__file__).resolve().parents[1]


def workspace_sources():
    result = subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version=1"], cwd=ROOT)
    packages = {Path(p["manifest_path"]).parent: p for p in json.loads(result)["packages"]}
    pending = [ROOT / "tools/plugin-template"]
    paths = set()
    while pending:
        path = pending.pop()
        if path in paths:
            continue
        paths.add(path)
        pending.extend(Path(d["path"]) for d in packages[path]["dependencies"] if "path" in d)
    version = packages[ROOT / "crates/bamboo-plugin"]["version"]
    return version, sorted(p.relative_to(ROOT).as_posix() for p in paths)


def package(out):
    version, sources = workspace_sources()
    name = f"bamboo-plugin-sdk-{version}"
    paths = [*sources, "plugins/wasm-host", "Cargo.toml", "Cargo.lock", "LICENSE"]
    files = subprocess.check_output(["git", "ls-files", "-z", "--", *paths], cwd=ROOT)
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out) as temp:
        target = Path(temp) / name
        for value in files.decode().split("\0"):
            if not value:
                continue
            src = ROOT / value
            dest = target / value
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_bytes(src.read_bytes())
            dest.chmod(src.stat().st_mode & 0o777)
        # Keep the original relative paths and both Cargo workspaces intact.
        manifest = target / "Cargo.toml"
        text = manifest.read_text()
        text = re.sub(r'(?m)^members = .*$', 'members = ["crates/*", "tools/*"]', text)
        text = re.sub(r'(?m)^default-members = .*$', 'default-members = ["tools/plugin-template"]', text)
        text = re.sub(r'(?m)^# .*?(?:桌面端|Python 或 Node.js).*\n', '', text)
        manifest.write_text(text)
        # Prune unused desktop/server entries from the copied lock, keeping
        # pinned dependency versions. Never touch the checkout's Cargo.lock.
        subprocess.run(["cargo", "tree", "--depth", "0"], cwd=target, check=True,
                       stdout=subprocess.DEVNULL)
        (target / "README.md").write_text((ROOT / "tools/plugin-sdk.md").read_text()
                                         .replace("{{version}}", version))
        archive = Path(temp) / (name + ".zip")
        with ZipFile(archive, "w", ZIP_DEFLATED) as bundle:
            for file in sorted(target.rglob("*")):
                if file.is_file() and "target" not in file.relative_to(target).parts:
                    bundle.write(file, file.relative_to(temp).as_posix())
        return archive.replace(out / archive.name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", type=Path, default=ROOT / "target/plugin-packages")
    print(package(parser.parse_args().output_dir.resolve()))
