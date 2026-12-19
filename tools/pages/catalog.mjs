import { existsSync } from "node:fs";
import MarkdownIt from "markdown-it";
import { labels, validateCatalog } from "./catalog-check.mjs";

export { validateCatalog };

const escape = new MarkdownIt().utils.escapeHtml;
const runs = workflow => `https://github.com/WJZ-P/Bamboo/actions/workflows/${workflow}.yml?query=branch%3Amain+is%3Asuccess`;
const nativeBuild = runs("native-plugins");
const sdkBuild = runs("plugin-sdk");

function t(zh, en) {
  return `<span lang="zh-CN">${escape(zh)}</span><span lang="en">${escape(en)}</span>`;
}

function option(value, zh, en) {
  return `<option value="${value}" data-zh="${zh}" data-en="${en}">${zh}</option>`;
}

function share(id = "") {
  const label = id ? t("复制链接", "Copy link") : t("分享筛选", "Share filters");
  return `<button class="catalog-share" type="button" data-share="${id}"
    data-zh="复制${id ? ` ${id} 的` : "当前筛选"}链接" data-en="Copy link to ${id || "current filters"}">
    <img src="gen/icons/link.svg" alt="" width="18" height="18">${label}
  </button>`;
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
        <p class="byline">${escape(author)}</p>
        <div class="catalog-id"><code>${id}</code>${share(id)}</div>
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
        ${local ? `<p>${t("登录 GitHub，打开对应提交的成功运行记录，在 Artifacts 中下载：", "Sign in to GitHub, open the successful run for your commit and select this artifact:")} <code>bamboo-native-plugins-windows-linux-x86_64</code></p>
          <p>${t("只解压外层压缩包。停服后，将里面的", "Unpack only the outer archive. Stop the server and place the inner")} <code>${id}.zip</code> ${t("原样放进插件目录，再开服。", "unchanged in the plugins directory, then restart.")}</p>
          <p><a href="docs/plugin-catalog.html#获取仓库自带的插件">${t("核对平台和校验和", "Verify checksums and platforms")}</a></p>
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
        ${local ? `<a href="${nativeBuild}">${t("获取构建", "Get build")} ↗</a>` : ""}
        ${guide ? `<a href="${guide}">${t("使用说明", "Guide")}</a>` : ""}
        <a href="${escape(url)}">${t("源码", "Source")} ↗</a>
        ${release ? `<a href="${escape(release)}">${t("发布页", "Releases")} ↗</a>` : ""}
      </div>
    </div>
  </article>`;
}

export function catalog(entries) {
  validateCatalog(entries);
  const bundled = entries.some(entry => entry.source.startsWith("plugins/"));
  const available = Object.keys(labels).filter(key => entries.some(p => p.category === key));
  return `<main class="wrap reference catalog" id="content">
    <header class="intro">
      <p class="eyebrow"><img src="gen/icons/plugin.svg" width="24" height="24" alt="">Bamboo / Plugins</p>
      <h1>${t("插件目录", "Plugin catalog")}</h1>
      <div class="quick-links">
        ${bundled ? `<a class="btn btn-small btn-primary" href="${nativeBuild}">${t("获取构建", "Get builds")} · Windows / Linux x86_64 ↗</a>` : ""}
        <a href="${sdkBuild}">${t("SDK 开发包", "Plugin SDK")} ↗</a>
        <a href="docs/plugin-catalog.html">${t("提交插件", "Submit a plugin")}</a>
        <a href="docs/plugin-guide.html#安装到服务端">${t("安装指南", "Installation guide")}</a>
        <a href="plugins.html">${t("插件开发", "Plugin development")}</a>
      </div>
      <p class="hint">${t("下载需登录 GitHub。打开成功的构建记录，在 Artifacts 中选择文件。", "Sign in to GitHub, open a successful run and choose a file under Artifacts.")}
        ${bundled ? t("安装插件只解压外层，里面的插件 ZIP 保持原样。", "For plugins, unzip only the outer archive. Keep each plugin ZIP intact.") : ""}
        ${t("开发请选", "For development, choose")} <code>bamboo-plugin-sdk</code>${t("，解开内层源码包。", " and extract the inner source ZIP.")}
        <a href="docs/plugin-guide.html#导出源码开发包">${t("SDK 用法", "SDK guide")}</a>
      </p>
    </header>
    <div class="catalog-controls">
      <input type="search" id="catalog-search" data-zh="搜名称、作者、功能或命令" data-en="Name, author, feature or command">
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
      ${share()}
      <output id="catalog-count" aria-live="polite">${entries.length} / ${entries.length}</output>
    </div>
    <p id="catalog-feedback" role="status"></p>
    <p id="catalog-empty" hidden>${t("没有符合条件的插件。换个关键词或重置筛选试试。", "No matches. Try another term or reset the filters.")}</p>
    <div class="catalog-grid">${entries.map(renderEntry).join("\n")}</div>
    <p class="hint">${t("社区条目由作者提交。安装前请核对来源和 ABI，尤其是与服务端在同一进程运行的原生插件。",
      "Authors submit community entries. Check the source and ABI before installing, especially for native code that runs in the server process.")}</p>
  </main>`;
}
