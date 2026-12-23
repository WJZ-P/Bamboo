#!/usr/bin/env python3
"""Create a native Bamboo plugin from this workspace's starter. Python 3.11+.

    python3 tools/new-plugin.py my_greeter --name "My Greeter" --author "Alex"
"""

import sys

if sys.version_info < (3, 11):
    sys.exit(
        "需要 Python 3.11 以上，现在是 %d.%d；装一个新的，再用 python3.11 之类的名字运行。\n"
        "Python 3.11 or newer is required, this is %d.%d; install one and run it as e.g. python3.11."
        % (sys.version_info[:2] * 2)
    )

import argparse
import json
from pathlib import Path
import re
import tomllib

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ROOT / "tools"
RESERVED = set("""
    as async await break const continue crate dyn else enum extern false fn for if impl in let
    loop match mod move mut pub ref return self static struct super trait true type unsafe use
    where while abstract become box do final gen macro override priv try typeof unsized virtual
    yield build deps examples incremental std alloc core proc_macro test con prn aux nul
""".split())


def read_toml(path):
    return tomllib.loads(path.read_text(encoding="utf-8"))


def label(field, value):
    if not value or value != value.strip() or not value.isprintable() or len(value) > 128:
        raise ValueError(f"{field} must be 1–128 printable characters without surrounding spaces")
    return value


def check_name(key, package, name):
    if len(key) > 64 or not re.fullmatch(r"[a-z][a-z0-9]*(?:_[a-z0-9]+)*", key):
        raise ValueError("ID must start with a lowercase letter; use a–z, 0–9 and single internal underscores (max 64)")
    if key in RESERVED or re.fullmatch(r"(?:com|lpt)[1-9]", key):
        raise ValueError(f"reserved Rust, Cargo or device name: {key}")
    if any(child.name.casefold() == package for child in TOOLS.iterdir()):
        raise ValueError(f"destination already exists: tools/{package}")

    # Check existing local packages, including projects not yet in Cargo.lock.
    def conflict(existing):
        return existing.lower().replace("-", "_") == key

    if any(conflict(p["name"]) for p in read_toml(ROOT / "Cargo.lock")["package"]):
        raise ValueError(f"Cargo name already in use: {package}")
    for pattern in ("crates/*", "tools/*", "apps/desktop/src-tauri", "plugins/bamboo-*",
                    "plugins/wasm-host/host", "tools/mc-bamboo-plugin-example/examples/*"):
        for folder in ROOT.glob(pattern):
            if not folder.is_dir() or folder.resolve() != folder:
                continue
            cargo = folder / "Cargo.toml"
            if cargo.is_file() and not cargo.is_symlink():
                data = read_toml(cargo)
                if any(conflict(data.get(section, {}).get("name", "")) for section in ("package", "lib")):
                    raise ValueError(f"Cargo name already in use: {cargo.relative_to(ROOT)}")
            manifest = folder / "plugin.toml"
            if manifest.is_file() and not manifest.is_symlink():
                data = read_toml(manifest)
                if data["id"] == key or data["name"].casefold() == name.casefold():
                    raise ValueError(f"plugin ID or display name already in use: {manifest.relative_to(ROOT)}")


def starter(key, package, name, author):
    # Never copy target/, local configuration, or other files from a working template.
    template = TOOLS / "plugin-template"
    files = {}
    for relative in ("Cargo.toml", "plugin.toml", "src/lib.rs", "package.py"):
        source = template / relative
        if source.resolve() != source or not source.is_file():
            raise ValueError(f"missing or linked template file: {relative}")
        files[relative] = source.read_bytes()

    cargo = files["Cargo.toml"].decode("utf-8")
    package_name = tomllib.loads(cargo)["package"]["name"]
    lib_name = tomllib.loads(cargo)["lib"]["name"]
    cargo = cargo.replace(f'name = "{package_name}"', f'name = "{package}"')
    cargo = cargo.replace(f'name = "{lib_name}"', f'name = "{key}"')
    generated = tomllib.loads(cargo)
    if generated["package"]["name"] != package or generated["lib"]["name"] != key:
        raise ValueError("unexpected Cargo.toml template")
    files["Cargo.toml"] = cargo.encode("utf-8")

    # JSON quoting of printable text is also valid for TOML basic strings.
    manifest = files["plugin.toml"].decode("utf-8")
    fields = {"id": key, "name": name}
    if author is not None:
        fields["authors"] = [author]
    for field, value in fields.items():
        line = f"{field} = {json.dumps(value, ensure_ascii=False)}"
        manifest, count = re.subn(rf"(?m)^{field}\s*=.*$", lambda _: line, manifest)
        if not count:
            manifest = manifest.rstrip() + "\n" + line + "\n"
    tomllib.loads(manifest)
    files["plugin.toml"] = manifest.encode("utf-8")
    return files


def create(key, name, author):
    package = key.replace("_", "-")
    name = label("name", name if name is not None else key.replace("_", " ").title())
    if author is not None:
        label("author", author)
    check_name(key, package, name)
    files = starter(key, package, name, author)

    # Reserve the directory exclusively, even if two creators race.
    destination = TOOLS / package
    destination.mkdir()
    created = []
    try:
        (destination / "src").mkdir()
        for filename, data in files.items():
            path = destination / filename
            with path.open("xb") as f:
                created.append(path)
                f.write(data)
    except OSError:
        for path in reversed(created):
            path.unlink(missing_ok=True)
        (destination / "src").rmdir()
        destination.rmdir()
        raise
    print(f"Created tools/{package}. From the workspace root, run:")
    print(f"  cargo test -p {package}")
    print(f"  python3 tools/{package}/package.py")
    print(f"Install target/plugin-packages/{key}.zip, then try /{key}:hello Bamboo")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("id", help="plugin ID, e.g. my_greeter")
    parser.add_argument("--name", help="display name, defaults to the title-cased ID")
    parser.add_argument("--author", help="author or team")
    args = parser.parse_args()
    try:
        create(args.id, args.name, args.author)
    except (OSError, KeyError, ValueError) as error:
        parser.exit(1, f"{error}\n")
