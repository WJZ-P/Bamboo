// Node 24: node --test apps/desktop/scripts/test-links.mjs
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import { CONNECT_HELP_URL } from "../src/lib/links.ts";

const file = path => readFile(new URL(path, import.meta.url), "utf8");

test("the connection help opens an existing section, the same one on the desktop and in the panel", async () => {
  const url = new URL(CONNECT_HELP_URL);
  assert.equal(url.origin + url.pathname, "https://wjz-p.github.io/Bamboo/docs/running.html");
  // The site turns docs/<name>.md into docs/<name>.html and a heading without spaces into its own anchor.
  const headings = (await file("../../../docs/running.md")).split("\n").filter(line => /^#+ /.test(line));
  assert.ok(headings.includes("## " + decodeURIComponent(url.hash.slice(1))), url.hash);
  assert.ok((await file("../src-tauri/src/commands.rs")).includes(`"${CONNECT_HELP_URL}"`));
});
