// 界面冒烟测试：真的打开每一页，查报错、溢出、没名字的控件、看不见的焦点、手机上按不准的、节点数；弹窗逐个查焦点。
//
//   node --test scripts/ui/smoke.mjs                 全跑一遍
//   SHOTS=/tmp/x node --test scripts/ui/smoke.mjs    顺便每种存一张截图给人看
//   PAGES=gallery node --test …                      只跑一页
//
// 用本机装的 Chrome，没装就跳过。加一页就在 `PAGES` 里加一行。
//
// Opens every page for real and checks errors, overflow, unnamed controls, visible focus, touch
// targets and node budgets, then walks each dialog. Needs an installed Chrome; skipped without one.
import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { createServer } from "vite";

import { chromePath, openChrome } from "./chrome.mjs";

const PORT = Number(process.env.PORT ?? 27081);
const SIZES = [[1440, 900], [1120, 760], [820, 1100], [390, 844]];
const PAGES = [
  // 名字、地址（不带 lang）、画好了的标志、最多几个节点。
  { name: "gallery", path: "/gallery.html?plain", ready: "#inventory", nodes: 2600, dialogs: true },
  // 外壳：顶栏、快捷栏、断线提示、登录。各页再各加一行。 / The shell; every page adds its own line.
  { name: "shell", path: "/?scene=panel&host=panel&quiet=1", ready: "#main > *", nodes: 1200 },
  { name: "shell-stopped", path: "/?scene=broken&host=panel&quiet=1", ready: "#main > *", nodes: 1200 },
  { name: "shell-offline", path: "/?scene=offline&host=panel&quiet=1", ready: "[role=alert]", nodes: 1200 },
  { name: "shell-backup", path: "/?scene=backup&host=panel&quiet=1", ready: "[role=progressbar]", nodes: 1200 },
  { name: "world", path: "/?scene=panel&host=panel&quiet=1", hash: "#/world", ready: "[data-map] canvas", nodes: 1200 },
  { name: "world-rules", path: "/?scene=panel&host=panel&quiet=1", hash: "#/world/rules/keep_inventory", ready: "[role=tabpanel] [role=switch]", nodes: 1600 },
  { name: "world-about", path: "/?scene=panel&host=panel&quiet=1", hash: "#/world/about", ready: "[role=tabpanel] dl", nodes: 1200 },
  { name: "world-backups", path: "/?scene=panel&host=panel&quiet=1", hash: "#/world/backups", ready: "[role=tabpanel] nav", nodes: 1400 },
  { name: "plugins", path: "/?scene=panel&host=panel&quiet=1", hash: "#/plugins", ready: "[data-flip]", nodes: 1200 },
  { name: "plugin", path: "/?scene=panel&host=panel&quiet=1", hash: "#/plugins/economy", ready: "#main textarea", nodes: 1200 },
  { name: "home", path: "/?scene=lag&host=panel&quiet=1", hash: "#/home", ready: "[data-area=lately] li", nodes: 1200 },
  { name: "home-crashed", path: "/?scene=crashed&host=panel&quiet=1", hash: "#/home", ready: "[data-area=side] ol", nodes: 1000 },
  { name: "home-first", path: "/?scene=first&host=panel&quiet=1", hash: "#/home/first/3", ready: "[role=radio]", nodes: 1000 },
  { name: "home-events", path: "/?scene=running&host=panel&quiet=1", hash: "#/home/events", ready: "time", nodes: 1600 },
  { name: "settings", path: "/?scene=running&host=panel&quiet=1", hash: "#/settings", ready: "#main input", nodes: 1200 },
  { name: "settings-network", path: "/?scene=running&host=panel&quiet=1", hash: "#/settings/network/port", ready: "#main input", nodes: 1400 },
  { name: "settings-panel", path: "/?scene=panel&host=panel&quiet=1", hash: "#/settings/panel", ready: "#main h1", nodes: 1200 },
  { name: "settings-broken", path: "/?scene=broken&host=panel&quiet=1", hash: "#/settings", ready: "#main section", nodes: 1000 },
  { name: "login", path: "/?scene=login&host=panel&quiet=1", ready: "form", nodes: 200 },
  { name: "players", path: "/?scene=packed&host=panel&quiet=1", hash: "#/players", ready: "[role=grid] [role=row] img", nodes: 1800 },
  { name: "players-lists", path: "/?scene=running&host=panel&quiet=1", hash: "#/players/bans", ready: "[role=grid] [role=row] img", nodes: 1400 },
  { name: "players-stopped", path: "/?scene=stopped&host=panel&quiet=1", hash: "#/players/whitelist", ready: "[role=grid] [role=row] img", nodes: 1400 },
  { name: "perf", path: "/?scene=packed&host=panel&quiet=1", hash: "#/perf/1", ready: "li[data-open]", nodes: 1400 },
  { name: "perf-stuck", path: "/?scene=stuck&host=panel&quiet=1", hash: "#/perf/2", ready: "li[data-open]", nodes: 1400 },
  { name: "perf-stopped", path: "/?scene=stopped&host=panel&quiet=1", hash: "#/perf", ready: "#perf-past", nodes: 1200 },
  { name: "console", path: "/?scene=running&host=panel&quiet=1", hash: "#/console?line=/time%20set%20day", ready: "[role=tabpanel] *", nodes: 1200 },
  { name: "console-stopped", path: "/?scene=stopped&host=panel&quiet=1", hash: "#/console", ready: "[role=tabpanel] *", nodes: 1200 },
].filter(({ name }) => !process.env.PAGES || process.env.PAGES.split(",").includes(name));

