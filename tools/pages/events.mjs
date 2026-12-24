import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import MarkdownIt from "markdown-it";
import { folder, pendingEvents } from "./wit.mjs";

const esc = new MarkdownIt().utils.escapeHtml;

// 分类和章节属于阅读导航。编号、常量、字段、取消位、WASM 回调以仓库里的契约为准。
const groups = {
  player: ["玩家", "Players", "玩家状态事件"],
  block: ["方块", "Blocks", "世界发起的方块事件"],
  item: ["物品与容器", "Inventory", "事件与命令"],
  entity: ["实体与生物", "Entities", "实体事件和岛线程"],
  world: ["世界与区块", "World", "世界通知"],
  network: ["网络与命令", "Network & commands", "网络与数据包-api"],
};

function groupFor(id) {
  if ([205, 206, 207].includes(id)) return "entity";
  if (id === 213) return "network";
  if (id === 215) return "world";
  if ([209, 210, 214].includes(id)) return "item";
  if (id >= 192 && id <= 204) return "entity";
  if (id === 3 || (id >= 47 && id <= 50)) return "network";
  if (id >= 32 && id <= 37) return "world";
  if ((id >= 4 && id <= 8) || id === 11 || (id >= 51 && id <= 93) ||
      (id >= 95 && id <= 98) || [139, 149, 180].includes(id)) return "block";
  if ((id >= 22 && id <= 26) || (id >= 38 && id <= 41) ||
      (id >= 106 && id <= 108) || (id >= 112 && id <= 113) ||
      (id >= 115 && id <= 128 && id !== 117) || [130, 140, 154, 156, 178].includes(id)) return "item";
  if ((id >= 27 && id <= 30) || (id >= 42 && id <= 46) || [94, 103, 104, 109, 110, 111, 114].includes(id) ||
      (id >= 143 && id <= 148) || (id >= 157 && id <= 176)) return "entity";
  return "player";
}

function sectionFor(id, group) {
  if (id >= 205) return "14-的事件";
  if (id >= 181 && id <= 204) return "状态变化通知";
  if (id === 2) return "聊天格式";
  if (id === 31) return "实体事件和岛线程";
  if (id === 48 || id === 49) return "登录前和服务器列表";
  if (id === 50) return "play-插件消息";
  if (id <= 11 || id === 47) return "事件与命令";
  if ((id >= 51 && id <= 104) || id === 107 || id === 108) return "世界发起的方块事件";
  if (id === 130) return "paper-玩家实体和物品栏事件对照";
  if (id >= 129) {
    for (const [end, section] of [
      [144, "玩家状态事件"], [148, "实体击退掉落与姿态"], [151, "触发方块与实体交互"],
      [156, "玩家装备重生点与停止使用"], [162, "药水经验瓶烟花和放置"], [169, "生物状态变化"],
      [176, "交易骑乘求爱和施法"], [180, "惯用手弹药速度和花盆"],
    ]) if (id <= end) return section;
  }
  return groups[group][2];
}

const worldLabels = {
  ChunkDelivered: "区块交付", ChunkReclaimed: "区块回收", WeatherChange: "天气变化",
  TimeJump: "时间跳变", WorldSave: "世界保存", DatapackReload: "数据包重载",
};

function bilingual(zh, en = zh) {
  return `<span lang="zh-CN">${esc(zh)}</span><span lang="en">${esc(en)}</span>`;
}

function comment(raw) {
  // PlayerFish 的中英文注释各占一行，其余用斜杠分隔。
  const [zh, ...en] = raw.trim().replace(/^\/\/\/\s*/gm, "").split(/ \/ |\n\s*/);
  return bilingual(zh, en.join(" / ") || zh);
}

