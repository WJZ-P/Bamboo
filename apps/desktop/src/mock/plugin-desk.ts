import type { PluginDraft, PluginFile, PluginsView, PluginView } from "../api";
import { pluginsView } from "./plugins";
import { me, running } from "./server";
import { remember } from "./timeline";
import { fails, number, params, refuse, sleep } from "./stage";

const DIRECTORY = "/Users/steve/Library/Application Support/com.wjz.bamboo/server/plugins";
/** 改过、重启才算数的。 */
const edits = new Map<string, Partial<PluginView>>();
const added: PluginView[] = [];
let generation = 0;
let ran = running();

export function view(): PluginsView {
  // 重启过了，改动就算数了。 / A restart puts the changes into effect.
  if (running() !== ran) {
    ran = running();
    if (ran) {
      generation += 1;
      for (const [file, edit] of edits) edits.set(file, { ...edit, pending: null, pendingVersion: null });
    }
  }
  const base = pluginsView(DIRECTORY, ran, generation, params.first ? 0 : number("plugins", -1));
  const plugins = [...added, ...base.plugins]
    .map((plugin) => ({ ...plugin, ...edits.get(plugin.file) }))
    .filter((plugin) => !(edits.get(plugin.file)?.pending === null && edits.get(plugin.file)?.detail === "removed"));
  return { ...base, plugins, restartNeeded: plugins.some((plugin) => plugin.pending) };
}

const drafts = new Map<string, PluginDraft>();
export function draftOf(file: string, bytes: number): PluginDraft {
  const token = `draft-${drafts.size + 1}`;
  const bad = fails("plugin");
  const draft: PluginDraft = {
    token,
    id: bad ? "" : "shops",
    name: bad ? "" : "Chest Shops",
    version: bad ? "" : "0.5.0",
    authors: ["Miner_Wu"],
    description: "箱子商店，依赖 economy 记账。",
    targets: ["aarch64-apple-darwin"],
    bytes,
    sha256: "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
    problem: bad ? "manifest" : null,
    detail: bad ? `${file}: no plugin.toml in the package` : null,
    facts: bad ? { kind: "layout", found: "nothing" } : null,
    installable: !bad,
    replaces: bad ? null : "0.4.0",
    downgrade: false,
    missing: [],
    trust: {
      zh: "插件是在服务器里直接运行的程序，能读写这台电脑上的文件。只装你信得过的人做的。",
      en: "A plugin is a program that runs inside the server and can read and change files on this computer. Only install ones from people you trust.",
    },
  };
  drafts.set(token, draft);
  return draft;
}

const FILES: Record<string, string> = {
  "config.toml": '# 每天登录送多少\ndaily = 50\n\n[shop]\ntax = 0.05\nname = "竹林商店"\n',
  "messages.yml": "prefix: '&a[金币]'\npaid: '你付给 {player} {amount} 金币'\n",
};
const hashOf = (text: string) => `h${text.length}-${[...text].reduce((sum, char) => (sum * 31 + char.charCodeAt(0)) | 0, 7)}`;
const plugin = (file: string) => {
  const found = view().plugins.find((each) => each.file === file || each.id === file);
  if (!found) throw refuse("没有这个插件了，列表已经变了。", "That plugin is gone; the list has changed.");
  return found;
};

export const plugins = {
  list_plugins: view,
  async install_plugin({ token, key }: { token: string; key?: string }) {
    const draft = drafts.get(token);
    if (!draft) throw refuse("这个包放太久，已经收走了，再选一次。", "This package has expired. Choose it again.");
    if (params.host === "panel" && (!key || key === "wrong")) {
      throw refuse("管理令牌不对，插件没有装。", "The admin token is wrong; the plugin was not installed.");
    }
    await sleep(500);
    drafts.delete(token);
    edits.set(draft.id, { pending: "update", pendingVersion: draft.version });
    remember({ kind: "plugin", by: me(), plugin: draft.id, what: "updated", detail: `0.4.0 → ${draft.version}` });
    return view();
  },
  set_plugin({ id, on }: { id: string; on: boolean }) {
    const { file } = plugin(id);
    const live = running();
    edits.set(file, on
      ? { pending: live ? "on" : null, state: live ? "skipped" : "ready", reason: live ? "turnedOff" : null, facts: null, detail: null }
      : { pending: live ? "off" : null, ...(!live && { state: "skipped", reason: "turnedOff" }) });
    remember({ kind: "plugin", by: me(), plugin: id, what: on ? "on" : "off", detail: null });
    return view();
  },
  remove_plugin({ file }: { file: string; keepData: boolean }) {
    const { id, version } = plugin(file);
    edits.set(file, running() ? { pending: "remove" } : { pending: null, detail: "removed" });
    remember({ kind: "plugin", by: me(), plugin: id, what: "removed", detail: version });
    return view();
  },
  plugin_files({ id }: { id: string }): PluginFile[] {
    plugin(id);
    return [
      ...Object.entries(FILES).map(([name, text]) => ({ name, bytes: text.length, editable: true, checked: !name.endsWith(".yml") })),
      { name: "data/balances.db", bytes: 418_000, editable: false, checked: false },
    ];
  },
  read_plugin_file({ name }: { id: string; name: string }) {
    const text = FILES[name];
    if (text === undefined) throw refuse("没有这个文件。", "There is no such file.");
    return { text, hash: hashOf(text) };
  },
  write_plugin_file({ name, text, hash }: { id: string; name: string; text: string; hash: string }) {
    if (hash !== hashOf(FILES[name])) throw refuse("别处已经改过这个文件，先重新打开再改。", "This file was changed elsewhere. Open it again first.");
    const lines = text.split("\n");
    const broken = lines.findIndex((line) => name.endsWith(".toml") && line.trim() && !/^\s*(#|\[|[\w.-]+\s*=\s*\S)/.test(line));
    if (broken >= 0) throw refuse(`第 ${broken + 1} 行写错了，没有保存。`, `Line ${broken + 1} is wrong; nothing was saved.`);
    FILES[name] = text;
    return { hash: hashOf(text) };
  },
  reload_plugin: ({ id }: { id: string }) => ({ ok: true, output: [`[${id}] config reloaded`] }),
};