const skip = chromePath() ? false : "这台机器上没装 Chrome";
let chrome;
let server;

before(async () => {
  if (skip) return;
  server = await createServer({
    root: fileURLToPath(new URL("../..", import.meta.url)), logLevel: "error", server: { port: PORT, strictPort: true },
  });
  await server.listen();
  chrome = await openChrome();
  // 头一次要先编一遍，不算在每页的时间里。 / Warm up the transform cache.
  const page = await chrome.tab();
  await page.open(`http://localhost:${PORT}${PAGES[0].path}${PAGES[0].hash ?? ""}`, PAGES[0].ready);
  await page.close();
});

after(async () => {
  await chrome?.close();
  await server?.close();
});

/** 横着多出来的、字被裁掉的。页面自己能横滚的（标签栏）不算。 */
function overflow() {
  const wrong = [];
  const wide = document.documentElement.clientWidth;
  const name = (element) => `${element.tagName.toLowerCase()}「${(element.getAttribute("aria-label") ?? element.textContent ?? "").trim().slice(0, 24)}」`;
  const scrolls = (element) => {
    for (let at = element.parentElement; at; at = at.parentElement) {
      if (/auto|scroll|hidden|clip/.test(getComputedStyle(at).overflowX) && at.getBoundingClientRect().right <= wide + 1) return true;
    }
    return false;
  };
  for (const element of document.body.querySelectorAll("*")) {
    const style = getComputedStyle(element);
    if (style.position === "fixed" && element.getAttribute("aria-hidden")) continue;
    const box = element.getBoundingClientRect();
    if (box.width > 0 && box.right > wide + 1 && !scrolls(element)) wrong.push(`${name(element)} 伸出右边 ${Math.round(box.right - wide)}`);
    // 会滚的框不该能横着滚，标签栏除外。
    if (/auto|scroll/.test(style.overflowX) && element.scrollWidth > element.clientWidth + 1 && !element.matches("[role=tablist], textarea, pre")) {
      wrong.push(`${name(element)} 能横着滚 ${element.scrollWidth - element.clientWidth}`);
    }
    if (element.matches("button, [role=option], [role=switch]") && !element.matches("[aria-describedby] *") && element.scrollWidth > element.clientWidth + 2 && element.textContent) {
      wrong.push(`${name(element)} 字放不下 ${element.scrollWidth - element.clientWidth}`);
    }
  }
  return wrong;
}

/** 手指点的都要有 44 像素；句子里的链接、能滚到的整行不算。 */
function smallTargets() {
  return [...document.querySelectorAll("button, input, textarea, [role=radio], a[href]")].flatMap((element) => {
    const label = element.closest("label");
    const box = (label ?? element.parentElement.matches("[data-invalid], label") ? element.parentElement : element).getBoundingClientRect();
    if (box.width === 0 || element.disabled || element.closest("[inert]") || getComputedStyle(element).opacity === "0") return [];
    return box.height < 40 ? [`${element.tagName.toLowerCase()}「${(element.getAttribute("aria-label") ?? element.textContent).trim().slice(0, 24)}」只有 ${Math.round(box.height)} 高`] : [];
  });
}

