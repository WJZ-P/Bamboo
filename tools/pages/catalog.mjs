import { existsSync } from "node:fs";
import MarkdownIt from "markdown-it";

const escape = new MarkdownIt().utils.escapeHtml;
const labels = {
  protection: ["领地保护", "Protection", "shield"],
  travel: ["传送", "Travel", "sapling"],
  administration: ["管理", "Administration", "gear"],
  gameplay: ["玩法", "Gameplay", "gem"],
  tools: ["工具", "Tools", "terminal"],
  other: ["其他", "Other", "plugin"],
};

function check(ok, key) {
  if (!ok) throw new Error(`plugins/catalog.json: invalid or missing ${key}`);
}

function text(value) {
  return typeof value === "string" && value.trim() === value && value.length > 0 && !/[\u0000-\u001f]/.test(value);
}

function https(value) {
  if (!text(value) || !/^https:\/\//.test(value) || /[\s<>"\\]/.test(value) || !URL.canParse(value)) return false;
  const url = new URL(value);
  return !url.username && !url.password && url.hostname !== "";
}

// Only read the catalog. A community link never causes a network request or a plugin build.
export function validateCatalog(entries) {
  check(Array.isArray(entries), "plugin list");
  const ids = new Set(["content", "sky"]); // Reserved IDs in the shared page shell.
  const names = new Set();
  for (const [i, entry] of entries.entries()) {
    check(entry && typeof entry === "object", `[${i}]`);
    for (const key of ["id", "name", "author", "version", "abi", "language", "source"]) {
      check(text(entry[key]), `[${i}].${key}`);
    }
    const { id, name, version, abi, category, runtime, description, source, release, commands } = entry;
    check(/^[a-z0-9_]+$/.test(id) && !ids.has(id), `id (duplicate or reserved): ${id}`);
    ids.add(id);
    check(!names.has(name.toLowerCase()), `${id}.name (duplicate)`);
    names.add(name.toLowerCase());
    check(/^\d+\.\d+\.\d+(?:[-+][0-9a-zA-Z.+-]+)?$/.test(version), `${id}.version`);
    check(/^\d+\.\d+$/.test(abi), `${id}.abi`);
    check(typeof category === "string" && Object.hasOwn(labels, category), `${id}.category`);
    check(runtime === "native" || runtime === "wasm", `${id}.runtime`);
    check(text(description?.zh) && text(description?.en), `${id}.description`);
    check(Array.isArray(commands) && commands.every(c => text(c) && /^\/\S/.test(c))
      && new Set(commands).size === commands.length, `${id}.commands`);
    if (source.startsWith("plugins/")) {
      check(/^plugins\/[a-z0-9_-]+$/.test(source) &&
        existsSync(new URL(`../../${source}/plugin.toml`, import.meta.url)), `${id}.source`);
    } else {
      check(https(source), `${id}.source`);
    }
    if (release !== undefined) check(https(release), `${id}.release`);
  }
  return entries;
}

function t(zh, en) {
  return `<span lang="zh-CN">${escape(zh)}</span><span lang="en">${escape(en)}</span>`;
}

function option(value, zh, en) {
  return `<option value="${value}" data-zh="${zh}" data-en="${en}">${zh}</option>`;
}

export function guideFor(source) {
  if (!/^plugins\/bamboo-[a-z0-9-]+$/.test(source)) return null;
  return existsSync(new URL(`../../${source}/README.md`, import.meta.url)) ? `docs/${source.slice(8)}.html` : null;
}

function renderEntry(entry) {
  const { id, name, author, version, abi, runtime, category, description, language, commands, source, release } = entry;
  const [zh, en, icon] = labels[category];
  const local = source.startsWith("plugins/");
  const guide = guideFor(source);
  const url = local ? "https://github.com/WJZ-P/Bamboo/tree/main/" + source : source;
  return `<article class="catalog-card panel" id="${id}" data-kind="${category}" data-platform="${runtime}">
    <header>
      <img src="gen/icons/${icon}.svg" alt="" width="40" height="40">
      <div>
        <h2><a href="#${id}">${escape(name)}</a> <small>v${escape(version)}</small></h2>
        <p class="byline">${escape(author)}<code>${id}</code></p>
      </div>
    </header>
    <div class="catalog-tags">
      <span>${t(zh, en)}</span>
      <span>${runtime === "native" ? t("原生", "Native") : "WASM"} · ${escape(language)}</span>
      <span>ABI ${abi}</span>
    </div>
    <p>${t(description.zh, description.en)}</p>
    ${commands.length ? `<div class="catalog-commands">${commands.map(c => `<code>${escape(c)}</code>`).join(" ")}</div>` : ""}
    <div class="catalog-foot">
      <details>
        <summary>${t("安装说明", "Installation")}</summary>
        ${local ? `<p><a href="docs/plugin-catalog.html#获取仓库自带的插件">${t("下载 Windows / Linux x86_64 构建", "Get the Windows / Linux x86_64 build")}</a></p>
          <p>${t("或者在 Bamboo 仓库根目录打包（Python 3.11+ 和 Rust）：", "Or build from the repository root with Python 3.11+ and Rust:")}</p>
          <pre><code>python3 tools/package-plugins.py --output-dir target/plugin-packages</code></pre>
          <p>${t(`停服后，把 target/plugin-packages/${id}.zip 复制到插件目录，重新启动服务器。`,
              `Stop the server, copy target/plugin-packages/${id}.zip into the plugin directory, then start the server again.`)}</p>`
          : `<p>${t("请按作者的说明构建或安装。", "Follow the author’s build or installation instructions.")}</p>`}
        ${runtime === "native"
          ? t("动态库要和服务器的系统、架构匹配。", "Match the library to your server’s OS and architecture.")
          : `<a href="docs/plugin-guide.html#装上宿主">${t("先安装 WASM 宿主", "Install the WASM host first")}</a>`}
        <a href="docs/plugin-guide.html#安装到服务端">${t("插件放在哪？", "Where do plugins go?")}</a>
      </details>
      <div>
        ${guide ? `<a href="${guide}">${t("使用说明", "Guide")}</a>` : ""}
        <a href="${escape(url)}">${t("查看源码", "Source")} ↗</a>
        ${release ? `<a href="${escape(release)}">${t("发布页", "Releases")} ↗</a>` : ""}
      </div>
    </div>
  </article>`;
}

export function catalog(entries) {
  validateCatalog(entries);
  const available = Object.keys(labels).filter(key => entries.some(p => p.category === key));
  return `<main class="wrap reference catalog" id="content">
    <header class="intro">
      <p class="eyebrow"><img src="gen/icons/plugin.svg" width="24" height="24" alt="">Bamboo / Plugins</p>
      <h1>${t("插件目录", "Plugin catalog")}</h1>
      <p>${t("想给服务器加点功能？按用途找插件，或者直接搜你记得的命令。", "Find a plugin by what it does or a command you remember.")}</p>
      <div class="quick-links">
        <a class="btn btn-small btn-primary" href="docs/plugin-catalog.html">${t("提交插件", "Submit a plugin")}</a>
        <a href="docs/plugin-guide.html#安装到服务端">${t("安装指南", "Installation guide")}</a>
        <a href="plugins.html">${t("插件开发", "Plugin development")}</a>
      </div>
    </header>
    <div class="catalog-controls">
      <input type="search" id="catalog-search" data-zh="搜名称、作者、功能或命令" data-en="Search names, authors, features or commands">
      <select id="catalog-kind" data-zh="用途" data-en="Category">
        ${option("", "全部用途", "All categories")}
        ${available.map(key => option(key, ...labels[key])).join("")}
      </select>
      <select id="catalog-platform" data-zh="插件类型" data-en="Plugin type">
        ${option("", "全部类型", "All types")}
        ${option("native", "原生", "Native")}
        ${option("wasm", "WASM", "WASM")}
      </select>
      <button class="btn btn-small" type="button" id="catalog-reset">${t("重置", "Reset")}</button>
      <output id="catalog-count" aria-live="polite">${entries.length} / ${entries.length}</output>
    </div>
    <p id="catalog-empty" hidden>${t("没有符合条件的插件。换个关键词或重置筛选试试。", "No matches. Try another term or reset the filters.")}</p>
    <div class="catalog-grid">${entries.map(renderEntry).join("\n")}</div>
    <p class="hint">${t("社区条目由作者提交。安装前请核对来源和 ABI，尤其是与服务端在同一进程运行的原生插件。",
      "Authors submit community entries. Check the source and ABI before installing, especially for native code that runs in the server process.")}</p>
  </main>`;
}
