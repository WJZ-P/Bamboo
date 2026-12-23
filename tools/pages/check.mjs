import { existsSync, readFileSync } from "node:fs";
import { posix as path } from "node:path";

// 只检查本次生成的页面，不能让预览目录里以前生成的文件掩盖断链。
export function checkLinks(out, files) {
  const anchors = new Map();
  const links = [];
  for (const file of files) {
    const html = readFileSync(path.join(out, file), "utf8");
    anchors.set(file, new Set([...html.matchAll(/\sid="([^"]*)"/g)].map(m => m[1])));
    for (const [, url] of html.matchAll(/\s(?:src|srcset|href)="([^"]*)"/g)) {
      if (!/^(?:[a-z]+:|\/\/)/i.test(url)) links.push([file, url]);
    }
  }
  // 性能图的出处链接是浏览器动态生成的。
  const data = JSON.parse(readFileSync(path.join(out, "data/bamboo-internal.json"), "utf8"));
  for (const row of [...data.items, data.plugin]) {
    links.push(["index.html", row.source.replace(/\.md(?=#|$)/, ".html")]);
  }
  const errors = new Set();
  for (const [from, url] of links) {
    const [name, hash] = url.split("#");
    const dest = name ? path.join(path.dirname(from), decodeURIComponent(name.split("?")[0])) : from;
    if (dest.endsWith(".html") ? !anchors.has(dest) || (hash && !anchors.get(dest).has(decodeURIComponent(hash)))
      : !existsSync(path.join(out, dest))) errors.add(`${from} → ${decodeURIComponent(url)}`);
  }
  if (errors.size) throw Error("Broken site links:\n" + [...errors].join("\n"));
  console.log(`Checked ${links.length} local links across ${files.length} HTML pages.`);
}
