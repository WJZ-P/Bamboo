// Node 24: node --test apps/desktop/scripts/test-player-actions.mjs
import assert from "node:assert/strict";
import test from "node:test";
import { playerCommand, playerTargetError, playerTextError } from "../src/lib/playerActions.ts";

const player = { name: "Panda_17", uuid: "6207bb07-a57a-4374-81c4-6e39d443fff1" };
const other = { name: "Zhuzi", uuid: "66197a2f-f9c9-4167-99f9-67c7c378c3b0" };
const snapshot = { running: true, startedAtMs: 245, players: [player, other] };
const message = { player, kind: "message", startedAtMs: 245 };
const kick = { ...message, kind: "kick" };

test("player operations accept only a single literal name and fixed console verbs", () => {
  assert.deepEqual(playerCommand(message, snapshot, "  请回到 /home  "), { command: "msg Panda_17 请回到 /home" });
  assert.deepEqual(playerCommand(kick, snapshot, " 维护中，请稍后重连 "), { command: "kick Panda_17 维护中，请稍后重连" });
  assert.deepEqual(playerCommand(kick, snapshot, "  "), { command: "kick Panda_17" });
  assert.ok(playerCommand(message, snapshot, "  ").error);
  assert.ok(playerCommand({ ...message, kind: "say" }, snapshot, "test").error);
  for (const name of ["", "@a", "@p", "Someone else", "x\n", "a-b", "a.b", "a".repeat(17), "玩家", player.uuid]) {
    const target = { ...player, name };
    for (const action of [kick, message]) {
      const result = playerCommand({ ...action, player: target }, { ...snapshot, players: [target] }, "test");
      assert.ok(result.error, name);
      assert.equal(result.command, undefined);
    }
  }
});

test("match both identity and server instance, rejecting case-insensitive duplicates", () => {
  assert.equal(playerTargetError(message, snapshot), null);
  for (const change of [
    { running: false },
    { startedAtMs: 246 },
    { startedAtMs: null },
    { players: [other] },
    { players: [{ ...other, name: player.name }] },
    { players: [{ ...player, name: "Renamed" }] },
    { players: [player, { ...other, name: "panda_17" }] },
  ]) {
    for (const action of [kick, message]) {
      assert.ok(playerCommand(action, { ...snapshot, ...change }, "test").error);
    }
  }
});

test("one message argument, no selectors or multiline text, up to 256 Unicode characters", () => {
  for (const kind of ["message", "kick"]) {
    for (const text of ["@a", "hello @s", "x＠p", "a\nb", "hello\r", "\tx", "a\u0000", "x\u0085", "a\u2028", "\u2029", "\udfff"]) {
      assert.ok(playerTextError(kind, text), JSON.stringify(text));
    }
    assert.equal(playerTextError(kind, "🪴".repeat(256)), null);
    assert.ok(playerTextError(kind, "🪴".repeat(257)));
  }
});
