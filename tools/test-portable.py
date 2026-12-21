"""Launch the unpacked programs from an unrelated cwd, move their folder, and reopen it."""
import argparse
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import tempfile
import time
from urllib.request import build_opener, ProxyHandler, Request


def cli(root, cwd, env, read_back):
    binary = root / "bin" / ("bamboo.exe" if os.name == "nt" else "bamboo")
    marker = "portable_world_roundtrip"
    action = ("data get storage bamboo:portable probe" if read_back else
              f'data modify storage bamboo:portable probe set value "{marker}"')
    stream = root / "test-output.txt"
    with stream.open("wb") as out, subprocess.Popen(
        [binary, "127.0.0.1:0"], cwd=cwd, env=env, stdin=subprocess.PIPE, stdout=out,
        stderr=subprocess.STDOUT,
    ) as proc:
        try:
            proc.stdin.write((action + "\nlist\n").encode())
            proc.stdin.flush()
            deadline = time.monotonic() + 90
            while "There are 0 of a max" not in stream.read_text(errors="replace"):
                if proc.poll() is not None or time.monotonic() > deadline:
                    raise RuntimeError(stream.read_text(errors="replace"))
                time.sleep(0.1)
            proc.stdin.write(b"stop\n")
            proc.stdin.flush()
            assert proc.wait(timeout=90) == 0, stream.read_text(errors="replace")
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
    if read_back:
        assert marker in stream.read_text(errors="replace"), stream.read_text(errors="replace")
    assert (root/"world/level.dat").stat().st_size and (root/"logs/latest.log").exists()
    assert (root/"bamboo.toml").is_file() and not any(cwd.iterdir())
    if not read_back:
        subprocess.run([binary, "--backup"], cwd=cwd, env=env, check=True, timeout=60)
    (backup,) = (root/"backups").glob("*.zip")
    subprocess.run([binary, "--verify-backup", backup.name], cwd=cwd, env=env, check=True, timeout=60)
    result = subprocess.check_output([binary, "--check-plugins"], cwd=cwd, env=env, timeout=30)
    assert b"1 ready, 0 skipped" in result, result
    assert (root/"custom plugins/bamboo_welcome/config.toml").is_file()


def panel(root, cwd, env):
    token = secrets.token_hex(24)
    binary = root / "bin" / ("bamboo-panel.exe" if os.name == "nt" else "bamboo-panel")
    with subprocess.Popen([binary, "--port", "0"], env=dict(env, BAMBOO_PANEL_TOKEN=token),
                          cwd=cwd, stdout=subprocess.PIPE) as proc:
        try:
            url = next(line.decode().split()[-1] for line in proc.stdout
                       if line.startswith(b"Bamboo panel http://127.0.0.1:"))
            def rpc(method):
                req = Request(url+"api", data=json.dumps({"method":method}).encode(),
                              headers={"Authorization":"Bearer "+token,"Content-Type":"application/json"})
                with build_opener(ProxyHandler({})).open(req, timeout=30) as response:
                    return json.load(response)
            assert Path(rpc("load_settings")["serverDirectory"]).samefile(root)
            assert Path(rpc("list_plugins")["directory"]).samefile(root/"custom plugins")
            assert len(rpc("list_backups")) == 1
        finally:
            proc.terminate()
            proc.wait(timeout=30)


def desktop(root, cwd, env):
    # Only open the console. No world is running when the test process is closed.
    proc = subprocess.Popen([root / "Bamboo.exe"], cwd=cwd, env=env)
    try:
        deadline = time.monotonic() + 45
        while not (root/".bamboo-webview").is_dir() or not (root/"logs").is_dir():
            if proc.poll() is not None or time.monotonic() > deadline:
                raise RuntimeError(f"Portable desktop did not initialize (exit={proc.poll()})")
            time.sleep(0.2)
        time.sleep(3)
        assert proc.poll() is None, "desktop exited during startup"
        assert not (Path(env["APPDATA"])/"com.wjz.bamboo/server").exists()
        assert not (Path(env["LOCALAPPDATA"])/"com.wjz.bamboo").exists()
    finally:
        if proc.poll() is None:
            proc.terminate()
        proc.wait(timeout=15)
        # Let WebView2 release the temporary profile before Windows removes the tree.
        time.sleep(2)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bundle", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        here = Path(tmp).resolve()
        cwd = here/"foreign working directory"
        cwd.mkdir()
        root = here/"first copy"
        moved = here/"移动 Bamboo"
        shutil.copytree(args.bundle, root)
        assert (root/"bamboo.portable").is_file()
        env = dict(os.environ, RUST_LOG="info")
        for name in ("APPDATA", "LOCALAPPDATA"):
            (here/name).mkdir()
            env[name] = str(here/name)
        (root/"server.properties").write_text(
            "server-ip=127.0.0.1\nserver-port=0\nlevel-type=minecraft:flat\n"
            "level-seed=0\nview-distance=3\nsimulation-distance=3\nonline-mode=false\n"
        )
        custom = root/"custom plugins"
        custom.mkdir()
        shutil.copyfile(root/"optional-plugins/bamboo_welcome.zip",custom/"bamboo_welcome.zip")
        (root/"desktop-plugins.json").write_text(json.dumps(custom.name))
        cli(root,cwd,env,False)
        shutil.move(root,moved)
        cli(moved,cwd,env,True)
        panel(moved,cwd,env)
        if os.name == "nt":
            desktop(moved,cwd,env)
        assert not root.exists() and not any(cwd.iterdir())
        print("Portable directory, plugin data, backup and world survived relocation")


if __name__ == "__main__":
    main()
