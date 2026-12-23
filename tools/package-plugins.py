#!/usr/bin/env python3
"""Build Bamboo's own native plugins, never third-party catalog entries.

Run from the root: python3 tools/package-plugins.py
Repeat --target TRIPLE for multi-platform ZIPs. Python >= 3.11.
"""
import argparse
import json
from pathlib import Path
import runpy
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parents[1]
# Folders below plugins/. wasm-host is a workspace of its own; the plugin is its host/ member.
BUNDLED = ("bamboo-lands", "bamboo-essentials", "bamboo-welcome", "bamboo-menus", "wasm-host")


def source_dir(folder, root=ROOT):
    source = root / "plugins" / folder
    return source if (source / "plugin.toml").exists() else source / "host"


def manifest(path):
    with path.open("rb") as file:
        return tomllib.load(file)


def sources():
    """The public catalog must agree with what the server will actually show."""
    catalog = json.loads((ROOT / "plugins/catalog.json").read_text(encoding="utf8"))
    abi = manifest(ROOT / "crates/bamboo-plugin/Cargo.toml")["package"]["version"]
    version = ".".join(abi.split(".")[:2])
    local = [item["source"] for item in catalog if item["source"].startswith("plugins/")]
    if sorted(local) != sorted(f"plugins/{folder}" for folder in BUNDLED):
        raise ValueError("local plugin directories in catalog.json must match BUNDLED")
    for folder in BUNDLED:
        source = source_dir(folder)
        cargo = manifest(source / "Cargo.toml")
        info = manifest(source / "plugin.toml")
        package_version = cargo["package"]["version"]
        if package_version == {"workspace": True}:
            workspace = manifest(source.parent / "Cargo.toml")["workspace"]
            package_version = workspace["package"]["version"]
        key = cargo["lib"]["name"]
        entries = [item for item in catalog if item["id"] == key]
        if (info["id"] != key or info["version"] != package_version
                or info["abi"] != int(version.split(".")[0]) or len(entries) != 1):
            raise ValueError(f"{folder}: mismatched id, version, ABI or catalog entry")
        entry = entries[0]
        if (entry["abi"] != version or entry["runtime"] != "native"
                or entry["author"] not in info["authors"] or entry["source"] != f"plugins/{folder}"
                or any(entry[field] != info[field] for field in ("name", "version"))):
            raise ValueError(f"{folder}: catalog differs from plugin.toml or SDK")
        yield source


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", action="append")
    parser.add_argument("--output-dir", type=Path, default=ROOT / "target/plugin-packages")
    parser.add_argument("--offline", action="store_true")
    parser.add_argument("--check", action="store_true", help="only check names, authors, versions and ABI")
    args = parser.parse_args()
    try:
        plugins = list(sources())
        if args.check:
            print(f"Verified {len(plugins)} bundled manifests against the catalog")
            return
        # Share the standalone template's filename, target and ZIP rules.
        template = runpy.run_path(str(ROOT / "tools/plugin-template/package.py"))
        targets = list(dict.fromkeys(args.target or [template["host_target"]()]))
        for plugin in plugins:
            print(template["package"](plugin, targets, args.output_dir, offline=args.offline))
    except (OSError, KeyError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
