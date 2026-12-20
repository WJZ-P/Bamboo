"""Render the 48-second Bamboo film from local, user-supplied materials."""

import argparse
import base64
import json
import os
import subprocess
import sys
from pathlib import Path
from zipfile import ZipFile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
OUT = Path(os.environ.get("TEASER_OUT", ROOT / "target/teaser")).resolve()


def run(*args):
    subprocess.run(
        args, cwd=ROOT, check=True, env=dict(os.environ, TEASER_OUT=str(OUT))
    )


def materialize(client, assets, index_name):
    index = json.loads((assets / "indexes" / (index_name + ".json")).read_bytes())[
        "objects"
    ]
    textures = {}
    for i in range(6):
        name = f"minecraft/textures/gui/title/background/panorama_{i}.png"
        digest = index[name]["hash"]
        if len(digest) != 40 or any(ch not in "0123456789abcdef" for ch in digest):
            raise ValueError(f"Invalid asset index entry: {name}")
        data = (assets / "objects" / digest[:2] / digest).read_bytes()
        if len(data) != index[name]["size"]:
            raise ValueError(f"Incomplete panorama: {name}")
        textures[str(i)] = base64.b64encode(data).decode()
    with ZipFile(client) as jar:
        for name in (
            "oak_log",
            "stone",
            "dirt",
            "sand",
            "oak_planks",
            "redstone_lamp_on",
        ):
            data = jar.read(f"assets/minecraft/textures/block/{name}.png")
            textures[name] = base64.b64encode(data).decode()
    (OUT / "pixels.json").write_text(json.dumps(textures), encoding="utf8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--client", required=True, type=Path, help="local Java 26.3 client JAR"
    )
    parser.add_argument(
        "--assets", required=True, type=Path, help="client assets directory"
    )
    parser.add_argument("--index", default="34")
    parser.add_argument("--reuse-recording", action="store_true")
    parser.add_argument("--stills", action="store_true")
    args = parser.parse_args()
    OUT.mkdir(parents=True, exist_ok=True)
    materialize(args.client, args.assets, args.index)
    if not args.reuse_recording:
        run("node", HERE / "record.cjs")
    if args.stills:
        run("node", HERE / "render.cjs", "stills")
        return
    run(sys.executable, HERE / "score.py")
    run("node", HERE / "render.cjs", "movie")
    mp4 = OUT / "Bamboo-50ms-1080p.mp4"
    run(
        "ffmpeg",
        "-v",
        "error",
        "-y",
        "-i",
        OUT / "video0.mp4",
        "-i",
        OUT / "pulse.wav",
        "-c:v",
        "copy",
        "-c:a",
        "aac",
        "-b:a",
        "256k",
        "-movflags",
        "+faststart",
        "-metadata",
        "title=Bamboo · 一刻，50 毫秒",
        "-metadata",
        "comment=Bamboo 0.1.0-beta.1 | 历史压测场景还原 + Windows 本机面板实录 | github.com/WJZ-P/Bamboo",
        mp4,
    )
    run(
        "ffmpeg",
        "-v",
        "error",
        "-ss",
        "5.96",
        "-i",
        mp4,
        "-frames:v",
        "1",
        "-q:v",
        "1",
        "-y",
        OUT / "Bamboo-cover.jpg",
    )
    print(mp4)


if __name__ == "__main__":
    main()
