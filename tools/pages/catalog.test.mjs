import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { createContext, runInContext } from "node:vm";
import { catalog, validateCatalog } from "./catalog.mjs";
import { parseCatalog } from "./catalog-check.mjs";

const entries = JSON.parse(readFileSync(new URL("../../plugins/catalog.json", import.meta.url), "utf8"));
const example = {
  id: "test_plugin", name: "Example", author: "Test", version: "1.0.0", abi: "1.3",
  language: "Rust", runtime: "wasm", category: "tools",
  description: { zh: "示例", en: "Example plugin" }, commands: [], source: "https://example.org/plugin",
};

test("repository entries are valid and link to real sources", () => {
  const page = catalog(entries);
  for (const entry of entries.filter(p => p.source.startsWith("plugins/"))) {
    const folder = entry.id === "wasm_host" ? entry.source + "/host" : entry.source;
    const manifest = readFileSync(new URL(`../../${folder}/plugin.toml`, import.meta.url), "utf8");
    for (const key of ["id", "name", "version"]) assert.ok(manifest.includes(`${key} = "${entry[key]}"`));
    assert.ok(page.includes(`id="${entry.id}"`));
    assert.ok(page.includes(`target/plugin-packages/${entry.id}.zip`));
  }
});

test("only bundled cards point to successful native builds; the SDK is separate", () => {
  const page = catalog([...entries, example]);
  const base = "https://github.com/WJZ-P/Bamboo/actions/workflows/";
  const builds = new URL(base + "native-plugins.yml?query=branch%3Amain+is%3Asuccess");
  const sdk = new URL(base + "plugin-sdk.yml?query=branch%3Amain+is%3Asuccess");
  assert.ok(page.includes(sdk.href));
  assert.ok(page.includes("登录 GitHub"));
  assert.ok(page.includes("Keep each plugin ZIP intact."));
  for (const row of [...entries, example]) {
    const card = page.split(`class="catalog-card panel" id="${row.id}"`)[1].split("</article>")[0];
    const bundled = row.source.startsWith("plugins/");
    assert.equal(card.includes(builds.href), bundled);
    assert.equal(card.includes("bamboo-native-plugins-windows-linux-x86_64"), bundled);
    assert.ok(!card.includes("download="));
    if (bundled) assert.ok(card.includes(`<code>${row.id}.zip</code>`));
  }
  assert.ok(!catalog([example]).includes(builds.href));
});

test("filter and per-plugin sharing use stable IDs, not untrusted titles", () => {
  const page = catalog([{ ...example, name: 'Test "><i>Plugin</i>' }]);
  assert.ok(page.includes('data-share=""'));
  assert.ok(page.includes('data-share="test_plugin"'));
  assert.ok(page.includes('href="#test_plugin"'));
  assert.ok(!page.includes("<i>Plugin</i>"));
});

test("catalog history relocalizes filters without persisting an explicit URL language", () => {
  const location = new URL("https://example.org/Bamboo/catalog.html?lang=en#bamboo_lands");
  const events = new EventTarget();
  const fields = new Map(["lang-toggle", "catalog-search", "catalog-platform", "catalog-kind",
    "catalog-count", "catalog-reset", "catalog-empty"].map(id => [id, new EventTarget()]));
  const option = { tagName: "OPTION", dataset: { zh: "全部类型", en: "All types" } };
  const document = {
    documentElement: { lang: "en" },
    getElementById: id => fields.get(id),
    querySelector: key => fields.get(key.slice(1)),
    querySelectorAll: key => key === "[data-zh]" ? [option] : [],
  };
  let writes = 0;
  const context = createContext({
    location, document, URLSearchParams, addEventListener: events.addEventListener.bind(events),
    localStorage: { setItem: () => writes++ },
  });
  for (const file of ["reference.js", "catalog.js"]) {
    runInContext(readFileSync(new URL(`../../site/${file}`, import.meta.url), "utf8"), context);
  }
  for (const [lang, expected, label] of [["zh", "zh-CN", "全部类型"], ["en", "en", "All types"]]) {
    location.search = `?lang=${lang}&q=领地`;
    events.dispatchEvent(new Event("popstate"));
    assert.equal(document.documentElement.lang, expected);
    assert.equal(option.textContent, label);
    assert.equal(fields.get("catalog-search").value, "领地");
  }
  assert.equal(writes, 0);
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

test("preflight pinpoints the offending title, field and duplicate source", () => {
  const second = { ...example, id: "example_2", name: "Second" };
  for (const [change, diagnostic] of [
    [{ name: "EXAMPLE" }, /name: duplicate of entry \[0\] \(test_plugin\)/],
    [{ description: { zh: "少一行" } }, /description\.en:/],
    [{ commands: ["/ok", "missing"] }, /commands\[1\]: start with \//],
    [{ commands: ["/ok", "/ok"] }, /commands\[1\]: duplicate of commands\[0\]/],
    [{ category: "none" }, /category: choose/],
    [{ author: " " }, /author: expected/],
    [{ abi: "1" }, /abi: use a quoted/],
  ]) {
    assert.throws(() => parseCatalog(JSON.stringify([example, { ...second, ...change }])), error => {
      assert.match(error.message, /catalog\.json\[1\] \(example_2\)/);
      assert.match(error.message, diagnostic);
      return true;
    });
  }
  assert.throws(() => validateCatalog([example, example]), /\[1\] \(test_plugin\) id: duplicate of entry \[0\]/);
  assert.throws(() => validateCatalog([{ ...example, id: "sky" }]), /id: reserved/);
  assert.throws(() => parseCatalog('[\n  {}\n{}]'), /catalog\.json:3:1: invalid JSON/);
  assert.throws(() => parseCatalog('[\n  {},\n]', () => ":3:1"), /catalog\.json:3:1: invalid JSON/);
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
