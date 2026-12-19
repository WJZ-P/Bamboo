import { test } from "node:test";
import assert from "node:assert/strict";
import { compareSettings, incomingPatch } from "../src/settings/merge.ts";

const original = { port: 25565, maxPlayers: 20, motd: "Hello", forwardingSecret: "old" };

test("merges disjoint edits but does not commit a draft implicitly", () => {
  const mine = { ...original, maxPlayers: 40 };
  const server = { ...original, motd: "Updated", port: 25566 };
  const patch = incomingPatch(original, mine, server, new Set());
  assert.deepEqual(patch, { port: 25566, motd: "Updated" });
  assert.equal({ ...mine, ...patch }.maxPlayers, 40);
  assert.equal(server.maxPlayers, 20);
});

test("same final value is not a conflict and choices are per field", () => {
  const mine = { ...original, motd: "Hello there", maxPlayers: 30, forwardingSecret: "local" };
  const current = { ...original, motd: "Hello there", maxPlayers: 40, forwardingSecret: "remote" };
  const report = compareSettings(original, mine, current);
  assert.deepEqual(report.conflicts, ["maxPlayers", "forwardingSecret"]);
  assert.ok(!JSON.stringify(report).includes("remote"));
  assert.deepEqual(incomingPatch(original, mine, current, new Set(["maxPlayers"])),
    { motd: "Hello there", maxPlayers: 40 });
});

test("an incomplete numeric edit is kept until the user opts into the incoming number", () => {
  const mine = { ...original, port: NaN };
  const current = { ...original, port: 25568 };
  assert.deepEqual(compareSettings(original, mine, current).conflicts, ["port"]);
  assert.deepEqual(incomingPatch(original, mine, current, new Set()), {});
  assert.deepEqual(incomingPatch(original, mine, current, new Set(["port"])), { port: 25568 });
});
