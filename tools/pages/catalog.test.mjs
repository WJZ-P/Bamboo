import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { catalog, validateCatalog } from "./catalog.mjs";

const entries = JSON.parse(readFileSync(new URL("../../plugins/catalog.json", import.meta.url), "utf8"));
const example = {
  id: "test_plugin", name: "Example", author: "Test", version: "1.0.0", abi: "1.3",
  language: "Rust", runtime: "wasm", category: "tools",
  description: { zh: "示例", en: "Example plugin" }, commands: [], source: "https://example.org/plugin",
};

test("repository entries are valid and link to real sources", () => {
  const page = catalog(entries);
  for (const entry of entries.filter(p => p.source.startsWith("plugins/"))) {
    const manifest = readFileSync(new URL(`../../${entry.source}/plugin.toml`, import.meta.url), "utf8");
    for (const key of ["id", "name", "version"]) assert.ok(manifest.includes(`${key} = "${entry[key]}"`));
    assert.ok(page.includes(`id="${entry.id}"`));
    assert.ok(page.includes(`target/plugin-packages/${entry.id}.zip`));
  }
});

test("metadata is mandatory, IDs and names are unique", () => {
  for (const key of Object.keys(example)) {
    const row = { ...example };
    delete row[key];
    assert.throws(() => validateCatalog([row]), new RegExp(key));
  }
  for (const bad of [
    { id: "../foo" }, { id: "sky" }, { version: "0.1" }, { abi: 1.3 }, { runtime: "unsupported" },
    { category: "constructor" }, { description: { en: "Hello" } }, { author: "  " },
    { commands: ["no-slash"] }, { commands: ["/hi", "/hi"] },
  ]) assert.throws(() => validateCatalog([{ ...example, ...bad }]));
  assert.throws(() => validateCatalog([example, { ...example, name: "Other" }]), /duplicate/);
  assert.throws(() => validateCatalog([example, { ...example, id: "other", name: "example" }]), /duplicate/);
});

test("both source and optional release links are checked", () => {
  for (const url of ["http://example.org", "javascript:alert(1)", "//example.org", "https://user@example.org",
    "https://example.org/\" onclick=\"foo", "plugins/../outside", "plugins/nonexistent"]) {
    for (const key of ["source", "release"]) assert.throws(() => catalog([{ ...example, [key]: url }]), new RegExp(key));
  }
  assert.ok(!catalog([example]).includes(">Releases<"));
  assert.ok(catalog([{ ...example, release: "https://example.org/releases" }]).includes(">Releases<"));
});

test("untrusted fields are escaped, command syntax is preserved as text", () => {
  const page = catalog([{
    ...example, author: "<i>A & B</i>", description: { zh: "测试", en: "<script>test()</script>" },
    commands: ["/test <player>"], source: "https://example.org/?a=1&b=2",
  }]);
  assert.ok(!page.includes("<script>"));
  for (const text of ["&lt;script&gt;test()", "&lt;i&gt;A &amp; B", "/test &lt;player&gt;", "a=1&amp;b=2"]) {
    assert.ok(page.includes(text));
  }
});
