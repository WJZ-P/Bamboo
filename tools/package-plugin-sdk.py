#!/usr/bin/env python3
"""Build a source ZIP with the native and WASM SDKs, examples and test harness.

Run from a Git checkout with Rust installed. Only tracked source files are
included. The in-process test harness needs the game crates, but building a
normal plugin does not compile the harness.
"""
import argparse
import json
import os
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
    sources = sorted(p.relative_to(ROOT).as_posix() for p in paths)
    for source in sources:
        if not (source.startswith("crates/") or source in ("tools/plugin-template", "tools/mc-bamboo-plugin-example")):
            raise ValueError(f"unexpected dependency in native SDK: {source}")
    return version, sources


def native_manifest(source, sources):
    # Only the exported crates are members. Keep the tools glob so a renamed
    # copy of the starter plugin works without editing the workspace manifest.
    header, rest = source.split("[workspace.package]", 1)
    header = header[:header.index("members =")] + (
        'members = ["crates/*", "tools/*"]\n'
        'default-members = ["tools/plugin-template"]\n\n'
    )
    # Do not leave dangling local paths to the CLI/server in the SDK.
    rest = re.sub(r'(?m)^[\w-]+ = \{ path = "([^"]+)".*?\n',
                  lambda m: m[0] if m[1] in sources else "", rest)
    return header + "[workspace.package]" + rest


def package(out):
    version, sources = workspace_sources()
    name = f"bamboo-plugin-sdk-{version}"
    paths = [*sources, "plugins/wasm-host", "tools/new-plugin.py", "Cargo.toml", "Cargo.lock", "LICENSE"]
    files = subprocess.check_output(["git", "ls-files", "-z", "--", *paths], cwd=ROOT)
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out) as temp:
        target = Path(temp) / name
        included = []
        for value in files.decode().split("\0"):
            # The repository-only integration test needs three additional
            # plugin projects and the website catalog, none of which ships here.
            if not value or value == "crates/bamboo-plugin-test/tests/bundled.rs":
                continue
            src = ROOT / value
            if src.is_symlink() or src.resolve() != src or not src.is_file():
                raise ValueError(f"expected a tracked regular source file: {value}")
            dest = target / value
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_bytes(src.read_bytes())
            dest.chmod(src.stat().st_mode & 0o777)
            included.append(dest)
        # Keep the original relative paths and both Cargo workspaces intact.
        manifest = target / "Cargo.toml"
        text = native_manifest(manifest.read_text(encoding="utf-8"), sources)
        manifest.write_bytes(text.encode("utf-8"))
        # Prune unused desktop/server entries from the copied lock, keeping
        # pinned dependency versions. Never touch the checkout's Cargo.lock.
        subprocess.run(["cargo", "tree", "--depth", "0"], cwd=target, check=True,
                       stdout=subprocess.DEVNULL)
        readme = target / "README.md"
        # The component contract keeps its own version, see plugins/wasm-host/wit/pending.py.
        wit = re.search(r'(?m)^version = "([^"]+)"', (ROOT / "plugins/wasm-host/Cargo.toml").read_text(encoding="utf-8"))[1]
        readme.write_bytes((ROOT / "tools/plugin-sdk.md").read_bytes()
                           .replace(b"{{version}}", version.encode()).replace(b"{{wit}}", wit.encode()))
        included.append(readme)
        archive = Path(temp) / (name + ".zip")
        with ZipFile(archive, "w", ZIP_DEFLATED) as bundle:
            # Cargo caches or generated files are not implicitly part of the release.
            for file in sorted(included):
                bundle.write(file, file.relative_to(temp).as_posix())
        return archive.replace(out / archive.name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", type=Path, default=ROOT / "target/plugin-packages")
    parser.add_argument("--offline", action="store_true", help="only use the local Cargo cache")
    args = parser.parse_args()
    if args.offline:
        os.environ["CARGO_NET_OFFLINE"] = "true"
    print(package(args.output_dir.resolve()))
