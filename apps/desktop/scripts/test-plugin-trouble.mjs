// Node 24: node --test apps/desktop/scripts/test-plugin-trouble.mjs
import assert from "node:assert/strict";
import test from "node:test";

import { isTroubled, isWanted, pendingText } from "../src/lib/plugins.ts";
import { explain, platform, troubleOf } from "../src/lib/pluginTrouble.ts";
import { pluginsView } from "../src/mock/plugins.ts";

const { plugins, trouble } = pluginsView("/plugins", true, 0, -1);
const find = (id) => plugins.find((plugin) => plugin.id === id);
const why = (facts) => explain(null, facts, plugins).why;

test("every plugin that did not load says why and what to do", () => {
  for (const plugin of plugins.filter(isTroubled)) {
    const told = troubleOf(plugin, plugins);
    assert.ok(told.why.length > 5 && told.fix.length > 5, plugin.id);
    assert.doesNotMatch(told.why + told.fix, /undefined|null|\[object/);
  }
  assert.equal(plugins.filter(isTroubled).length, trouble);
  assert.equal(troubleOf(find("greeter"), plugins), null);
  assert.equal(troubleOf(find("welcome"), plugins), null);
  assert.equal(troubleOf(find("economy"), plugins).mild, true);
});

test("reasons name plugins, versions and platforms the way people do", () => {
  assert.match(troubleOf(find("quests"), plugins).why, /「Coins」的 >=4 版本，装着的是 3\.2\.1/);
  assert.match(why({ kind: "abi", needs: "1.0", host: "2.1" }), /旧版/);
  assert.match(why({ kind: "abi", needs: "1.10", host: "1.9" }), /更新的 Bamboo/);
  assert.equal(why({ kind: "manifest", line: 3, key: "id" }), "它的 plugin.toml 第 3 行「id」写错了。");
  assert.equal(why({ kind: "manifest", line: null, key: null }), "它的 plugin.toml 写错了。");
  const wanted = "aarch64-apple-darwin";
  assert.match(why({ kind: "missingLibrary", wanted, has: ["x86_64-pc-windows-msvc"] }), /没有 macOS ARM64 能用的，只有 Windows x64 的/);
  assert.match(why({ kind: "missingLibrary", wanted, has: [wanted] }), /文件名/);
  assert.match(why({ kind: "badLibrary", why: "system", found: "linux" }), /别的系统做的（linux）/);
  assert.doesNotMatch(why({ kind: "badLibrary", why: "system", found: "" }), /（/);
  assert.equal(platform("x86_64-pc-windows-msvc"), "Windows x64");
  assert.equal(platform("riscv64-unknown-haiku"), "riscv64-unknown-haiku");
});

test("the switch shows what the next start will do", () => {
  const greeter = find("greeter");
  assert.equal(isWanted(greeter), true);
  assert.equal(isWanted({ ...greeter, pending: "off" }), false);
  assert.equal(isWanted(find("welcome")), false);
  assert.equal(isWanted({ ...find("welcome"), pending: "on" }), true);
  assert.equal(isWanted(find("teams")), true);
  assert.equal(pendingText({ ...greeter, pending: "update", pendingVersion: "2.0" }), "重启后换成 2.0");
});
