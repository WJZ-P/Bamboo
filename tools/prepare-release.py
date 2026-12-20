"""Assemble one verified release from the four workflow artifacts. Python 3.11+."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import tarfile
import tempfile
import tomllib
from zipfile import ZipFile, ZIP_STORED

ROOT = Path(__file__).resolve().parents[1]


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def require(value, message):
    if not value:
        raise ValueError(message)


def assemble(src, out, revision, tag):
    version = tomllib.loads((ROOT / "Cargo.toml").read_text("utf8"))["workspace"]["package"]["version"]
    for file in ("apps/desktop/package.json", "apps/desktop/src-tauri/tauri.conf.json"):
        require(json.loads((ROOT / file).read_text("utf8"))["version"] == version, f"version mismatch: {file}")
    require(not tag or tag == "v" + version, f"expected tag v{version}")
    sdk = tomllib.loads((ROOT / "crates/bamboo-plugin/Cargo.toml").read_text("utf8"))["package"]["version"]
    plugins = "bamboo-native-plugins-windows-linux-x86_64"
    files = {
        "bamboo-windows-x86_64": "bamboo-windows-x86_64.zip",
        "bamboo-linux-x86_64": "bamboo-linux-x86_64.tar.gz",
        "bamboo-plugin-sdk": f"bamboo-plugin-sdk-{sdk}.zip",
    }
    for directory, name in files.items():
        path = src / directory / name
        expected = (path.parent / (name + ".sha256")).read_text().split()
        require(expected == [sha256(path), name], f"checksum mismatch: {name}")
        if name.endswith(".zip"):
            with ZipFile(path) as bundle:
                require(bundle.testzip() is None, f"bad CRC: {name}")
                if directory == "bamboo-plugin-sdk":
                    for rel in ("plugins/wasm-host/Cargo.lock", "crates/bamboo-plugin/Cargo.toml"):
                        require(bundle.read(f"{path.stem}/{rel}") == (ROOT / rel).read_bytes(), rel)
                    source = None
                else:
                    source = bundle.read(f"{directory}/SOURCE").decode()
        else:
            with tarfile.open(path) as bundle:
                source = bundle.extractfile(f"{directory}/SOURCE").read().decode()
        if source is not None:
            require(f"Commit: {revision}" in source.splitlines() and "Local development" not in source,
                    f"wrong build revision: {name}")
        shutil.copyfile(path, out / name)

    native = src / plugins
    expected = {p["id"] + ".zip": p for p in json.loads((ROOT / "plugins/catalog.json").read_text("utf8"))
                if p["source"].startswith("plugins/bamboo-")}
    lines = (native / "SHA256SUMS").read_text().splitlines()
    require(sorted(line.split()[1] for line in lines) == sorted(expected), "incorrect plugin list")
    with ZipFile(out / (plugins + ".zip"), "w", ZIP_STORED) as bundle:
        for line in lines:
            digest, name = line.split()
            require(sha256(native / name) == digest, f"bad plugin checksum: {name}")
            with ZipFile(native / name) as plugin:
                manifest = tomllib.loads(plugin.read("plugin.toml").decode())
                require(all(manifest[key] == expected[name][key] for key in ("id", "version")), name)
                require(plugin.testzip() is None, name)
            bundle.write(native / name, name)
        bundle.write(native / "SHA256SUMS", "SHA256SUMS")
    checks = []
    for name in [*files.values(), plugins + ".zip"]:
        line = f"{sha256(out / name)}  {name}\n"
        (out / (name + ".sha256")).write_bytes(line.encode())
        checks.append(line)
    (out / "SHA256SUMS").write_bytes("".join(checks).encode())
    shutil.copyfile(ROOT / f"releases/v{version}.md", out / "RELEASE.md")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--tag", default="")
    args = parser.parse_args()
    if args.output.exists():
        parser.error("choose a new output directory")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.output.parent) as stage:
        ready = Path(stage) / "release"
        ready.mkdir()
        assemble(args.input, ready, args.revision, args.tag)
        ready.rename(args.output)
