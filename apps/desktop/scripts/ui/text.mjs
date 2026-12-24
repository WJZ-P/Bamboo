// 找出只写了中文、忘了英文的地方。显示给人看的字一律写成 `t("中文", "English")`、`L(…)` 或 `{ zh, en }`；
// 汉字和中文标点出现在别处就算漏了。注释不算。真的不用翻译的（语言自己的名字），在同一行末尾写 `// verbatim`。
//
//   node scripts/ui/text.mjs          列出漏了的，按文件
//
// 还没改的旧文件记在 `text-todo.txt`，一行一个，改完就把那一行删掉；没删也会报。
//
// Finds text written in Chinese only. Everything shown to people goes through `t`, `L` or `{ zh, en }`;
// Chinese characters anywhere else outside comments are reported. Old files wait in `text-todo.txt`.
import { readdirSync, readFileSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";

import ts from "typescript";

const SRC = fileURLToPath(new URL("../../src/", import.meta.url));
const TODO = fileURLToPath(new URL("text-todo.txt", import.meta.url));
/** 汉字、中文标点、全角字符。 */
const CHINESE = /[　-〿㐀-鿿豈-﫿＀-￯]/;
/** 假数据里的人名、聊天是数据，不是界面上的话。 / Sample data, not interface text. */
const SKIPPED = ["mock/"];

/** 这段字是不是写在该写的地方；不是就说为什么。 */
function placed(node) {
  for (let at = node, parent = node.parent; parent; at = parent, parent = parent.parent) {
    if (ts.isCallExpression(parent) && at !== parent.expression) {
      const name = parent.expression.getText();
      if (name === "t" || name === "L") return parent.arguments.indexOf(at) === 0 ? null : "英文那一份里有中文";
    }
    if (ts.isPropertyAssignment(parent) && at === parent.initializer && ts.isObjectLiteralExpression(parent.parent)) {
      const names = parent.parent.properties.map((property) => property.name?.getText());
      if (names.includes("zh") && names.includes("en")) {
        if (parent.name.getText() === "zh") return null;
        if (parent.name.getText() === "en") return "英文那一份里有中文";
      }
    }
  }
  return "没有英文";
}

/** 一个文件里漏了的，每处一条。 */
export function scan(name, source) {
  const file = ts.createSourceFile(
    name, source, ts.ScriptTarget.Latest, true, name.endsWith("x") ? ts.ScriptKind.TSX : ts.ScriptKind.TS,
  );
  const lines = source.split("\n");
  const found = [];
  const visit = (node) => {
    let text = ts.isJsxText(node) || ts.isStringLiteral(node) || ts.isTemplateLiteralToken(node) ? node.text : "";
    // 样式里的注释不是字，换成一样长的空白，行号不变。 / CSS comments inside styled templates.
    if (ts.isTemplateLiteralToken(node)) text = text.replace(/\/\*[\s\S]*?\*\//g, (comment) => comment.replace(/\S/g, " "));
    if (CHINESE.test(text)) {
      const { line } = file.getLineAndCharacterOfPosition(node.getStart(file) + text.search(CHINESE));
      const why = /\/\/ verbatim\b|\/\* verbatim \*\//.test(lines[line]) ? null : placed(node);
      if (why) found.push({ line: line + 1, why, text: text.replace(/\s+/g, " ").trim() });
    }
    ts.forEachChild(node, visit);
  };
  visit(file);
  return found;
}

/** 整个 `src/`：文件 → 漏了的。没有漏的不在里面。 */
export function scanAll() {
  const files = readdirSync(SRC, { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile() && /\.tsx?$/.test(entry.name))
    .map((entry) => relative(SRC, join(entry.parentPath, entry.name)).split(sep).join("/"))
    .filter((name) => !SKIPPED.some((start) => name.startsWith(start)))
    .sort();
  return new Map(
    files.map((name) => [name, scan(name, readFileSync(join(SRC, name), "utf8"))]).filter(([, found]) => found.length),
  );
}

export const waiting = () => readFileSync(TODO, "utf8").split("\n").filter((line) => line && !line.startsWith("#"));

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const old = new Set(waiting());
  let count = 0;
  for (const [name, found] of scanAll()) {
    if (old.has(name)) {
      console.log(`（还没改）${name}：${found.length} 处`);
      continue;
    }
    count += found.length;
    for (const { line, why, text } of found) console.log(`src/${name}:${line} ${why}：${text}`);
  }
  process.exitCode = count ? 1 : 0;
}
