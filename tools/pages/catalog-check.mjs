// Shared by the site renderer and the metadata-only preflight. No npm install needed.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const root = new URL("../../", import.meta.url);
const file = "plugins/catalog.json";
const python = process.env.PYTHON || (process.platform === "win32" ? "python" : "python3");

export const labels = {
  protection: ["领地保护", "Protection", "shield"],
  travel: ["传送", "Travel", "sapling"],
  administration: ["管理", "Administration", "gear"],
  gameplay: ["玩法", "Gameplay", "gem"],
  tools: ["工具", "Tools", "terminal"],
  other: ["其他", "Other", "plugin"],
};

function text(value) {
  return typeof value === "string" && value.trim() === value && value.length > 0 && !/[\u0000-\u001f]/.test(value);
}

function https(value) {
  if (!text(value) || !/^https:\/\//.test(value) || /[\s<>"\\]/.test(value) || !URL.canParse(value)) return false;
  const url = new URL(value);
  return !url.username && !url.password && url.hostname !== "";
}

export function validateCatalog(entries) {
  if (!Array.isArray(entries)) throw new Error(`${file}: expected a JSON array of plugins`);
  const ids = new Map();
  const names = new Map();
  for (const [i, entry] of entries.entries()) {
    const id = entry?.id;
    const validId = typeof id === "string" && /^[a-z0-9_]+$/.test(id);
    const plugin = `${file}[${i}]${validId ? " (" + id + ")" : ""}`;
    function check(ok, field, reason) {
      if (!ok) throw new Error(`${plugin} ${field}: ${reason}`);
    }
    check(entry && typeof entry === "object" && !Array.isArray(entry), "entry", "expected a plugin object");
    check(validId, "id", "use lowercase a-z, 0-9 and _ only");
    check(!["content", "sky"].includes(id), "id", "reserved by the catalog page");
    check(!ids.has(id), "id", `duplicate of entry [${ids.get(id)}]`);
    ids.set(id, i);
    for (const key of ["name", "author", "version", "abi", "language", "source"]) {
      check(text(entry[key]), key, "expected a nonempty string without surrounding spaces or control characters");
    }
    const { name, version, abi, category, runtime, description, source, release, commands } = entry;
    const folded = name.toLowerCase();
    check(!names.has(folded), "name", `duplicate of ${names.get(folded)} (case insensitive)`);
    names.set(folded, `entry [${i}] (${id})`);
    check(/^\d+\.\d+\.\d+(?:[-+][0-9a-zA-Z.+-]+)?$/.test(version), "version", "expected a version such as 0.1.0");
    check(/^\d+\.\d+$/.test(abi), "abi", 'use a quoted major.minor version such as "1.3"');
    check(typeof category === "string" && Object.hasOwn(labels, category), "category", "choose " + Object.keys(labels).join(", "));
    check(runtime === "native" || runtime === "wasm", "runtime", "choose native or wasm");
    for (const lang of ["zh", "en"]) check(text(description?.[lang]), "description." + lang, "add a nonempty plain-text description");
    check(Array.isArray(commands), "commands", "expected an array; use [] if there are no commands");
    const seen = new Map();
    for (const [n, command] of commands.entries()) {
      check(text(command) && /^\/\S/.test(command), `commands[${n}]`, "start with / followed by the command name");
      check(!seen.has(command), `commands[${n}]`, `duplicate of commands[${seen.get(command)}]`);
      seen.set(command, n);
    }
    if (source.startsWith("plugins/")) {
      // wasm-host keeps its plugin in host/, beside the component SDK.
      const packaged = ["", "/host"].some(dir => existsSync(new URL(`${source}${dir}/plugin.toml`, root)));
      check(/^plugins\/[a-z0-9_-]+$/.test(source) && packaged,
        "source", "local path lacks a plugin.toml; community entries need a public HTTPS URL");
      check(source === "plugins/" + id.replaceAll("_", "-"), "source", "local plugin path does not match this ID");
      check(runtime === "native", "runtime", "bundled plugins are native");
    } else {
      check(https(source), "source", "expected an HTTPS source URL without credentials");
    }
    if (release !== undefined) check(https(release), "release", "use an HTTPS release URL without credentials or omit this field");
  }
  return entries;
}

export function parseCatalog(source, locate = () => "") {
  let entries;
  try {
    entries = JSON.parse(source);
  } catch (error) {
    // Only echo the location, not arbitrary text from the submitted JSON.
    const location = /line (\d+) column (\d+)/.exec(error.message);
    const where = location ? `:${location[1]}:${location[2]}` : locate(source);
    throw new Error(`${file}${where}: invalid JSON; check commas, quotation marks and brackets`);
  }
  return validateCatalog(entries);
}

// V8 does not report a position for all syntax errors (e.g. some trailing
// commas). Use the same Python installation as the manifest check in that case.
function locateError(source) {
  return execFileSync(python, ["-I", "-B", "-c", `
import json, sys
try:
    json.loads(sys.stdin.buffer.read())
except json.JSONDecodeError as err:
    print(f":{err.lineno}:{err.colno}")
`], { input: source, encoding: "utf8" }).trim();
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  try {
    const entries = parseCatalog(readFileSync(new URL(file, root), "utf8"), locateError);
    execFileSync(python, ["-I", "-B", "tools/package-plugins.py", "--check"],
      { cwd: fileURLToPath(root), stdio: "inherit" });
    console.log(`Validated ${entries.length} plugin entries. No plugins built or downloaded.`);
  } catch (error) {
    console.error(error.code === "ENOENT" && error.path === python
      ? "Python 3.11+ required. Set PYTHON to your Python executable." : error.message);
    process.exitCode = 1;
  }
}