function readEvents(src) {
  const read = path => readFileSync(path, "utf8").replaceAll("\r", "");
  const lib = read("crates/mc-bamboo-plugin-abi/src/lib.rs");
  const wasm = read(folder + "events.rs");
  const wit = read(folder + "plugin.wit");
  const countKey = lib.match(/EVENT_COUNT: usize = (\w+) as usize \+ 1/)[1];
  const veto = lib.match(/pub const fn cancellable\b[^}]+!matches!\(\s*kind,([^)]*)\)/)[1];
  const fixed = new Set(veto.trim().split(/\s*\|\s*/));
  const exports = new Map();
  for (const [, id, key, name, method, type] of wasm.matchAll(/(\d+), (\w+), (\w+), (on_\w+), \w+, (\w+);/g)) {
    exports.set(key, { id: Number(id), name, method, type });
  }
  const constants = new Map();
  for (const [, doc, key, id] of src.matchAll(/number!\(\/\/\/ (.+)\n\s*([A-Z0-9_]+): u16 = (\d+)\)/g)) {
    const name = key.split("_").map(p => p[0] + p.slice(1).toLowerCase()).join("");
    constants.set(name, { key, id: Number(id), label: doc.split(" / ")[0] });
  }
  const events = [];
  for (const [, doc, name, body] of src.matchAll(/record!\(((?:\s*\/\/\/[^\n]*\n)*)\s*(\w+) \{([^}]+)\}\);/g)) {
    if (!body.includes("header: EventHeader")) continue;
    const { key, id, label } = constants.get(name);
    const fields = [...body.matchAll(/\/\/\/ (.+)\n\s*(\w+): ([^,\n]+),/g)];
    assert.equal(fields.length, body.match(/^\s*\w+: /gm).length, name);
    const guest = exports.get(key);
    if (guest) {
      assert.equal(guest.id, id);
      assert.equal(guest.name, name);
      assert.ok(wit.includes(`export ${guest.method.replaceAll("_", "-")}: func(`), name);
    }
    assert.equal(Boolean(guest), !pendingEvents.has(key), "Check the WIT export or pending.py: " + name);
    // A record that gained fields after its first release has a new name, such as use-entity-v2.
    const recordName = guest && guest.method.slice(3).replaceAll("_", "-") + (guest.type.match(/V\d+$/)?.[0].replace("V", "-v") ?? "");
    const record = guest && wit.split("\n").find(line => line.trim().startsWith("record " + recordName + " {"))?.trim();
    assert.ok(record || !guest, "Missing WIT record for " + name);
    events.push({
      record,
      id, key, name, doc, fields: fields.slice(1), group: groupFor(id),
      label: worldLabels[name] || (id < 6 ? doc.trim().slice(4).split(" / ")[0] : label.replace(/，可取消|，只读/g, "")),
      callback: guest?.method.replaceAll("_", "-"), cancel: !fixed.has(key),
    });
  }
  events.sort((a, b) => a.id - b.id);
  assert.equal(events.at(-1).key, countKey);
  events.forEach(({ id }, index) => assert.equal(id, index, "ABI event IDs must be contiguous"));
  assert.equal(events.filter(e => !e.cancel).length, fixed.size);
  assert.equal(events.filter(e => e.callback).length, exports.size);
  assert.equal(events.filter(e => !e.callback).length, pendingEvents.size);
  assert.ok(events.filter(e => e.id >= 181 && e.id <= 204).every(e => !e.cancel), "State changes are read-only");
  return events;
}

function renderEvent({ id, key, name, group, label, doc, fields, callback, record, cancel }) {
  const code = `registrar.event(abi::${key}, abi::NORMAL, false, 0)?;`;
  return `<details class="event" id="${name}" data-id="${id}" data-key="${key}" data-group="${group}"
      data-runtime="${callback ? "both" : "native"}" data-cancel="${cancel}">
    <summary>
      <span class="event-id">#${id}</span>
      <span class="event-name"><strong>${name}</strong>${bilingual(label, name.replace(/([a-z])([A-Z])/g, "$1 $2"))}</span>
      <span class="event-runtime">${callback ? bilingual("原生 + WASM", "Native + WASM") : bilingual("仅原生", "Native only")}</span>
      <span class="event-status">${cancel ? bilingual("可取消", "Cancellable") : bilingual("不可取消", "No veto")}</span>
    </summary>
    <div class="event-body">
      <p>${comment(doc)}</p>
      <div data-sdk="native"><h3>${bilingual("原生插件注册监听器", "Register a native listener")} · Rust SDK</h3>
      <pre><code>${code}</code></pre>
      ${fields.length ? `<h3>${bilingual("事件字段（不含公共头）", "Event fields, excluding the common header")} · C ABI</h3>
      <div class="table-wrap"><table><tbody>${fields.map(([, note, field, type]) =>
        `<tr><th scope="row"><code>${field}</code></th><td><code>${esc(type)}</code></td><td>${comment(note)}</td></tr>`).join("")}
      </tbody></table></div>` : ""}
      </div>
      ${!callback ? `<p data-sdk="wasm">${bilingual("组件插件暂时收不到这个事件。", "Components do not receive this event yet.")}</p>` : `<div data-sdk="wasm">
        <h3>WASM Rust · ${callback}</h3>
        <pre><code>registrar.event(kind::${key}, priority::NORMAL, false, 0)?;</code></pre>
        <h3>WIT · ${name}</h3>
        <pre><code>${esc(record)}</code></pre>
        ${key === "PRE_LOGIN" || key === "LOGIN_VERDICT" ? '<p><code>event.deny_login("Closed")?</code></p>' : ""}
        ${key === "SERVER_LIST_PING" ? '<p><code>event.set_server_list(json)?</code></p>' : ""}
      </div>`}
      <div class="event-links">
        <a href="docs/plugin-api.html#${sectionFor(id, group)}">${bilingual("查看相关 API", "Related API docs")}</a>
        <a href="#${name}">${bilingual("本条链接", "Permalink")} #${id}</a>
      </div>
    </div>
  </details>`;
}

