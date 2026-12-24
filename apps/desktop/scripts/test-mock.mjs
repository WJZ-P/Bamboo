// The fake backend answers everything the UI can ask. Node 24: node --test apps/desktop/scripts/test-mock.mjs
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";

import { PARAMS, readParams, SCENES, sceneUrl } from "../src/mock/scenes.ts";

const read = (folder) => {
  const directory = new URL(`../src/${folder}/`, import.meta.url);
  return readdirSync(directory).filter((name) => name.endsWith(".ts")).map((name) => readFileSync(new URL(name, directory), "utf8")).join("\n");
};

test("every request of the contract has an answer", () => {
  const asked = [...read("api").matchAll(/\binvoke<.*?>\(\s*"(\w+)"/gs)].map(([, name]) => name);
  const mock = read("mock");
  assert.ok(asked.length > 45, "found the requests");
  assert.deepEqual(asked.filter((name) => !new RegExp(`^  (async )?${name}[:(]`, "m").test(mock)), []);
});

test("scenes only use known parameters, and the address wins over the scene", () => {
  for (const [name, scene] of Object.entries(SCENES)) {
    for (const key of Object.keys(scene)) assert.ok(key in PARAMS, `${name}: ${key}`);
  }
  assert.equal(readParams("").state, "running");
  assert.deepEqual(readParams("?scene=lag&players=40"), { state: "running", players: "40", lag: "mobs", scene: "lag" });
  const url = new URL(sceneUrl("http://localhost:1420/", "offline", { lang: "en", quiet: "" }, "#/perf"));
  assert.equal(url.searchParams.get("host"), "panel", "the page looks at it before the scene is read");
  assert.equal(url.searchParams.has("quiet"), false);
  assert.equal(url.hash, "#/perf");
});
