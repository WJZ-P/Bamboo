// Enrich the Markdown reference with declarations from the same checkout.
// Fail the Pages build when an ABI entry is missing or a binding has moved.
import { readFileSync } from "node:fs";

const read = name => readFileSync(name, "utf8").replaceAll("\r", "");
const repo = "https://github.com/WJZ-P/Bamboo/blob/main/";
const contract = "crates/mc-bamboo-plugin-abi/src/contract.rs";
const include = "crates/mc-bamboo-plugin-abi/include/bamboo_plugin.h";
const native = "crates/bamboo-plugin/src/";
const guest = "plugins/wasm-host/sdk/src/";
const cache = new Map();
const clean = text => text.replace(/\s+/g, " ").replace(/\( /g, "(").replace(/,? \)/g, ")").trim();

function interfaces() {
  const source = read(contract);
  const abi = ["MAJOR", "MINOR"].map(part => {
    const version = source.match(new RegExp("ABI_" + part + ": u16 = (\\d+)"));
    if (!version) throw Error("Missing ABI version: " + part);
    return version[1];
  }).join(".");
  const header = read(include);
  const types = new Map([...header.matchAll(/typedef BambooStatus \(\*Bamboo(\w+)\)\(([^;]*)\);/g)]
    .map(([, type, args]) => [type, args]));
  const fields = new Map();
  const body = source.split("HostTable {")[1].split("});")[0];
  for (const [, name, type] of body.matchAll(/(\w+): Option<(\w+)>/g)) {
    if (!types.has(type) || !header.includes("Bamboo" + type + " " + name + ";"))
      throw Error("C header does not match HostTable." + name);
    fields.set(name, types.get(type));
  }
  const wit = "plugins/wasm-host/wit/" + abi + ".0/plugin.wit";
  const imports = new Map([...read(wit).matchAll(/import ([\w-]+): func([^;]*);/g)]
    .map(([declaration, name]) => [name, clean(declaration)]));
  const suggestion = imports.get("add-suggestion");
  if (!fields.size || !suggestion) throw Error("Missing HostTable or suggestion import");
  imports.delete("add-suggestion");
  return { abi, fields, imports, wit, suggestion };
}

// Resolve the documented call against the public Rust wrapper, including
// receivers whose SDK names differ from the C and WIT names.
function signature(file, method) {
  if (!cache.has(file)) cache.set(file, read(file));
  const source = cache.get(file);
  const match = new RegExp("pub fn " + method + "\\s*\\([^{};]*?\\)[^{};]*?\\{").exec(source);
  if (!match) return null;
  const line = source.slice(0, match.index).split("\n").length;
  return { file, line, code: clean(match[0].slice(0, -1)) };
}

function binding(receiver, name, wasm) {
  let files;
  if (wasm) {
    files = receiver === "registrar" ? ["guest"] : ["key", "item"].includes(receiver) ? ["persistent"] : ["api"];
    if (name === "entity_subject") name = "entity_subject_of";
  } else {
    files = receiver === "registrar" || receiver === "logger" ? ["lib"] :
      receiver === "api" ? ["context", "combat", "extensions", "world_events", "persistent", "boss_bar", "scoreboard"] : ["persistent"];
  }
  for (const module of files) {
    const sig = signature((wasm ? guest : native) + module + ".rs", name);
    if (!sig) continue;
    const params = sig.code.split("(", 2)[1].split(")", 1)[0];
    const args = [...params.matchAll(/(?:^|,\s*)(\w+):/g)].map(m => m[1]);
    const prefix = receiver === "api" || receiver === "logger" ? "api::" : receiver + ".";
    return { ...sig, call: prefix + name + "(" + args.join(", ") + ")" };
  }
  throw Error("Missing Rust wrapper: " + (wasm ? "WASM " : "native ") + receiver + "." + name);
}

