import { writeTiles } from "./tiles.mjs";
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { posix as path } from "node:path";
import { fileURLToPath } from "node:url";
import { buildSync } from "esbuild";
import GithubSlugger from "github-slugger";
import MarkdownIt from "markdown-it";
import { plugins } from "./events.mjs";
import { catalog, guideFor } from "./catalog.mjs";
import { apiReference } from "./api.mjs";
import { pluginFiles } from "./ai.mjs";
import { checkLinks } from "./check.mjs";

process.chdir(fileURLToPath(new URL("../../", import.meta.url)));
const out = "target/pages";
const read = file => readFileSync(file, "utf8");
const repo = "https://github.com/WJZ-P/Bamboo";
const md = new MarkdownIt({ html: false });
const esc = md.utils.escapeHtml;
const pages = new Map();
const index = "docs/README.html";

// 发布目录独立于源码；不用本地预览时可能过期的图表副本。
mkdirSync(out, { recursive: true });
for (const name of readdirSync("site")) {
  if (!["data", "gen"].includes(name)) cpSync("site/" + name, out + "/" + name, { recursive: true });
}
// Keep WebGL and its dependencies out of the first page load.
buildSync({
  absWorkingDir: process.cwd(),
  entryPoints: ["tools/pages/scene.js"],
  outfile: out + "/scene.js",
  bundle: true,
  format: "esm",
  platform: "browser",
  minify: true,
  target: "es2022",
  legalComments: "eof",
});
cpSync("tools/pages/node_modules/three/LICENSE", out + "/three-LICENSE.txt");
writeTiles(out + "/tiles");
cpSync("assets/readme", out + "/gen", { recursive: true });
mkdirSync(out + "/data", { recursive: true });
for (const file of readdirSync("docs/bench")) {
  if (/\.(json|svg)$/.test(file)) cpSync("docs/bench/" + file, out + "/data/" + file);
}

function documents(dir) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const name = path.join(dir, entry.name);
    if (entry.isDirectory()) documents(name);
    else if (name.endsWith(".md")) pages.set(name, name.replace(/\.md$/, ".html"));
  }
}
documents("docs");
pages.set("tools/bench-vs/README.md", "docs/bench-vs.html");
pages.set("tools/linux/README.md", "docs/linux.html");
pages.set("tools/windows/README.md", "docs/windows.html");
pages.set("plugins/README.md", "docs/plugin-catalog.html");
const entries = JSON.parse(read("plugins/catalog.json"));
const catalogBody = catalog(entries);
for (const { source } of entries) {
  const guide = guideFor(source);
  if (guide) pages.set(`${source}/README.md`, guide);
}

