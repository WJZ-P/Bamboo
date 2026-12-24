#!/usr/bin/env python3
"""Exercise an installed Windows or Linux CLI against a private disposable flat world."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
from zipfile import ZipFile


def check_legacy(binary, root):
    for marker in ("region", "DIM-1", "DIM1"):
        server = root / marker
        world = server / "world"
        (world / marker).mkdir(parents=True)
        (server / "server.properties").write_text("level-name=world\nonline-mode=false\n")
        (world / "level.dat").write_bytes(b"do not replace")
        (world / marker / "keep").write_bytes(b"old chunks")
        before = {p: p.read_bytes() if p.is_file() else None for p in world.rglob("*")}
        run = subprocess.run([binary, "--server-dir", server, "127.0.0.1:0"],
                             input=b"stop\n", capture_output=True, timeout=30)
        assert run.returncode != 0 and "旧版 Minecraft 的存档".encode() in run.stdout + run.stderr, run
        assert {p: p.read_bytes() if p.is_file() else None for p in world.rglob("*")} == before
    print("CLI rejected all three legacy layouts without changing their contents")


def check(binary, directory, plugins):
    # Even a help request should be side-effect free on an empty server.
    help_text = subprocess.check_output([binary, "--help"], cwd=directory, text=True, timeout=10)
    assert "--server-dir" in help_text and not any(directory.iterdir())
    if plugins:
        (directory / "plugins").mkdir()
        for name in ("bamboo_lands", "bamboo_essentials", "bamboo_welcome", "bamboo_menus", "wasm_host"):
            shutil.copyfile(plugins / f"{name}.zip", directory / "plugins" / f"{name}.zip")
    before = set(directory.rglob("*"))
    preflight = subprocess.check_output(
        [binary, "--server-dir", directory, "--check-plugins"], text=True, timeout=20,
    )
    assert f"{5 if plugins else 0} ready, 0 skipped. No libraries loaded." in preflight, preflight
    assert before == set(directory.rglob("*")), "offline preflight created files"
    print(preflight.strip())
    (directory / "server.properties").write_text(
        "server-ip=127.0.0.1\nserver-port=0\nlevel-type=minecraft:flat\n"
        "level-seed=0\nview-distance=3\nsimulation-distance=3\nonline-mode=false\n"
    )
    args = [binary, "--server-dir", directory, "127.0.0.1:0"]
    env = dict(os.environ, RUST_LOG="info")
    stream = directory / "output.txt"
    # TerminateProcess on Windows would bypass a graceful shutdown entirely.
    first_stop = "command" if os.name == "nt" else "signal"
    marker = "bamboo_saved_before_restart"
    for run, stop in enumerate((first_stop, "command")):
        with stream.open("w") as output, subprocess.Popen(
            args, env=env, stdin=subprocess.PIPE, stdout=output, stderr=output,
        ) as child:
            try:
                if plugins:
                    child.stdin.write(b"plugins\n")
                if run == 0:
                    child.stdin.write(f'data modify storage bamboo:install check set value "{marker}"\n'.encode())
                else:
                    child.stdin.write(b"data get storage bamboo:install check\n")
                child.stdin.write(b"list\n")
                child.stdin.flush()
                deadline = time.monotonic() + 60
                while "There are 0 of a max" not in stream.read_text(errors="replace"):
                    if child.poll() is not None or time.monotonic() > deadline:
                        raise RuntimeError("Server did not answer list:\n" + stream.read_text(errors="replace"))
                    time.sleep(0.1)
                if stop == "signal":
                    child.terminate()  # Linux SIGTERM, as sent by service managers.
                else:
                    child.stdin.write(b"stop\n")
                    child.stdin.flush()
                assert child.wait(timeout=60) == 0, stream.read_text(errors="replace")
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait()
        report = stream.read_text(errors="replace")
        assert "Bamboo stopped" in report
        if run:
            assert marker in report, f"world data did not survive restart:\n{report}"
        if plugins:
            for name in ("bamboo_lands", "bamboo_essentials", "bamboo_welcome", "bamboo_menus", "wasm_host"):
                assert f"[running] {name} " in report, report
            assert (directory / "plugins/bamboo_menus/config.toml").is_file()
            assert (directory / "plugins/bamboo_welcome/config.toml").is_file()
        assert (directory / "bamboo.toml").is_file()
        assert (directory / "world/level.dat").stat().st_size > 0
        print(f"CLI saved and stopped via {stop}")
    level = (directory / "world/level.dat").read_bytes()
    marker = (directory / "world/session.lock").read_bytes()
    subprocess.run([binary, "--server-dir", directory, "--backup"], check=True, timeout=60)
    (archive,) = (directory / "backups").glob("*.zip")
    with ZipFile(archive) as snapshot:
        assert snapshot.testzip() is None
        assert snapshot.read("world/level.dat") == level
        assert "world/session.lock" not in snapshot.namelist()
        assert all(path.startswith("world/") for path in snapshot.namelist())
        entries = [entry for entry in snapshot.infolist() if not entry.is_dir()]
        expected = f"{len(entries)} files, {sum(entry.file_size for entry in entries)} bytes uncompressed"
    verify = [binary, "--server-dir", directory, "--verify-backup", archive.name]
    result = subprocess.check_output(verify, text=True, timeout=60)
    assert expected in result, result
    print(result.strip())
    with archive.open("r+b") as dst:
        dst.truncate(os.fstat(dst.fileno()).st_size // 2)
    bad = subprocess.run(verify, capture_output=True, timeout=60)
    assert bad.returncode != 0 and b"Verified" not in bad.stdout
    assert (directory / "world/session.lock").read_bytes() == marker
    assert (directory / "world/level.dat").read_bytes() == level
    print("CLI offline archive matches the saved world; truncated copy rejected")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--plugins", type=Path, help="test the bundled ZIPs built from this checkout")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="bamboo legacy ") as scratch:
        check_legacy(args.binary.resolve(strict=True), Path(scratch))
    with tempfile.TemporaryDirectory(prefix="bamboo CLI ") as scratch:
        check(args.binary.resolve(strict=True), Path(scratch), args.plugins)
