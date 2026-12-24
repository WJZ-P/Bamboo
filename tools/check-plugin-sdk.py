#!/usr/bin/env python3
"""Export an SDK, then build and load our own starter plugin from a clean extraction.

Requires Python 3.11+, Cargo and the native toolchain. --offline forbids downloads.
"""

import argparse
import hashlib
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile
import tomllib
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]


def extract_sdk(archive, temp):
    with ZipFile(archive) as bundle:
        files = bundle.namelist()
        if len(files) != len(set(files)):
            raise ValueError("duplicate SDK entry")
        for name in files:
            prefix, _, path = name.partition("/")
            if (prefix != archive.stem or "\\" in path or ":" in path
                    or any(part in ("", ".", "..", ".git", "target") for part in path.split("/"))
                    or not (path in ("README.md", "LICENSE", "Cargo.toml", "Cargo.lock", "tools/new-plugin.py")
                            or path.startswith(("crates/", "plugins/wasm-host/", "tools/plugin-template/",
                                                "tools/mc-bamboo-plugin-example/")))):
                raise ValueError(f"unexpected SDK entry: {name}")
        bundle.extractall(temp)
    sdk = temp / archive.stem
    host = tomllib.loads((sdk / "plugins/wasm-host/Cargo.toml").read_text(encoding="utf-8"))
    wit = host["workspace"]["package"]["version"]
    for name in ("crates/mc-bamboo-plugin-abi/include/bamboo_plugin.h", "crates/bamboo-plugin-test/src/lib.rs",
                 "tools/new-plugin.py", "tools/plugin-template/package.py", "tools/plugin-template/pack.py",
                 "tools/plugin-template/ci/plugin.yml", "crates/mc-bamboo-plugin-abi/examples/c/ping.c", "plugins/wasm-host/Cargo.lock",
                 "plugins/wasm-host/sdk/Cargo.toml", f"plugins/wasm-host/wit/{wit}/plugin.wit"):
        if not (sdk / name).is_file():
            raise ValueError(f"missing SDK file: {name}")
    workspace = tomllib.loads((sdk / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]
    for dep in workspace["dependencies"].values():
        if isinstance(dep, dict) and "path" in dep and not (sdk / dep["path"] / "Cargo.toml").is_file():
            raise ValueError(f"nonexistent workspace dependency: {dep['path']}")
    print(f"Verified {len(files)} files in {archive.name}", flush=True)
    return sdk


def smoke_test(sdk, offline, with_wasm):
    def run(*args):
        subprocess.run(args, cwd=sdk, check=True)

    wasm_manifest = "plugins/wasm-host/Cargo.toml"
    if not offline:
        host = next(line.split()[1] for line in subprocess.check_output(["rustc", "-vV"], text=True).splitlines()
                    if line.startswith("host: "))
        run("cargo", "fetch", "--target", host, "--locked")
        if with_wasm:
            run("cargo", "fetch", "--locked", "--manifest-path", wasm_manifest,
                "--target", host, "--target", "wasm32-wasip2")
    os.environ["CARGO_NET_OFFLINE"] = "true"
    if with_wasm:
        # This is a separate Cargo workspace with its own lockfile. Exercise it
        # before the native starter updates the outer workspace's local members.
        run(sys.executable, "plugins/wasm-host/wit/generate.py", "--check")
        run("cargo", "test", "--locked", "--manifest-path", wasm_manifest,
            "-p", "bamboo-wasm-host-tests", "--test", "examples", "--test", "claims", "--test", "parity",
            "--test", "modern")
    run("cargo", "test", "--locked", "--lib", "-p", "bamboo-plugin-test", "-p", "bamboo-plugin-template")

    run("cargo", "test", "--locked", "-p", "bamboo-plugin-test", "--test", "combat",
        "--test", "navigation", "--test", "services")

    # Follow the public guide. The new package needs one local lockfile update.
    starter = sdk / "tools/my-greeter"
    run(sys.executable, "tools/new-plugin.py", "my_greeter", "--name", "My Greeter", "--author", "Alex")
    run("cargo", "test", "--offline", "--lib", "-p", "my-greeter")
    run(sys.executable, "tools/my-greeter/package.py", "--output-dir", "target/plugins")
    # The only input to the native loader is the ZIP we just built in this fresh workspace.
    tests = starter / "tests"
    tests.mkdir(exist_ok=True)
    shutil.copyfile(ROOT / "tools/plugin-sdk-smoke.rs", tests / "install.rs")
    run("cargo", "test", "--locked", "--offline", "-p", "my-greeter", "--test", "install")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", type=Path, default=ROOT / "target/plugin-sdk")
    parser.add_argument("--offline", action="store_true")
    parser.add_argument("--with-wasm", action="store_true",
                        help="build the component host and test example guests, parity and isolation (requires wasm32-wasip2)")
    args = parser.parse_args()
    out = args.output_dir.resolve()
    out.mkdir(parents=True, exist_ok=True)
    if args.offline:
        os.environ["CARGO_NET_OFFLINE"] = "true"
    os.environ.setdefault("CARGO_TARGET_DIR", str(out / "cargo"))
    os.environ["CARGO_TARGET_DIR"] = str(Path(os.environ["CARGO_TARGET_DIR"]).resolve())
    os.environ.setdefault("CARGO_PROFILE_TEST_DEBUG", "0")
    with tempfile.TemporaryDirectory(dir=out) as folder:
        temp = Path(folder)
        archive = runpy.run_path(str(ROOT / "tools/package-plugin-sdk.py"))["package"](temp)
        smoke_test(extract_sdk(archive, temp), args.offline, args.with_wasm)
        with archive.open("rb") as file:
            digest = hashlib.file_digest(file, "sha256").hexdigest()
        archive.replace(out / archive.name)
        (out / (archive.name + ".sha256")).write_text(f"{digest}  {archive.name}\n", encoding="ascii", newline="\n")
        print("Verified SDK:", out / archive.name)


if __name__ == "__main__":
    main()
