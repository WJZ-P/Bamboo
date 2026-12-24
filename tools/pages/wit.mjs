// The component contract follows the native one at its own pace. Read its version and the list of
// what it does not carry yet or never will, so the pages can label those instead of failing.
import { readFileSync } from "node:fs";

const read = name => readFileSync(new URL("../../" + name, import.meta.url), "utf8").replaceAll("\r", "");

export const version = read("plugins/wasm-host/Cargo.toml").match(/^version = "([^"]+)"/m)[1];
export const folder = "plugins/wasm-host/wit/" + version + "/";

const lists = read("plugins/wasm-host/wit/pending.py");
function names(list) {
  // An empty list is written set().
  const body = lists.match(new RegExp("^" + list + ' = set\\((?:"""([^"]*)""")?', "m"));
  if (!body) throw Error("Missing " + list + " in wit/pending.py");
  return new Set((body[1] ?? "").trim().split(/\s+/).filter(Boolean));
}
export const pendingFunctions = names("FUNCTIONS");
export const neverFunctions = names("NEVER");
export const pendingEvents = names("EVENTS");