function cards(tokens, md, entries) {
  const esc = md.utils.escapeHtml;
  const html = cell => md.renderer.renderInline(cell.children, md.options, {});
  const block = code => '<pre><code>' + esc(code) + '</code></pre>';
  const link = (source, text) => '<a href="' + repo + source + '">' + text + '</a>';
  const sdk = (sig, example, title) => '<h4>' + title + ' ' + link(sig.file + "#L" + sig.line, "源码 ↗") +
    '</h4>' + block(example) + '<div class="api-signature"><code>' + esc(sig.code) + '</code></div>';
  const cells = tokens.filter(t => t.type === "inline");
  if (cells[0]?.content !== "接口" || cells.length % 4 !== 0) throw Error("Expected a four-column API table");
  const rows = [];
  for (let i = 4; i < cells.length; i += 4) {
    const [field, description, example, notes] = cells.slice(i, i + 4);
    const name = field.children[0].content;
    const call = example.children[0].content;
    if (!entries.fields.has(name) || entries.methods.has(name)) throw Error("Unknown or duplicate API: " + name);
    const match = /^(api|registrar|logger|key|item)\.(\w+)\(/.exec(call);
    if (!match) throw Error("Check Rust example for " + name);
    const [, receiver, method] = match;
    const nativeSig = binding(receiver, method, false);
    const witName = name === "entity_subject" ? "entity-subject-of" : name.replaceAll("_", "-");
    const wit = entries.imports.get(witName);
    const wasmSig = wit && binding(receiver, method, true);
    let wasm = "";
    if (wit) {
      entries.imports.delete(witName);
      const sample = wasmSig.call + (wasmSig.code.includes("-> Result") ? "?" : "");
      wasm = sdk(wasmSig, sample, "WASM Rust") + '<h4>WIT ' + link(entries.wit, "定义 ↗") + '</h4>' + block(wit);
    }
    const args = entries.fields.get(name);
    entries.methods.set(name, {
      name, description: description.content, notes: notes.content, call, args,
      native: nativeSig.code, wasm: wasmSig?.code, wit,
    });
    const names = args === "void" ? "" : args.split(",").map(arg => arg.trim().split(/\s+/).at(-1)).join(", ");
    const c = "BambooStatus (*" + name + ")(" + args + ");\nBambooStatus status = host->" + name + "(" + names + ");";
    rows.push(`<details class="api-entry" id="${name}" data-runtime="${wit ? "both" : "native"}">
      <summary><code>${name}</code><span>${html(description)}</span>
        <small>${wit ? "原生 + WASM" : "原生独有"}</small></summary>
      <div class="api-content">
        <p>${html(notes)} <a class="api-anchor" href="#${name}">#${name}</a></p>
        ${sdk(nativeSig, call, "原生 Rust")}
        ${wasm}
        <h4>C ABI · BambooHostTable ${link(include, "头文件 ↗")}</h4>${block(c)}
      </div>
    </details>`);
  }
  return rows.join("\n");
}

export function apiReference(tokens, md) {
  const entries = { ...interfaces(), methods: new Map() };
  const total = entries.fields.size;
  const shared = entries.imports.size;
  const render = list => md.renderer.render(list, md.options, {});
  const sections = tokens.flatMap((t, i) => t.type === "heading_open" && t.tag === "h2" ? [i] : []);
  const groups = sections.map((start, i) => {
    const part = tokens.slice(start, sections[i + 1]);
    const table = part.findIndex(t => t.type === "table_open");
    if (table < 0 || part[table + 4]?.content !== "接口") return '<section class="api-help">' + render(part) + '</section>';
    const end = part.findIndex(t => t.type === "table_close");
    return '<section class="api-group">' + render(part.slice(0, table)) +
      cards(part.slice(table, end + 1), md, entries) + render(part.slice(end + 1)) + '</section>';
  });
  const missing = [...entries.fields.keys()].filter(key => !entries.methods.has(key));
  if (missing.length || entries.imports.size)
    throw Error("Undocumented API: " + [...missing, ...entries.imports.keys()].join(", "));
  console.log(`API ${entries.abi}: ${total} native, ${shared} shared, 1 suggestion helper`);
  const heading = render(tokens.slice(0, 3));
  const body = heading + `<p class="api-meta">C ABI ${entries.abi} · ${total} 个宿主接口 · ${shared} 个同时提供 WASM 导入</p>
    <div class="api-tools" hidden>
      <input type="search" id="api-query" placeholder="搜索用途或函数名，例如传送、背包、run_on_player" aria-label="搜索接口">
      <select id="api-runtime" aria-label="接口类型">
        <option value="">原生可用 (${total})</option>
        <option value="both">WASM 可用 (${shared})</option>
        <option value="native">原生独有 (${total - shared})</option>
      </select>
      <button type="button" class="btn btn-small" id="api-clear">清空</button>
      <output id="api-total" aria-live="polite">${total} / ${total}</output>
    </div>
    <p id="api-empty" hidden>没有匹配的接口。清空筛选条件，或试试“方块”“消息”“任务”。</p>` +
    '<div class="api-explain">' + render(tokens.slice(3, sections[0])) + '</div>' + groups.join("\n");
  return { body, abi: entries.abi, methods: [...entries.methods.values()], suggestion: entries.suggestion };
}
