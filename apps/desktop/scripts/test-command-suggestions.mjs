// Node 24: node --test apps/desktop/scripts/test-command-suggestions.mjs
import assert from "node:assert/strict";
import test from "node:test";
import { matchingCommands, pluginSuggestions } from "../src/components/console/commandSuggestions.ts";
import { pluginsView } from "../src/mock/plugins.ts";

const builtins = [
  { text: "help", hint: "Help" },
  { text: "list", hint: "Players" },
  { text: "time set day", hint: "Day" },
];

const enabled = (id, ...commands) => ({ id, name: id, state: "enabled", commands });
const names = options => options.map(o => o.text);
const options = (...plugins) => pluginSuggestions({ running: true, plugins });

test("offer loaded commands with origin name, not dry scans or disabled registrations", () => {
  const stopped = pluginsView("/test", false, 0, -1);
  const running = pluginsView("/test", true, 0, -1);
  assert.deepEqual(pluginSuggestions(stopped), []);
  assert.deepEqual(pluginSuggestions({ ...running, running: false }), []);
  const live = pluginSuggestions(running);
  assert.ok(!live.some(o => o.root === "shop"));
  assert.deepEqual(names(matchingCommands("/PaY", builtins, live)), ["economy:pay "]);
  assert.deepEqual(matchingCommands("eco:pay", builtins, live), []);
  assert.match(matchingCommands("economy:pa", builtins, live)[0].hint, /Coins/);
  assert.deepEqual(options(...["ready", "skipped", "disabled"].map(state => ({ ...enabled("mock", "foo"), state }))), []);
});

test("a vanilla collision and two matching plugins remain distinct", () => {
  const cmds = options(enabled("first", "help", "help"), enabled("second", "help"));
  assert.deepEqual(names(matchingCommands("he", builtins, cmds)), ["help", "first:help ", "second:help "]);
  assert.deepEqual(names(matchingCommands("/second:", builtins, cmds)), ["second:help "]);
  assert.deepEqual(names(matchingCommands("time set d", builtins, cmds)), ["time set day"]);
  assert.deepEqual(matchingCommands("", builtins, cmds), []);
  assert.deepEqual(matchingCommands("second:help ", builtins, cmds), []);
});

test("only valid ABI literals can become input, never plugin descriptions or arbitrary strings", () => {
  const bad = ["", "UPPER", "ok bad", "a:b", "foo-bar", "foo\nbar", "/help", "@a"];
  assert.deepEqual(options(enabled("foo", ...bad), ...bad.map(id => enabled(id, "go"))), []);
  assert.deepEqual(names(options({ ...enabled("plugin_1", "go"), name: "hello\nworld" })), ["plugin_1:go "]);
});

test("a long prefix list is bounded; a specific namespace still finds its commands", () => {
  const commands = options(...Array.from({ length: 90 }, (_, i) => enabled("plug" + i, "run")));
  assert.equal(matchingCommands("run", [], commands).length, 24);
  assert.deepEqual(names(matchingCommands("plug89:r", [], commands)), ["plug89:run "]);
});
