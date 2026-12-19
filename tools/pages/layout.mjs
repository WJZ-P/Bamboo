// Coordinates in tools/bench-vs/stress.py, relative to the first machine at y=220.
export function machine(kind, i) {
  if (kind === "clocks") return [(i % 10) * 16, Math.floor(i / 400) * 5, (Math.floor(i / 10) % 40) * 3];
  const extra = i - 2560;
  let layer = Math.floor(i / 64);
  let z = (Math.floor(i / 8) % 8) * 18;
  if (extra >= 0) {
    z = 63 + (extra % 16 < 8 ? -1 : 1) * (81 + Math.floor(extra / 640) * 18);
    layer = Math.floor((extra % 640) / 16);
  }
  return [(i % 8) * 20, layer < 20 ? 5 * layer : 95 - 5 * layer, z];
}

export function circuit(kind) {
  const array = kind === "arrays";
  const last = array ? 16 : 13;
  const radius = array ? 7 : 0;
  const blocks = [
    ["observer", 0, 0],
    ["observer", 1, 0],
    ["lamp", last + 1, 0],
  ];
  for (let x = 2; x <= last; ++x) {
    for (let z = -radius; z <= radius; ++z) {
      blocks.push([array && x === 2 && z === 0 ? "repeater" : "dust", x, z]);
    }
  }
  return blocks;
}

// Local block centres relative to the middle of the 16×16 enclosure.
export function spawnCell(i) {
  return [(i % 14) - 6.5, (Math.floor(i / 14) % 14) - 6.5];
}