export function plugins(notice) {
  const src = readFileSync("crates/mc-bamboo-plugin-abi/src/contract.rs", "utf8").replaceAll("\r", "");
  const major = src.match(/ABI_MAJOR: u16 = (\d+)/)?.[1];
  const minor = src.match(/ABI_MINOR: u16 = (\d+)/)?.[1];
  if (!major || !minor) throw new Error("Cannot read version from the plugin ABI contract");
  const abi = `${major}.${minor}`;
  const events = readEvents(src);
  const total = events.length;
  const shared = events.filter(e => e.callback).length;
  const t = bilingual;
  console.log(`Events: ${total} native, ${shared} WASM, ${events.filter(e => e.cancel).length} cancellable`);
  const body = `<main class="wrap reference" id="content">
    <header class="intro event-intro">
      <p class="eyebrow"><img src="gen/icons/plugin.svg" alt="" width="24" height="24">Bamboo / C ABI ${abi}</p>
      <h1>${t("插件开发", "Plugin development")}</h1>
      <p>${t("第一次写？从聊天事件入手，试着拦下一条消息。", "New to Bamboo? Try filtering a chat message.")}</p>
      <a class="btn btn-primary" href="docs/plugin-guide.html">${t("写第一个插件", "Write your first plugin")}</a>
      <div class="quick-links">
        <a href="catalog.html">${t("插件目录", "Plugin catalog")}</a>
        <a href="docs/plugin-reference.html">${t("查宿主接口", "Host API reference")}</a>
        <a href="docs/plugin-api.html">${t("API 手册", "API reference")}</a>
        <a href="docs/plugin-guide.html#写一个-wasm-组件插件">WASM ${t("教程", "guide")}</a>
        <a href="docs/plugin-api.html#参数命令和补全">${t("命令与补全", "Commands")}</a>
        <a href="docs/plugin-api.html#上下文与调度">${t("上下文与调度", "Scheduling")}</a>
      </div>
    </header>
    ${notice}
    <div class="reading-grid">
      <aside class="side panel filters">
        <h2>${t("事件分类", "Categories")}</h2>
        <div id="categories">${Object.entries({ all: ["全部事件", "All events"], ...groups }).map(([key, [zh, en]]) =>
          `<button type="button" data-filter="${key}" aria-pressed="${key === "all"}">${t(zh, en)}<small>${events.filter(e => key === "all" || e.group === key).length}</small></button>`).join("")}</div>
        <p>${t(`原生可监听全部 ${total} 种事件，WASM 可监听其中 ${shared} 种。选择 SDK 查看对应的注册代码和字段。`,
          `The native SDK supports all ${total} events and WASM ${shared} of them. Choose an SDK to see registration code and fields.`)}</p>
      </aside>
      <section class="events">
        <h2>${t("事件速查", "Event reference")} <output id="event-count" aria-live="polite">${total} / ${total}</output></h2>
        <div class="event-search">
          <input type="search" id="find-event" data-zh="搜名称或编号，如 聊天、BlockBreak、#4" data-en="Name or ID, e.g. BlockBreak or #4">
          <select id="runtime" data-zh="显示调用示例" data-en="Show examples">
            <option value="" data-zh="两套示例" data-en="Both SDKs"></option>
            <option value="native" data-zh="原生 Rust / C" data-en="Native Rust / C"></option>
            <option value="wasm" data-zh="WASM Rust / WIT" data-en="WASM Rust / WIT"></option>
          </select>
          <select id="cancel" data-zh="取消规则" data-en="Cancellation">
            <option value="" data-zh="取消规则" data-en="Any veto"></option>
            <option value="true" data-zh="可取消" data-en="Cancellable"></option>
            <option value="false" data-zh="不可取消" data-en="No veto"></option>
          </select>
          <button class="btn btn-small" id="reset" type="button">${t("重置", "Reset")}</button>
        </div>
        <p class="hint">${t("展开一行看字段和注册代码。不可取消的事件有时也能改数值，比如方块掉落的经验。", "Open an event for fields and listener code. Some events let you change values even when you can’t cancel them.")}</p>
        <p hidden id="empty">${t("没找到匹配的事件。试试清空筛选条件。", "No events match. Try resetting the filters.")}</p>
        ${events.map(renderEvent).join("\n")}
      </section>
    </div>
  </main>`;
  return { body, abi, events };
}