/** 读屏念不出名字的控件。 */
async function unnamed(page) {
  const { nodes } = await page.send("Accessibility.getFullAXTree");
  const roles = new Set([
    "button", "link", "switch", "checkbox", "radio", "radiogroup", "textbox", "searchbox", "spinbutton", "slider", "combobox", "listbox", "option", "tab",
    "tablist", "tabpanel", "menu", "menuitem", "dialog", "grid", "progressbar", "image", "img",
  ]);
  return nodes.filter((node) => !node.ignored && roles.has(node.role?.value) && !node.name?.value).map((node) => node.role.value);
}

/** 焦点现在看不看得见：自己或外面一层有圈、有框，或者是整张表。 */
function focusShown() {
  const at = document.activeElement;
  if (!at || at === document.body) return { at: "", ok: true };
  const said = `${at.tagName.toLowerCase()}「${(at.getAttribute("aria-label") ?? at.textContent ?? "").trim().slice(0, 24)}」`;
  const ring = (element) => {
    const { outlineStyle, outlineWidth } = getComputedStyle(element);
    return outlineStyle !== "none" && parseFloat(outlineWidth) >= 2;
  };
  const ok = ring(at) || (at.closest("label") && ring(at.closest("label"))) || at.matches("input, textarea") || (at.matches("[role=grid]") && at.querySelector("[data-active]") !== null);
  return { at: said, ok: Boolean(ok) };
}

/** 一直按 Tab，直到绕回来：每一站都看得见，也不会走进死胡同。 */
async function walkFocus(page, most = 160) {
  const stops = [];
  for (let step = 0; step < most; step += 1) {
    await page.key("Tab");
    const { at, ok } = await page.run(focusShown);
    if (!at) break;
    if (!ok) stops.push(at);
  }
  return stops;
}

for (const { name, path, hash = "", ready, nodes } of PAGES) {
  test(`${name}: every size and language`, { skip, concurrency: 4 }, async (group) => {
    await Promise.all(
      SIZES.flatMap(([width, height]) =>
        ["zh", "en"].map((lang) =>
          group.test(`${width} ${lang}`, async () => {
            const page = await chrome.tab();
            const touch = width < 768;
            await page.size(width, height, { touch });
            await page.open(`http://localhost:${PORT}${path}${path.includes("?") ? "&" : "?"}lang=${lang}${hash}`, ready);
            const found = {
              errors: [...page.errors],
              overflow: await page.run(overflow),
              unnamed: await unnamed(page),
              small: touch ? await page.run(smallTargets) : [],
              count: await page.run(() => document.querySelectorAll("*").length),
            };
            if (process.env.SHOTS) {
              mkdirSync(process.env.SHOTS, { recursive: true });
              await page.shot(join(process.env.SHOTS, `${name}-${width}-${lang}.png`));
            }
            // 每页的焦点走一遍就够，和宽窄、语言无关。
            const hidden = width === 1440 && lang === "zh" ? await walkFocus(page) : [];
            await page.close();
            assert.deepEqual(found.errors, [], "控制台里有报错");
            assert.deepEqual(found.overflow, [], "有东西放不下");
            assert.deepEqual(found.unnamed, [], "读屏念不出名字");
            assert.deepEqual(found.small, [], "手指按不准");
            assert.deepEqual(hidden, [], "键盘走到了却看不出来");
            assert.ok(found.count <= nodes, `${found.count} 个节点，上限 ${nodes}`);
          }),
        ),
      ),
    );
  });
}

const gallery = PAGES.find(({ dialogs }) => dialogs);

test("dialogs keep the focus, close on Escape and give it back", { skip: skip || !gallery }, async () => {
  const page = await chrome.tab();
  await page.size(1440, 900);
  await page.open(`http://localhost:${PORT}${gallery.path}&lang=en`, gallery.ready);
  const inside = () => document.activeElement?.closest("[role=dialog], [role=menu]") !== null;
  const openers = await page.run(() => {
    const all = [...document.querySelectorAll("#floating button")].filter((button) => /^(Ban|Ask|Dangerous|More|Address)/.test(button.textContent));
    all.forEach((button, index) => (button.id = `opener-${index}`));
    return all.map((button) => button.textContent);
  });
  assert.equal(openers.length, 5);
  for (const [index, opener] of openers.entries()) {
    await page.click(`#opener-${index}`);
    await page.wait(320);
    assert.equal(await page.run(inside), true, `${opener}：打开后焦点没进去`);
    assert.deepEqual(await unnamed(page), [], `${opener}：读屏念不出名字`);
    if (await page.run(() => document.querySelector("[role=dialog][aria-modal]") !== null)) {
      for (let step = 0; step < 8; step += 1) {
        await page.key("Tab", { shift: step > 4 });
        // 走到头时焦点会先出到浏览器自己的界面，那时 activeElement 是 body。
        assert.equal(await page.run(() => document.activeElement === document.body || document.activeElement.closest("[role=dialog]") !== null), true, `${opener}：Tab 走出去了`);
      }
    }
    await page.key("Escape");
    await page.wait(60);
    assert.equal(await page.run(() => document.querySelector("[role=dialog], [role=menu]")), null, `${opener}：Esc 没关掉`);
    assert.equal(await page.run(() => document.activeElement.id), `opener-${index}`, `${opener}：焦点没回来`);
  }
  assert.deepEqual(page.errors, []);
  await page.close();
});

