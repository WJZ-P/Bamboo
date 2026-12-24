import type { LagDetail, LagReport } from "../api";

/** 演示「服务器为什么卡」：`mobs`、`machines`、`cpu`、`stuck`、`past`，不写就是运行正常。 */
export function demoLag(scene: string | null, nowMs: number): LagReport {
  const calm: LagReport = { now: null, last: null, hitch: null, online: 9, laggy: [], disk: null };
  const mobs: LagDetail = {
    sinceMs: nowMs - 40_000,
    untilMs: null,
    causes: [{ kind: "work", cost: "entities" }],
    place: { kind: "area", dimension: "minecraft:overworld", players: ["Lapis_Lin", "RedstoneLi"], playerCount: 2 },
    island: 2,
    tps: 11.3,
    targetTps: 20,
    tickMs: 123.4,
    costs: [
      { kind: "entities", ms: 98.2 },
      { kind: "sending", ms: 11.7 },
      { kind: "redstone", ms: 6.4 },
    ],
    spots: [
      {
        dimension: "minecraft:overworld", x: -736, y: 65, z: 377, ms: 71.2, entities: 352,
        kinds: [{ id: "minecraft:zombie", count: 212 }, { id: "minecraft:skeleton", count: 140 }],
        blocks: [], players: ["Lapis_Lin"],
      },
    ],
    entities: 1530,
    functions: [],
    plugins: [],
    machine: { system: 22, server: 14 },
  };
  switch (scene) {
    case "mobs":
    case "stuck":
      return { ...calm, now: mobs };
    case "machines":
      return {
        ...calm,
        now: {
          ...mobs,
          causes: [{ kind: "work", cost: "machines" }, { kind: "cpuElsewhere", percent: 71.4, program: "HandBrakeCLI", programPercent: 68 }],
          place: { kind: "area", dimension: "minecraft:the_nether", players: ["Notch_Fan_With_16", "Alex", "Builder", "Miner"], playerCount: 7 },
          costs: [{ kind: "machines", ms: 80 }, { kind: "redstone", ms: 30 }],
          spots: [{
            dimension: "minecraft:the_nether", x: -120, y: 98, z: 455, ms: 101, entities: 3,
            kinds: [{ id: "minecraft:hopper_minecart", count: 3 }],
            blocks: [{ id: "minecraft:hopper", count: 21480 }, { id: "minecraft:comparator", count: 960 }],
            players: ["Notch_Fan_With_16", "Alex"],
          }],
        },
        laggy: [{ name: "Far_Away", ms: 640 }],
        disk: { ms: 210, waiting: 14 },
      };
    case "cpu":
      return {
        ...calm,
        now: {
          ...mobs,
          causes: [{ kind: "cpuElsewhere", percent: 88, program: "HandBrakeCLI", programPercent: 81 }],
          place: { kind: "process" },
          island: null,
          tps: 13.2,
        },
      };
    case "past":
      return { ...calm, last: { ...mobs, sinceMs: nowMs - 600_000, untilMs: nowMs - 480_000 } };
    default:
      return calm;
  }
}
