#!/usr/bin/env python3
"""Create a native Bamboo plugin from the starter. Python 3.11+.

A project of its own, for any directory and repository:
    python3 tools/new-plugin.py my_greeter --dir ../my-greeter --name "My Greeter" --author "Alex"

A project inside this workspace, for work on Bamboo itself:
    python3 tools/new-plugin.py my_greeter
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
import subprocess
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


def check_id(key):
    if len(key) > 64 or not re.fullmatch(r"[a-z][a-z0-9]*(?:_[a-z0-9]+)*", key):
        raise ValueError("ID must start with a lowercase letter; use a–z, 0–9 and single internal underscores (max 64)")
    if key in RESERVED or re.fullmatch(r"(?:com|lpt)[1-9]", key):
        raise ValueError(f"reserved Rust, Cargo or device name: {key}")


def check_name(key, package, name):
    check_id(key)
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


STANDALONE = """
# 自成一个工作区，放在别的 Cargo 项目里面也编得过。
# A workspace of its own, so it also builds inside the folder of another Cargo project.
[workspace]

# 发给别人的那份：去掉符号，跨 crate 优化，体积小一截。
# The published library: no symbols and optimised across crates, which makes it a good deal smaller.
[profile.release]
strip = true
lto = "thin"
codegen-units = 1
"""


def revision(tag, rev):
    """Which Bamboo the project builds against: `tag = "..."` or `rev = "..."`."""
    if tag or rev:
        return ("tag", tag) if tag else ("rev", rev)
    release = "v" + read_toml(ROOT / "Cargo.toml")["workspace"]["package"]["version"]
    # An SDK archive belongs to its release. A checkout between releases is pinned to its commit, or the
    # project would get an older SDK than the starter was written for.
    if (ROOT / ".git").exists():
        def git(*args):
            return subprocess.run(["git", "-C", str(ROOT), *args], capture_output=True, text=True).stdout.split()

        if release not in git("tag", "--points-at", "HEAD"):
            head = git("rev-parse", "HEAD")
            if head:
                return "rev", head[0]
    return "tag", release


def standalone(files, git, pin):
    """Turn the workspace starter into a project that builds anywhere."""
    kind, value = pin
    cargo = files["Cargo.toml"].decode("utf-8")
    source = f"git = {json.dumps(git)}, {kind} = {json.dumps(value)}"
    cargo, count = re.subn(r'path = "\.\./\.\./crates/[\w-]+"', lambda _: source, cargo)
    if count != 2 or "path =" in cargo:
        raise ValueError("unexpected Cargo.toml template")
    cargo = cargo.rstrip() + "\n" + STANDALONE
    tomllib.loads(cargo)
    files["Cargo.toml"] = cargo.encode("utf-8")
    template = TOOLS / "plugin-template"
    files["pack.py"] = (template / "pack.py").read_bytes()
    files[".github/workflows/plugin.yml"] = (template / "ci/plugin.yml").read_bytes()
    files[".gitignore"] = b"/target/\n/dist/\n/release/\n"
    return files


def write_new(destination, files):
    """Write a project into a directory that is not there yet or empty, or leave nothing behind."""
    made = not destination.exists()
    if not made and (not destination.is_dir() or any(destination.iterdir())):
        raise ValueError(f"destination is not an empty directory: {destination}")
    destination.mkdir(parents=True, exist_ok=True)
    created = []
    try:
        for filename, data in files.items():
            path = destination / filename
            for parent in reversed(path.relative_to(destination).parents[:-1]):
                folder = destination / parent
                if not folder.exists():
                    folder.mkdir()
                    created.append(folder)
            with path.open("xb") as f:
                created.append(path)
                f.write(data)
    except OSError:
        for path in reversed(created):
            path.rmdir() if path.is_dir() else path.unlink(missing_ok=True)
        if made:
            destination.rmdir()
        raise


def create_standalone(key, name, author, destination, git, pin):
    name = label("name", name if name is not None else key.replace("_", " ").title())
    if author is not None:
        label("author", author)
    check_id(key)
    package = key.replace("_", "-")
    if any(package == taken["name"] for taken in read_toml(ROOT / "Cargo.lock")["package"]):
        raise ValueError(f"Bamboo or one of its dependencies already has this name: {package}")
    git = git or read_toml(ROOT / "Cargo.toml")["workspace"]["package"]["repository"]
    write_new(destination, standalone(starter(key, package, name, author), git, pin))
    print(f"Created {destination}, building against {pin[0]} {pin[1]} of {git}. In that directory, run:")
    print("  cargo test")
    print("  python3 package.py")
    print(f"Install target/plugin-packages/{key}.zip, then try /{key}:hello Bamboo")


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
    parser.add_argument("--dir", type=Path, help="create a project of its own in this new or empty directory")
    parser.add_argument("--git", help="where that project gets Bamboo from, defaults to the official repository")
    pin = parser.add_mutually_exclusive_group()
    pin.add_argument("--tag", help="the Bamboo release it builds against, defaults to this one")
    pin.add_argument("--rev", help="a Bamboo commit instead of a release")
    args = parser.parse_args()
    if args.dir is None and (args.git or args.tag or args.rev):
        parser.error("--git, --tag and --rev only apply to a project created with --dir")
    try:
        if args.dir is None:
            create(args.id, args.name, args.author)
        else:
            create_standalone(args.id, args.name, args.author, args.dir, args.git, revision(args.tag, args.rev))
    except (OSError, KeyError, ValueError) as error:
        parser.exit(1, f"{error}\n")