test("holding is what counts, by mouse, keyboard and screen reader", { skip: skip || !gallery }, async () => {
  const page = await chrome.tab();
  await page.size(1440, 900);
  await page.open(`http://localhost:${PORT}${gallery.path}&lang=en`, gallery.ready);
  await page.run(() => {
    [...document.querySelectorAll("#buttons button")].find((button) => button.textContent.startsWith("Hold to erase")).id = "hold";
  });
  const broke = () => page.run(() => [...document.querySelectorAll("[role=status]")].some((live) => live.textContent.includes("Broken!")));
  const clear = async () => {
    // 等那条通知自己走掉。
    for (let left = 80; left > 0 && (await broke()); left -= 1) await page.wait(100);
  };
  await (async () => { const up = await page.press("#hold"); await page.wait(500); await up(); })();
  await page.wait(1200);
  assert.equal(await broke(), false, "松了手还是算了");
  await (async () => { const up = await page.press("#hold"); await page.wait(1600); await up(); })();
  assert.equal(await broke(), true, "鼠标按满了没算");
  await clear();
  await page.run(() => document.querySelector("#hold").focus());
  await page.key("Enter", { up: false });
  await page.wait(1600);
  assert.equal(await broke(), true, "键盘按满了没算");
  await page.send("Input.dispatchKeyEvent", { type: "keyUp", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 });
  await clear();
  await page.run(() => document.querySelector("#hold").click());
  await page.wait(100);
  assert.equal(await broke(), false, "读屏点一下就算了");
  await page.run(() => document.querySelector("#hold").click());
  await page.wait(100);
  assert.equal(await broke(), true, "读屏点第二下没算");
  await page.close();
});

test("under reduced motion nothing moves and no chips fly", { skip: skip || !gallery }, async () => {
  const page = await chrome.tab();
  await page.size(1440, 900);
  await page.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
  await page.open(`http://localhost:${PORT}${gallery.path}&lang=en`, gallery.ready);
  await page.click("#buttons button");
  assert.deepEqual(await page.run(() => document.getAnimations().map((animation) => animation.animationName ?? animation.transitionProperty ?? "chip")), []);
  await page.close();
});

test("a list of 200 scrolls without dropped frames and stays small", { skip: skip || !gallery }, async () => {
  const page = await chrome.tab();
  await page.size(1440, 900);
  await page.open(`http://localhost:${PORT}${gallery.path}&rows=200`, gallery.ready);
  const result = await page.run(async () => {
    const grid = document.querySelector("#tables [role=grid]");
    grid.scrollIntoView();
    const late = [];
    let rows = 0;
    let last = await new Promise(requestAnimationFrame);
    for (let step = 0; step < 180; step += 1) {
      grid.scrollTop = Math.abs(((step * 120) % (2 * (grid.scrollHeight - grid.clientHeight))) - (grid.scrollHeight - grid.clientHeight));
      const now = await new Promise(requestAnimationFrame);
      late.push(now - last);
      last = now;
      rows = Math.max(rows, grid.querySelectorAll("[role=row]").length);
    }
    late.sort((a, b) => a - b);
    return { rows, median: late[90], p99: late[178], dropped: late.filter((ms) => ms > 25).length };
  });
  console.log(`滚动 180 帧：中位 ${result.median.toFixed(1)} ms，99% ${result.p99.toFixed(1)} ms，超过 25 ms 的 ${result.dropped} 帧，最多 ${result.rows} 行`);
  assert.ok(result.rows < 40, `画了 ${result.rows} 行`);
  // 别的程序正忙时偶尔会慢一两帧；CI 上没有显卡，那里的帧数不作准。 / CI has no GPU, so only report there.
  if (!process.env.CI) assert.ok(result.dropped <= 9, `掉了 ${result.dropped} 帧`);
  await page.close();
});
