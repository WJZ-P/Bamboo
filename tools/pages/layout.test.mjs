// Check against the workload generator itself, including the two additional rows at 3,072.
import { execFileSync } from "node:child_process";
import assert from "node:assert/strict";
import test from "node:test";
import { circuit, machine, spawnCell } from "./layout.mjs";

function setup(kind, count) {
  const source = "import json,stress,sys\nprint(json.dumps(stress.BUILDERS[sys.argv[1]](int(sys.argv[2]))))";
  const python = process.env.PYTHON || (process.platform === "win32" ? "python" : "python3");
  return JSON.parse(
    execFileSync(python, ["-B", "-c", source, kind, String(count)], {
      cwd: new URL("../bench-vs/", import.meta.url),
      maxBuffer: 8 * 1024 * 1024,
      encoding: "utf8",
    }),
  );
}

test("5,000 mobs start on the same cells as the stress commands", () => {
  const { commands } = setup("crowd", 5000);
  const summon = commands.filter((line) => line.startsWith("summon "));
  assert.equal(summon.length, 5000);
  summon.forEach((line, i) => {
    const [x, z] = spawnCell(i);
    assert.deepEqual(line.split(" ").slice(2, 5).map(Number), [24 + x, 220, 8 + z]);
  });
  assert.ok(commands.includes("fill 16 219 0 31 224 15 glass hollow"));
  assert.ok(commands.includes("setblock 24 223 8 stone"));
});

for (const [kind, count, x0, z0] of [
  ["arrays", 3072, -56, -55],
  ["clocks", 8000, -56, -52],
]) {
  test(kind + " placement and circuit match the real workload", () => {
    const { commands, watch } = setup(kind, count);
    assert.equal(watch.length, count);
    const blocks = circuit(kind);
    const lamp = blocks.find(([id]) => id === "lamp")[1];
    const last = lamp - 1;
    const radius = kind === "arrays" ? 7 : 0;
    const set = new Set(commands);
    for (let i = 0; i < count; i++) {
      const [dx, dy, dz] = machine(kind, i);
      const x = x0 + dx,
        y = 220 + dy,
        z = z0 + dz;
      assert.equal(watch[i], [x + last, y, z].join(","));
      assert.ok(set.has("setblock " + [x + lamp, y, z].join(" ") + " redstone_lamp"));
      assert.ok(set.has("setblock " + [x, y, z].join(" ") + " observer[facing=east]"));
      assert.ok(set.has("setblock " + [x + 1, y, z].join(" ") + " observer[facing=west]"));
      assert.ok(set.has("fill " + [x + 2, y - 1, z - radius, x + last, y - 1, z + radius].join(" ") + " stone"));
      if (radius) assert.ok(set.has("setblock " + [x + 2, y, z].join(" ") + " repeater[facing=west,delay=1]"));
    }
    const dust = blocks.filter(([type]) => type === "dust");
    assert.equal(dust.length, radius ? 224 : 12);
    assert.equal(new Set(blocks.map(([, x, z]) => [x, z].join())).size, blocks.length);
    assert.ok(dust.every(([, x, z]) => x >= 2 && x <= last && Math.abs(z) <= radius));
  });
}
