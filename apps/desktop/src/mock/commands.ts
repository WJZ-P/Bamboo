import { log } from "./logs";
import { crowd, leave, moveTo, whitelistOn } from "./players";
import { requireRunning, server } from "./server";
import { fileSettings, writeSetting } from "./settings";
import { world } from "./world";
import { refuse } from "./stage";

/** 仿几条常用命令。输出和真的一样是整行的英文，也照样进日志。 / A few common commands, output in English as in the real one. */
export async function runCommand(line: string): Promise<{ ok: boolean; output: string[] }> {
  requireRunning();
  const text = line.trim().replace(/^\//, "");
  if (!text) throw refuse("命令是空的。", "The command is empty.");
  log("INFO", "bamboo_desktop::console", `> ${text}`);
  const [name, ...rest] = text.split(/\s+/);
  const words = rest.join(" ");
  const say = (...output: string[]) => {
    output.forEach((each) => log("INFO", "mc_bamboo_command", each));
    return { ok: true, output };
  };
  const wrong = (...output: string[]) => {
    output.forEach((each) => log("ERROR", "mc_bamboo_command", each));
    return { ok: false, output };
  };
  switch (name) {
    case "list":
      return say(`There are ${crowd().length} of a max of ${fileSettings().maxPlayers} players online: ${crowd().map((each) => each.name).join(", ")}`);
    case "whitelist":
      if (words !== "on" && words !== "off") return wrong("Unknown or incomplete command, see below for error", `${text}<--[HERE]`);
      whitelistOn(words === "on");
      writeSetting("whiteList", words === "on");
      return say(`Whitelist is now turned ${words}`);
    case "say":
      world.say({ text: words, to: null });
      return say();
    case "kick": {
      const player = crowd().find((each) => each.name === rest[0]);
      if (!player) return wrong("No player was found");
      leave(player.uuid, "kicked", rest.slice(1).join(" ") || null);
      return say(`Kicked ${player.name}: ${rest.slice(1).join(" ") || "Kicked by an operator"}`);
    }
    case "time":
      if (rest[0] === "set") {
        const to = rest[1] as "day";
        await world.change_world({ change: { kind: "time", to: Number.isNaN(Number(to)) ? to : Number(to) } });
        return say(`Set the time to ${rest[1]}`);
      }
      return wrong("Unknown or incomplete command, see below for error", `${text}<--[HERE]`);
    case "weather":
      await world.change_world({ change: { kind: "weather", to: rest[0] as "clear" } });
      return say(`Set the weather to ${rest[0]}`);
    case "save-all":
      await world.save_world();
      return say("Saving the game (this may take a moment!)", "Saved the game");
    // 地图上「传人过来」：`execute in <维度> run spreadplayers <x> <z> … <uuid>`。
    case "execute": {
      const player = crowd().find((each) => each.uuid === rest.at(-1));
      if (rest[3] !== "spreadplayers" || !player) return wrong("No player was found");
      moveTo(player.uuid, rest[1], Number(rest[4]), Number(rest[5]));
      return say(`Spread 1 player(s) around ${rest[4]}, ${rest[5]} with an average distance of 0.00 block(s) apart`);
    }
    case "seed":
      return say("Seed: [-4172144997902289642]");
    case "stop":
      void server.stop_server({ force: false });
      return say("Stopping the server");
    default:
      return wrong("Unknown or incomplete command, see below for error", `${text}<--[HERE]`);
  }
}
