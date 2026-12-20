"""从本地客户端读取贴图，不解包、不改动原文件。仅更新贴图时需要 Pillow。

    python tools/pages/extract-textures.py path/to/client.jar
    python tools/pages/extract-textures.py path/to/client.jar --check

Read RGBA pixels from a local client JAR. --check compares the JS decoder's
output to every source pixel. Neither the JAR nor Pillow is needed by Pages.
"""

import argparse
import json
from pathlib import Path
import subprocess
from zipfile import ZipFile

from PIL import Image

HERE = Path(__file__).resolve().parent
OUTPUT = HERE / "textures.generated.json"
TERRAIN_OUTPUT = HERE / "terrain.generated.json"
SOURCES = {
    "zombie": "entity/zombie/zombie",
    "player": "entity/player/wide/steve",
    "redstone": "item/redstone",
}
for block in (
    "stone", "smooth_stone", "glass",
    "observer_front", "observer_side", "observer_top", "observer_back", "observer_back_on",
    "repeater", "repeater_on", "redstone_torch", "redstone_torch_off",
    "redstone_lamp", "redstone_lamp_on", "redstone_dust_dot", "redstone_dust_line0",
    "redstone_dust_line1", "redstone_dust_overlay",
):
    SOURCES[block] = "block/" + block

# Keep the page backdrop out of the lazily loaded benchmark's WebGL bundle.
TERRAIN = {name: "block/" + name for name in (
    "grass_block_top", "grass_block_side", "grass_block_side_overlay", "dirt",
    "dirt_path_top", "coarse_dirt", "moss_block", "mossy_cobblestone",
    "short_grass", "poppy", "oxeye_daisy", "dandelion", "cornflower",
    "birch_planks", "andesite", "granite", "tuff", "deepslate", "bedrock",
    "coal_ore", "iron_ore", "copper_ore", "emerald_ore",
    "deepslate_gold_ore", "deepslate_lapis_ore", "deepslate_redstone_ore", "deepslate_diamond_ore",
)}


def encode(image):
    # 每个字符是一格：'!' 对应第一种颜色，按从左上到右下首次出现的顺序编号。
    indices = {}
    rows = []
    for y in range(image.height):
        row = []
        for x in range(image.width):
            color = bytes(image.getpixel((x, y))).hex()
            index = indices.setdefault(color, len(indices))
            if index >= 94:
                raise ValueError("Texture exceeds the 94 printable ASCII palette entries")
            row.append(chr(33 + index))
        rows.append("".join(row))
    return {"palette": list(indices), "rows": rows}


def check(images):
    # Exercise the exact decoder used by both the site builder and the WebGL scene.
    script = """
        import { pixels } from "./texture-data.mjs";
        import terrain from "./terrain.generated.json" with { type: "json" };
        for (const name of process.argv.slice(1)) {
            const { width, height, data } = pixels(name, Object.hasOwn(terrain, name) ? terrain : undefined);
            console.log(JSON.stringify([name, width, height, Buffer.from(data).toString("hex")]));
        }
    """
    decoded = subprocess.run(
        ["node", "--input-type=module", "-e", script, *images],
        cwd=HERE, check=True, stdout=subprocess.PIPE,
    )
    for expected, line in zip(images, decoded.stdout.splitlines(), strict=True):
        name, width, height, rgba = json.loads(line)
        image = images[expected]
        if name != expected or (width, height) != image.size or bytes.fromhex(rgba) != image.tobytes():
            raise SystemExit(f"Decoded RGBA mismatch: {expected}")
    print(f"Verified {len(images)} textures, {sum(im.width * im.height for im in images.values())} RGBA pixels")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("client", type=Path)
    parser.add_argument("--check", action="store_true", help="verify the committed data without writing")
    args = parser.parse_args()
    images = {}
    with ZipFile(args.client) as jar:
        for name, source in (SOURCES | TERRAIN).items():
            with jar.open(f"assets/minecraft/textures/{source}.png") as stream, Image.open(stream) as image:
                images[name] = image.convert("RGBA")
    if args.check:
        check(images)
    else:
        for output, group in ((OUTPUT, SOURCES), (TERRAIN_OUTPUT, TERRAIN)):
            textures = {name: encode(images[name]) for name in group}
            output.write_text(json.dumps(textures, indent=2) + "\n", encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