function localLink(source, href, image = false) {
  const explicit = repo + "/blob/main/";
  if (href.startsWith("#")) return href;
  if (!href.startsWith(explicit) && /^(?:[a-z][\w+.-]*:|\/\/)/i.test(href)) return href;
  const [name, rest = ""] = href.split(/(?=[?#])/u, 2);
  const file = path.normalize(decodeURIComponent(name.startsWith(explicit)
    ? name.slice(explicit.length) : path.join(path.dirname(source), name)));
  if (file === "plugins/catalog.json") return path.relative(path.dirname(pages.get(source)), "data/catalog.json");
  const target = pages.get(file) || (file.startsWith("docs/bench/") && /\.(json|svg)$/.test(file)
    ? file.replace("docs/bench/", "data/") : file.startsWith("assets/readme/") ? file.replace("assets/readme/", "gen/") : null);
  if (target) return path.relative(path.dirname(pages.get(source)), target) + rest;
  if (image) return `https://raw.githubusercontent.com/WJZ-P/Bamboo/main/${file}${rest}`;
  const kind = existsSync(file) && statSync(file).isDirectory() ? "tree" : "blob";
  return `${repo}/${kind}/main/${file}${rest}`;
}

md.renderer.rules.table_open = () => '<div class="table-wrap"><table>\n';
md.renderer.rules.table_close = () => '</table></div>\n';
// 图旁边有竖排的窄版时，手机上用窄版，见 tools/bench-vs/stress_report.py。
const image = md.renderer.rules.image;
md.renderer.rules.image = (tokens, i, ...rest) => {
  const narrow = tokens[i].meta?.narrow;
  const img = image(tokens, i, ...rest);
  return narrow ? `<picture><source media="(max-width: 860px)" srcset="${esc(narrow)}">${img}</picture>` : img;
};

function renderDoc(source) {
  const slugger = new GithubSlugger();
  const headings = [];
  const tokens = md.parse(read(source), {});
  let inCell = false;
  for (const [i, token] of tokens.entries()) {
    if (/^t[dh]_/.test(token.type)) inCell = token.nesting > 0;
    if (token.type === "heading_open") {
      const title = tokens[i + 1].children.map(t => t.content).join("").trim();
      const id = slugger.slug(title);
      token.attrSet("id", id);
      headings.push({ title, id, level: Number(token.tag.slice(1)) });
    }
    if (token.type !== "inline") continue;
    let inLink = false;
    for (const child of token.children) {
      if (child.type === "link_open") {
        inLink = true;
        child.attrSet("href", localLink(source, child.attrGet("href")));
      } else if (child.type === "link_close") inLink = false;
      // 表格里只有哈希、长路径这类才许从中间断开，见 reference.css。
      else if (inCell && child.type === "code_inline" && child.content.length > 32) child.attrSet("class", "long");
      else if (child.type === "image") {
        const src = localLink(source, child.attrGet("src"), true);
        const narrow = src.replace(/\.svg$/, "-narrow.svg");
        child.attrSet("src", src);
        if (narrow !== src && existsSync(`${out}/${path.join(path.dirname(pages.get(source)), narrow)}`)) child.meta = { narrow };
      }
      // 文档索引有些文件名只标了行内代码，也让它们可以点开。
      else if (source === "docs/README.md" && !inLink && child.type === "code_inline" && pages.has("docs/" + child.content)) {
        child.type = "html_inline";
        child.content = `<a href="${esc(localLink(source, child.content))}"><code>${esc(child.content)}</code></a>`;
      }
    }
  }
  if (source === "docs/plugin-reference.md") {
    return { title: headings[0].title, headings, ...apiReference(tokens, md) };
  }
  // 只放行实测文档的折叠表，不开启任意 HTML。
  const body = md.renderer.render(tokens, md.options, {})
    .replace(/^<p>&lt;details&gt;&lt;summary&gt;([^<>]+)&lt;\/summary&gt;<\/p>$/gm, "<details><summary>$1</summary>")
    .replace(/^<p>&lt;\/details&gt;<\/p>$/gm, "</details>");
  return { title: headings[0]?.title || path.basename(source), headings, body };
}

function aiNotice(root) {
  return `<aside class="ai-notice">
    <span><span lang="zh-CN">用 AI 写插件？请让 AI 先读</span><span lang="en">Building a plugin with AI? Start with</span>
      <a href="${root}/llms.txt">llms.txt</a></span>
    <a href="${root}/llms-full.txt"><span lang="zh-CN">完整参考</span><span lang="en">Full reference</span></a>
    <button type="button" class="btn btn-small" id="copy-ai" aria-live="polite">
      <span lang="zh-CN">复制提示词</span><span lang="en">Copy prompt</span>
    </button>
  </aside>`;
}

function write(file, title, content) {
  const root = path.relative(path.dirname(file), ".") || ".";
  mkdirSync(path.dirname(`${out}/${file}`), { recursive: true });
  writeFileSync(`${out}/${file}`, `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="theme-color" content="#0a0b10">
<title>${esc(title)} · Bamboo</title>
<link rel="icon" href="${root}/gen/logo.svg" type="image/svg+xml">
<link rel="alternate" type="text/plain" title="Bamboo plugin development for AI" href="${root}/llms.txt">
<script src="${root}/theme.js"></script>
<script type="module" src="${root}/terrain.js"></script>
<link rel="stylesheet" href="${root}/style.css">
<link rel="stylesheet" href="${root}/reference.css">
<link rel="stylesheet" href="${root}/theme.css">
<script src="${root}/language.js"></script>
<script src="${root}/reference.js" defer></script>
${file === "catalog.html" ? '<link rel="stylesheet" href="catalog.css"><script src="catalog.js" defer></script>' : ""}
</head>
<body>
<a class="skip" href="#content"><span lang="zh-CN">跳到正文</span><span lang="en">Skip to content</span></a>
<header class="nav">
  <div class="nav-inner ref-nav">
    <a class="brand" href="${root}/index.html" aria-label="Bamboo"><img src="${root}/gen/logo.svg" width="32" height="32" alt=""><span>BAMBOO</span></a>
    <a class="get" href="${root}/index.html#start"><span lang="zh-CN">下载</span><span lang="en">Download</span></a>
    <a href="${root}/${index}" ${file === index ? 'aria-current="page"' : ""}><span lang="zh-CN">文档</span><span lang="en">Docs</span></a>
    <a href="${root}/catalog.html" ${file === "catalog.html" ? 'aria-current="page"' : ""}><span lang="zh-CN">插件目录</span><span lang="en">Catalog</span></a>
    <a href="${root}/plugins.html" ${file === "plugins.html" ? 'aria-current="page"' : ""}><span lang="zh-CN">事件</span><span lang="en">Events</span></a>
    <a href="${root}/docs/plugin-reference.html" ${file === "docs/plugin-reference.html" ? 'aria-current="page"' : ""}><span lang="zh-CN">接口</span><span lang="en">API</span></a>
    <button type="button" class="sky-toggle" id="sky" aria-label="深色模式" data-zh="深色模式" data-en="Dark mode" aria-pressed="false"><span></span></button>
    <button type="button" class="btn btn-small" id="lang-toggle"><span lang="zh-CN">EN</span><span lang="en">中文</span></button>
  </div>
</header>
${content}
</body>
</html>\n`);
}

const docs = new Map([...pages.keys()].map(source => [source, renderDoc(source)]));
const pluginPage = plugins(aiNotice("."));
// The homepage cards share the same verified catalog as the two references.
const { methods } = docs.get("docs/plugin-reference.md");
const totals = {
  calls: methods.length, events: pluginPage.events.length,
  "wasm-calls": methods.filter(m => m.wit).length, "wasm-events": pluginPage.events.filter(e => e.callback).length,
};
const facts = JSON.parse(read("docs/bench/project-stats.json"));
const shown = Object.fromEntries(["tests", "oracle_subcommands", "crates"].map(key => [key, facts[key].toLocaleString("en")]));
shown.rust_lines = `<span lang="zh-CN">${Math.round(facts.rust_lines / 1e4)} 万</span><span lang="en">${(facts.rust_lines / 1e6).toFixed(2)}M</span>`;
const landing = readFileSync(out + "/index.html", "utf8")
  .replace(/(<span data-plugin-count="((?:wasm-)?(?:calls|events))">)\d+(<\/span>)/g, (_, open, field, close) => open + totals[field] + close)
  .replace(/(<b data-stat="(\w+)">).*?(<\/b>)/g, (_, open, field, close) => open + shown[field] + close);
writeFileSync(out + "/index.html", landing);
const guest = md.parse(read("docs/plugin-guide.md"), {}).find(token =>
  token.type === "fence" && token.info === "rust" && token.content.includes("bamboo_wasm::export!"));
const files = pluginFiles(docs.get("docs/plugin-reference.md"), pluginPage,
  read("tools/plugin-template/src/lib.rs").replaceAll("\r", ""), guest?.content);
mkdirSync(out + "/ai", { recursive: true });
for (const [name, text] of Object.entries(files)) writeFileSync(out + "/" + name, text + "\n");
for (const [source, file] of pages) {
  const { title, headings, body } = docs.get(source);
  const root = path.relative(path.dirname(file), ".");
  const toc = headings.filter(h => h.level >= 2 && h.level <= 4)
    .map(h => `<a class="level-${h.level}" href="#${esc(h.id)}">${esc(h.title)}</a>`).join("\n");
  const directory = file === index ? `<section class="directory">
    <h2 id="all-docs"><span lang="zh-CN">全部文档</span><span lang="en">All documents</span> · ${pages.size - 1}</h2>
    <ul>${[...pages].filter(([, target]) => target !== index).map(([src, target]) =>
      `<li><a href="${path.relative("docs", target)}">${esc(docs.get(src).title)} <small>${esc(src)}</small></a></li>`).join("")}</ul>
  </section>` : "";
  write(file, title, `<main class="wrap reference reading-grid" id="content">
    <aside class="panel side${source === "docs/plugin-reference.md" ? "" : " toc"}">
      <details open id="outline">
        <summary><span lang="zh-CN">本页目录</span><span lang="en">On this page</span> <span id="outline-now"></span></summary>
        <nav>
          <a href="#content">${esc(title)}</a>
          ${directory ? '<a href="#all-docs"><span lang="zh-CN">全部文档</span><span lang="en">All documents</span></a>' : ""}
          ${toc}
        </nav>
      </details>
      <script>if (matchMedia("(max-width: 860px)").matches) document.getElementById("outline").open = false;</script>
    </aside>
    <div class="reader">
      <div class="crumbs"><a href="${root}/${index}">docs</a> / ${esc(path.basename(source))}
      <a href="${repo}/blob/main/${source}">GitHub ↗</a></div>
      ${directory ? '<input id="doc-search" type="search" data-zh="按标题或文件名找文档" data-en="Search titles or file names">' : ""}
      ${/^docs\/plugin-(guide|api|reference)\.md$/.test(source) ? aiNotice(root) : ""}
      <article class="prose">${body}</article>
      ${directory}
      <p hidden id="empty"><span lang="zh-CN">没找到这份文档，换个关键词试试。</span><span lang="en">No matching documents.</span></p>
    </div>
  </main>`);
}
write("plugins.html", "插件开发 / Plugin development", pluginPage.body);
write("catalog.html", "插件目录 / Plugin catalog", catalogBody);
cpSync("plugins/catalog.json", out + "/data/catalog.json");
console.log(`Built ${docs.size} documents in ${out}`);
checkLinks(out, ["index.html", "plugins.html", "catalog.html", ...pages.values()]);
